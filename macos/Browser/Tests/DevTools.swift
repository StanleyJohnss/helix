import AppKit
import SwiftUI
import WebKit

private struct DevicePage: NSViewRepresentable {
    let web: WKWebView
    func makeNSView(context: Context) -> WKWebView { web }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

extension BrowserChecks {
    @MainActor
    static func diagnostics(_ tab: HelixWebTab) async throws {
        func action(_ name: String, _ extra: HelixObject = [:]) async throws -> HelixObject {
            var request = extra
            request["action"] = name
            return try await tab.interact(request, lease: "fixture") { true }
        }
        _ = try await tab.web.evaluateJavaScript("""
            const sample = {answer:42, get broken() { throw new Error("read a getter"); }};
            sample.cycle = sample;
            console.info(sample);
            console.warn("sample", 12);
            reportError(new Error("uncaught demo"));
            Promise.reject(new Error("rejected demo"));
            null;
            """)
        let warnings = try await action("console", ["level": "warn", "limit": 1]).rows("entries")
        try require(warnings.first?.string("text") == "sample 12" && warnings.first?.number("timestamp") ?? 0 > 0,
                    "Missing the page console warning")
        try require(tab.web.isInspectable, "The browser cannot be inspected with Safari")
        let errors = try await action("console", ["level": "error", "clear": true]).rows("entries")
        try require(errors.contains { $0.string("text").contains("uncaught demo") } &&
                    errors.contains { $0.string("text").contains("rejected demo") }, "Missing page errors")
        let remaining = try await action("console").rows("entries")
        try require(remaining.count == 2 && remaining[0].string("text").contains("[Getter]"),
                    "Clearing errors removed unrelated messages or read an object getter")

        let result = try await tab.web.callAsyncJavaScript("""
            const first = await fetch("/devtools", {method:"POST", headers:{"X-Fixture":"first"}, body:"alpha"});
            const second = await new Promise((resolve, reject) => {
                const xhr = new XMLHttpRequest();
                xhr.open("POST", "/devtools");
                xhr.setRequestHeader("X-Fixture", "second");
                xhr.onload = () => resolve(xhr.responseText);
                xhr.onerror = reject;
                xhr.send("beta");
            });
            await fetch("/missing");
            return [await first.text(), second];
            """, arguments: [:], in: nil, contentWorld: .page)
        try require(result as? [String] == ["received alpha", "received beta"], "DevTools consumed a page response")
        let requests = try await action("network", ["status": 201, "url_contains": "/devtools"]).rows("requests")
        try require(requests.count == 2 && requests[0].string("kind") == "fetch" &&
                    requests[0].string("request_headers").contains("first") &&
                    requests[0].string("response_body") == "received alpha" &&
                    requests[1].string("kind") == "xhr" && requests[1].string("response_headers").contains("second") &&
                    requests[1].string("request_body") == "beta" && requests[1]["duration_ms"] != nil,
                    "Missing fetch/XHR headers, preview or timing")
        let missing = try await action("network", ["limit": 1, "clear": true]).rows("requests")
        try require(missing.first?.string("error") == "HTTP 404", "HTTP errors were not captured")
        try require(try await action("network").rows("requests").count == 2, "Filtered clear removed older requests")

        let response = try await tab.web.callAsyncJavaScript("""
            const req = new Request("/devtools", {method:"POST", headers:{"X-Fixture":"third"}, body:"gamma"});
            const response = await fetch(req);
            return await response.text();
            """, arguments: [:], in: nil, contentWorld: .page)
        let third = try await action("network", ["limit": 1]).rows("requests").first
        try require(response as? String == "received gamma" && third?.string("request_body") == "gamma",
                    "A Request lost its POST body during capture")
        _ = try await tab.web.callAsyncJavaScript("""
            await Promise.all(Array.from({length:202}, (_,i) => fetch("data:text/plain," + i)));
            """, arguments: [:], in: nil, contentWorld: .page)
        let ring = try await action("network", ["clear": true])
        try require(ring.flag("truncated") && ring.rows("requests").count == 200 &&
                    ring.rows("requests").first?.string("url") == "data:text/plain,2", "Old requests were retained")

        let initial = try await action("read").rows("elements")
        let button = initial.first { $0.string("label") == "Check" }?.string("id") ?? ""
        let item = try await action("inspect", ["element": button]).rows("elements").first
        try require(item?.string("role") == "button" && item?.string("name") == "Check" &&
                    item?.object("attributes").string("id") == "check" && item?.object("styles")["display"] != nil &&
                    item?.object("rect").number("width") ?? 0 > 0, "ID inspection lost the control or its layout")
        let byCSS = try await action("inspect", ["selector": "#check,#protected"]).rows("elements")
        try require(byCSS.count == 2 && byCSS[0].object("attributes")["value"] == nil &&
                    byCSS[1].string("text") == "Check", "CSS inspection leaked a protected value or missed a match")
        try require(try await action("inspect", ["selector": "["])["ok"] as? Bool == false, "Accepted invalid CSS")

        // Exercise the live picker in the same isolated content world as the drawer.
        let hit = try await tab.web.callAsyncJavaScript("""
            const picked = __helixPick();
            document.getElementById("check").click();
            return picked;
            """, arguments: [:], in: nil, contentWorld: .world(name: "org.helix.desktop.page")) as? HelixObject
        let preserved = try await tab.web.evaluateJavaScript("!!document.getElementById('protected')") as? Bool
        try require(hit?.string("tag") == "button" && preserved == true, "Inspecting a button activated it")
        _ = try await tab.web.evaluateJavaScript("for (let i = 0; i < 505; i++) console.log('event', i)")
        let full = try await action("console", ["clear": true])
        try require(full.flag("truncated") && full.rows("entries").count == 500 &&
                    full.rows("entries").first?.string("text") == "event 5", "The console did not evict the oldest messages")
        try await viewport(tab)
        try require(try await action("inspect", ["element": button])["ok"] as? Bool == false,
                    "A viewport change kept a stale element ID")
        print("Verified locally — WebKit console, fetch and XHR previews, DOM picker and responsive viewports")
    }

    @MainActor
    private static func viewport(_ tab: HelixWebTab) async throws {
        guard let window = tab.web.window else { throw HelixBrowserError("Missing browser fixture") }
        let broker = HelixBrowserBroker(store: .nonPersistent(), script: nil)
        window.contentView = nil
        let host = NSHostingView(rootView: BrowserDevToolsPage(tab: tab, broker: broker) { DevicePage(web: tab.web) })
        host.sizingOptions = []
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        defer {
            tab.devToolsVisible = false
            window.contentView = nil
            window.contentView = tab.web
        }
        let original = tab.web.bounds.size
        for (options, expected) in [
            (["preset": "mobile"] as HelixObject, CGSize(width: 390, height: 844)),
            (["preset": "desktop"], CGSize(width: 1440, height: 900)),
            (["width": 412, "height": 732], CGSize(width: 412, height: 732)),
            (["preset": "reset"], original)
        ] {
            var request = options
            request["action"] = "viewport"
            let view = try await tab.interact(request, lease: "fixture") { true }
            let css = try await tab.web.evaluateJavaScript("[innerWidth,innerHeight]") as? [Int]
            try require(view.flag("ok") && tab.web.bounds.size == expected &&
                        css == [Int(expected.width), Int(expected.height)],
                        "Expected \(expected), got WebKit \(tab.web.bounds.size), CSS \(css ?? [])")
        }
        tab.devToolsVisible = true
        await Task.yield()
        host.layoutSubtreeIfNeeded()
        func hasInput(_ view: NSView) -> Bool {
            (view as? NSTextField)?.placeholderString == "Evaluate JavaScript" || view.subviews.contains(where: hasInput)
        }
        try require(hasInput(host) && tab.web.bounds.height < original.height, "DevTools did not open the console")
        // Apps can disallow JavaScript eval while allowing Web Inspector.
        _ = try await tab.web.evaluateJavaScript("""
            const policy = document.createElement("meta");
            policy.httpEquiv = "Content-Security-Policy";
            policy.content = "script-src 'self'";
            document.head.append(policy);
            """)
        var notified = false
        let observer = tab.diagnosticsChanged.sink { notified = true }
        defer { observer.cancel() }
        _ = try await HelixWebDiagnostics.read(tab.web, request: ["action":"console"], watch: true)
        try await HelixWebDiagnostics.evaluate("await Promise.resolve(6 * 7);", at: tab.address, in: tab.web)
        for _ in 0..<80 where !notified { try await Task.sleep(for: .milliseconds(25)) }
        try require(notified, "The open drawer missed its live update")
        let log = try await HelixWebDiagnostics.read(tab.web, request: ["action": "console"])
        try require(log.rows("entries").last?.string("text") == "42", "Missing inline evaluation result")
    }
}
