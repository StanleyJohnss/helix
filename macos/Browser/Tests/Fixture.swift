import AppKit
import WebKit
import SwiftUI

@MainActor
private struct PanelFixture: View {
    @ObservedObject var broker: HelixBrowserBroker

    var body: some View {
        HStack(spacing: 0) {
            Color.helixCanvas
            if broker.isPresented {
                Divider()
                HelixBrowserPanel(broker: broker).frame(width: 380)
            }
        }
    }
}

@MainActor
private final class PickerProbe: NSObject, WKUIDelegate {
    var requested = false
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
        requested = frame.isMainFrame
        completionHandler(nil)
    }
}

@main
struct BrowserChecks {
    static func require(_ condition: Bool, _ message: String) throws {
        if !condition { throw HelixBrowserError(message) }
    }

    static func addressAndDownload() throws {
        let query = "C++ & Swift на macOS"
        guard let url = HelixBrowserSafety.destination(for: query),
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            throw HelixBrowserError("Search text was rejected")
        }
        try require(url.host == "www.google.com" && parts.queryItems == [URLQueryItem(name: "q", value: query)] &&
                    parts.percentEncodedQuery?.contains("%2B%2B") == true, "Search terms changed during encoding")
        try require(HelixBrowserSafety.destination(for: "localhost:8080")?.host == "localhost" &&
                    HelixBrowserSafety.destination(for: "example.invalid/a b")?.path == "/a b" &&
                    HelixBrowserSafety.destination(for: "person@example.invalid") == nil,
                    "The address bar searched for a URL")
        for (entry, scheme) in [("localhost:8080", "http"), ("127.0.0.1:3000/a", "http"), ("[::1]:80", "http"),
                                ("app.localhost", "https"), ("https://localhost", "https"),
                                ("localhost.example.invalid", "https"), ("127.example.invalid", "https")] {
            try require(HelixBrowserSafety.destination(for: entry)?.scheme == scheme, "Wrong scheme for " + entry)
        }

        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        let original = folder.appendingPathComponent("report.txt")
        let old = Data("Original".utf8), new = Data("Complete".utf8)
        try old.write(to: original)
        let file = BrowserDownloadFile(confirmedURL: original)
        try new.prefix(2).write(to: file.staging)
        file.discard()
        try require((try? file.finish()) == nil, "A missing partial download was accepted")
        try require(try Data(contentsOf: original) == old, "A failed download lost the original file")
        try new.write(to: file.staging)
        try file.finish()
        try require(try Data(contentsOf: original) == new, "The completed download did not replace the original file")
        let other = folder.appendingPathComponent("late.txt")
        let pending = BrowserDownloadFile(confirmedURL: other)
        try new.write(to: pending.staging)
        try old.write(to: other)
        try require((try? pending.finish()) == nil, "Replaced a file without confirmation")
        try require(try Data(contentsOf: other) == old, "A new file was overwritten during the download")
        print("Verified locally — address bar encoding and safe file replacement after a simulated download")
    }

    @MainActor
    static func browserFocus() async throws {
        let broker = HelixBrowserBroker(store: .nonPersistent(), script: nil)
        let first = broker.add(nil, owner: nil)
        let second = broker.add(nil, owner: nil)
        broker.showBrowser()
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 720, height: 540),
                              styleMask: [.titled], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: HStack {
            TextField("Draft", text: .constant(""))
            HelixBrowserPanel(broker: broker).frame(width: 380)
        })
        window.contentView = host
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        func fields(_ view: NSView) -> [NSTextField] {
            if let field = view as? NSTextField, field.isEditable { return [field] }
            return view.subviews.flatMap(fields)
        }
        let editors = fields(host)
        guard editors.count == 2, let draft = editors.first(where: { $0.placeholderString == "Draft" }),
              let search = editors.first(where: { $0.placeholderString == "Search files or enter a URL" }) else {
            throw HelixBrowserError("Missing focus targets in the test window")
        }
        // A keyboard user can focus a toolbar control without clicking the panel first.
        final class ToolbarButton: NSButton {
            override var acceptsFirstResponder: Bool { true }
        }
        guard let panel = broker.workspace.anchor else { throw HelixBrowserError("No panel in the test window") }
        let action = ToolbarButton(frame: NSRect(x: 6, y: 6, width: 24, height: 24))
        panel.addSubview(action)
        try require(window.makeFirstResponder(action) && broker.hasBrowserFocus(in: window), "Missed panel control focus")
        // A key equivalent can arrive before the next SwiftUI layout pass.
        try require(window.makeFirstResponder(search) && broker.hasBrowserFocus(in: window), "Missed file search focus")
        try require(!first.resident && !second.resident, "Blank tabs started WebKit")
        try require(window.makeFirstResponder(draft) && !broker.closeFocusedTab(in: window), "A draft closed a tab")
        second.web.loadHTMLString("<title>Test page</title>", baseURL: URL(string: "https://example.invalid/"))
        for _ in 0..<100 where second.web.window == nil {
            try await Task.sleep(for: .milliseconds(30))
            host.layoutSubtreeIfNeeded()
        }
        guard let address = fields(host).first(where: { $0.placeholderString == "Search the web or enter a URL" }) else {
            throw HelixBrowserError("A page has no address field")
        }
        try require(window.makeFirstResponder(second.web) && broker.hasBrowserFocus(in: window), "Missed page focus")
        try require(window.makeFirstResponder(address) && broker.closeFocusedTab(in: window) &&
                    broker.current === first && !broker.paused, "Close Tab targeted the wrong view")
        print("Verified locally — address, page and draft focus in a hidden AppKit window")
    }

    static func checkSelection() throws {
        let focus = HelixMacFocus(bundle: "fixture", pid: 123, window: "A", focused: "name")
        let other = HelixMacFocus(bundle: "fixture", pid: 123, window: "B", focused: "name")
        let field = HelixMacSelection(element: "name", signature: ["first"])
        var form = ["name": "", "city": "Harbor"]
        if field.permits("type", from: focus, in: focus, window: "A", signature: ["first"]) {
            form[field.element] = "Ada"
        }
        if field.permits("type", from: focus, in: other, window: "A", signature: ["first"]) {
            form[field.element] = "wrong"
        }
        try require(form == ["name": "Ada", "city": "Harbor"] &&
                    !field.permits("type", from: focus, in: focus, window: "A", signature: ["stale"]),
                    "AX selection outlived the original field or window")
        print("Verified locally — simulated AX form and focus change")
    }

    @MainActor
    static func checkHostIdentity() async throws {
        let listener = try HelixTabWire.socket()
        let sender = try HelixTabWire.socket()
        let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).path
        defer { Darwin.close(listener); Darwin.close(sender); unlink(path) }
        try require(try HelixTabWire.address(path, {bind(listener, $0, $1)}) == 0 && listen(listener, 1) == 0,
                    "Cannot bind the test socket")
        try require(try HelixTabWire.address(path, {connect(sender, $0, $1)}) == 0, "Cannot connect the test socket")
        let peer = accept(listener, nil, nil)
        guard peer >= 0, let own = Bundle.main.executableURL else { throw HelixBrowserError("Cannot verify peer") }
        try HelixTabWire.verify(peer, peer: own)
        try HelixTabWire.verify(sender, peer: own)
        do {
            try HelixTabWire.verify(peer, peer: URL(fileURLWithPath: "/usr/bin/true"))
            throw HelixBrowserError("Unexpected code identity was accepted")
        } catch HelixTabWire.Failure.identity {}
        print("Verified locally — peer credentials and both code identities")
        let personal = HelixPersonalTab()
        try personal.attachFixture(peer)
        defer { personal.disconnect() }
        let site = "https://example.invalid"
        let lease = UUID().uuidString
        let wire = FileHandle(fileDescriptor: sender, closeOnDealloc: false)
        let hello = try HelixTabWire.frame(["kind": "attach", "tab": "17", "origin": site,
            "extension": HelixTabWire.extensionID, "lease": lease])
        // Native messaging is a byte stream. Split one header across reads.
        try wire.write(contentsOf: hello.prefix(2))
        try await Task.sleep(for: .milliseconds(10))
        try wire.write(contentsOf: hello.dropFirst(2))
        for _ in 0..<50 {
            if personal.site == site { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let status = try await personal.run("status", request: [:])
        let target = ["tab": "17:" + lease]
        try require(status["tab"] as? String == target["tab"], "Unexpected tab binding")
        let destination = "https://destination.invalid"
        try wire.write(contentsOf: HelixTabWire.frame(["kind": "navigated", "tab": "17", "lease": lease,
                                                       "origin": destination]))
        for _ in 0..<50 {
            if personal.site == destination { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let updated = try await personal.run("status", request: [:])
        try require(updated["tab"] as? String == target["tab"] && updated["origin"] as? String == destination,
                    "A site change lost the selected tab")
        // Far more than the socket holds, and the helper starts reading late.
        let long = String(repeating: "Длинный текст. ", count: 2_100)
        let typing = Task {
            try await personal.run("type", request: target.merging(["element": "1", "text": long]) { $1 })
        }
        try await Task.sleep(for: .milliseconds(50))
        let typed = try await Task.detached {
            let header = try wire.read(upToCount: 4) ?? Data()
            var body = Data()
            let length = try HelixTabWire.decodeLength(header)
            while body.count < length, let part = try wire.read(upToCount: length - body.count) { body += part }
            return try JSONSerialization.jsonObject(with: body) as! [String: String]
        }.value
        try require(typed["text"] == long, "A long text arrived incomplete")
        try wire.write(contentsOf: HelixTabWire.frame(["kind": "result", "tab": "17", "lease": lease,
            "origin": destination, "id": typed["id"]!, "result": ["ok": true]]))
        try require(try await typing.value["ok"] as? Bool == true && personal.site == destination,
                    "Typing a long text dropped the shared tab")
        let request = Task { try await personal.run("read", request: target) }
        let incoming = try await Task.detached {
            let header = try wire.read(upToCount: 4) ?? Data()
            let body = try wire.read(upToCount: HelixTabWire.decodeLength(header)) ?? Data()
            let message = try JSONSerialization.jsonObject(with: body) as! [String: Any]
            return message["id"] as! String
        }.value
        let response: [String: Any] = ["kind": "result", "tab": "17", "lease": lease, "origin": destination,
                                       "id": incoming, "result": ["ok": true, "text": "Selected"]]
        try wire.write(contentsOf: HelixTabWire.frame(response))
        try require(try await request.value["text"] as? String == "Selected", "No response for selected tab")
        try wire.write(contentsOf: HelixTabWire.frame(response))
        for _ in 0..<50 {
            if personal.site == nil { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        try require(personal.site == nil, "Stale result did not revoke the connection")
        print("Verified locally — framed tab attachment, reply binding and stale message rejection")
    }

    @MainActor
    static func exercise(_ mode: String, profile: UUID) async throws {
        if mode == "cleanup" {
            // Initialize the WebKit run loop before calling the class-level remove API.
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            let web = WKWebView(frame: .zero, configuration: config)
            defer { withExtendedLifetime(web) {} }
            try await WKWebsiteDataStore.remove(forIdentifier: profile)
            print("Fixture browser store removed")
            return
        }
        let script = try String(contentsOfFile: CommandLine.arguments[4], encoding: .utf8)
        let root = CommandLine.arguments[3]
        let store = WKWebsiteDataStore(forIdentifier: profile)
        let tab = HelixWebTab(store: store, owner: "fixture", script: script)
        var opened: [String] = []
        tab.isSelected = { true }
        tab.openContact = { opened.append($0.absoluteString); return true }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 540), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.contentView = tab.web
        tab.load(URL(string: root + "/" + mode)!)
        var superseded: [Bool] = []
        tab.whenPageReady { superseded.append($0) }
        let ready = await withCheckedContinuation { done in
            tab.whenPageReady { done.resume(returning: $0) }
        }
        try require(superseded == [false] && ready && !tab.loading && tab.failure == nil && tab.origin == root,
                    "A pending quote outlived its request, or the page was not ready")
        func action(_ name: String, extra: [String: Any] = [:]) async throws -> [String: Any] {
            let request = ["action": name] as [String: Any]
            return try await tab.interact(request.merging(extra) { a, _ in a }, lease: "fixture") { true }
        }
        func handle(_ title: String) async throws -> String {
            let data = try await action("read")
            guard let elements = data["elements"] as? [[String: Any]],
                  let id = elements.first(where: { $0["label"] as? String == title })?["id"] as? String
                else { throw HelixBrowserError("No control for \(title)") }
            return id
        }
        if mode == "login" {
            try await diagnostics(tab)
            func settle() async throws {
                for _ in 0..<240 {
                    try await Task.sleep(for: .milliseconds(50))
                    if !tab.loading && (tab.failure != nil || tab.downloaded || tab.origin == root) { return }
                }
            }
            tab.load(URL(string: root + "/attachment")!)
            try await settle()
            try await Task.sleep(for: .milliseconds(200))
            try require(tab.downloaded && tab.failure == nil && tab.address == root + "/" + mode,
                        "A download replaced the page: " + (tab.failure ?? tab.address))
            try require(!tab.pdf, "The page took the type of the download")
            _ = try await action("read")
            let closed = root + "/dropped"
            tab.load(URL(string: closed)!)
            let readyAfterDrop = await withCheckedContinuation { done in
                tab.whenPageReady { done.resume(returning: $0) }
            }
            try require(!readyAfterDrop && tab.failure != nil && tab.shown == closed, "A failed page accepted a quote")
            tab.reload()
            try require(tab.failure == nil && tab.failed == nil, "Reload kept the old failure")
            try await settle()
            try require(tab.shown == closed, "Reload opened another page")
            tab.load(URL(string: root + "/" + mode)!)
            try await settle()
            try await Task.sleep(for: .milliseconds(200))
            try require(tab.failure == nil && tab.shown == root + "/" + mode, "The page did not return")
        }
        let initial = try await action("read")
        let text = initial["text"] as? String ?? ""
        if mode == "restart" {
            try require(text.contains("Fixture signed in"), "The isolated test login was not restored")
            print("Verified live — local WK profile survived process restart")
            return
        }
        try require(!String(describing: initial).contains("sensitive-fixture"), "A protected value escaped")
        let controls = initial["elements"] as? [[String: Any]]
        let unavailable = controls?.first { $0["label"] as? String == "Unavailable" }
        try require(unavailable?["disabled"] as? Bool == true && unavailable?["id"] == nil,
                    "A control in a disabled fieldset appeared usable")
        // The label limit falls inside the emoji. JSON cannot carry half of it.
        _ = try await tab.web.evaluateJavaScript("""
            const long = document.createElement('button');
            long.id = 'long';
            long.textContent = 'x'.repeat(179) + '\\u{1F600}';
            const essay = document.createElement('textarea');
            essay.ariaLabel = 'Essay';
            essay.value = 'y'.repeat(1500);
            document.body.append(long, essay);
            null;
            """)
        let emoji = try await action("read")
        try require(JSONSerialization.isValidJSONObject(emoji), "A label cut inside an emoji cannot be sent")
        _ = try await handle(String(repeating: "x", count: 179))
        let essay = (emoji["elements"] as? [[String: Any]])?.first { $0["label"] as? String == "Essay" }
        try require(essay?["truncated"] as? Bool == true && essay?["length"] as? Int == 1500 && essay?["id"] != nil,
                    "A long value was cut without a sign")
        _ = try await tab.web.evaluateJavaScript("document.querySelector('#long').remove(); document.querySelector('[aria-label=Essay]').remove(); null;")
        let half = try await action("js", extra: ["script": "const half = '\\u{1F600}'[0]; return {[half]: half + '\\\\ud83d'};"])
        try require(half["result"] as? [String: String] == ["\u{FFFD}": "\u{FFFD}\\ud83d"], "A script result with half an emoji was lost")
        let thrown = try await action("js", extra: ["script": "throw new Error('stopped \\u{1F600}'.slice(0, 9));"])
        try require((thrown["error"] as? String)?.contains("stopped \u{FFFD}") == true, "A script error with half an emoji was lost")
        _ = try await tab.web.evaluateJavaScript("""
            const card = document.createElement('div');
            card.style.cssText = 'position:relative;width:200px;height:50px';
            card.setAttribute('role', 'button');
            card.setAttribute('aria-label', 'Card');
            card.innerHTML = '<button style="width:100%;height:100%">Inside</button>';
            card.onclick = () => card.dataset.opened = 'yes';
            document.body.append(card);
            card.insertAdjacentHTML('afterend',
                '<div style="width:240px;text-indent:190px;font:20px/48px monospace">' +
                '<a role="link" aria-label="Wrapped">ABC DEF</a></div>');
            """)
        let nested = try await action("click", extra: ["element": handle("Card")])
        try require(nested["ok"] as? Bool == false, "Clicked through an independent child button")
        _ = try await tab.web.evaluateJavaScript("card.firstChild.style.width = '65%'; void 0")
        let partial = try await action("click", extra: ["element": handle("Card")])
        try require(partial["ok"] as? Bool == true, "A partially covered card was unreachable")
        let openedCard = try await tab.web.evaluateJavaScript("card.dataset.opened")
        try require(openedCard as? String == "yes", "The visible card did not receive the click")
        let wrapped = try await action("click", extra: ["element": handle("Wrapped")])
        try require(wrapped["ok"] as? Bool == true, "Missed a link wrapping across two lines")
        _ = try await tab.web.evaluateJavaScript("""
            const shift = document.createElement('select');
            shift.ariaLabel = 'Shift';
            shift.innerHTML = '<option>Choose</option><option value="1">Morning</option>';
            document.body.append(shift);
            """)
        let oldChoice = try await handle("Shift")
        _ = try await tab.web.evaluateJavaScript("shift.options[1].text = 'Evening'")
        let changedChoice = try await action("type", extra: ["element": oldChoice, "text": "1"])
        let untouched = try await tab.web.evaluateJavaScript("shift.selectedIndex")
        try require(changedChoice["ok"] as? Bool == false && untouched as? Int == 0,
                    "Selected a different shift under a reused option value")
        let newChoice = try await action("select", extra: ["element": handle("Shift"), "value": "1"])
        try require(newChoice["matches"] as? Bool == true, "A fresh ID did not select the new shift")
        _ = try await tab.web.evaluateJavaScript("shift.remove()")
        _ = try await tab.web.evaluateJavaScript("""
            const day = document.createElement('input');
            day.type = 'date';
            day.ariaLabel = 'Date';
            day.value = '2027-01-02';
            day.oninput = () => day.dataset.changed = 'yes';
            document.body.append(day);
            """)
        let invalidDate = try await action("type", extra: ["element": handle("Date"), "text": "Tomorrow"])
        let originalDate = try await tab.web.evaluateJavaScript("day.value === '2027-01-02' && !day.dataset.changed")
        try require(invalidDate["ok"] as? Bool == false && originalDate as? Bool == true,
                    "Invalid input cleared an autosaving date field")
        _ = try await tab.web.evaluateJavaScript("day.remove()")
        _ = try await tab.web.evaluateJavaScript("""
            const plan = document.createElement('div');
            plan.innerHTML = '<div role="option" aria-selected="false">Daily</div>' +
                '<label><input type="checkbox" style="display:none"><span>Reminders</span></label>';
            document.body.append(plan);
            """)
        let plans = try await action("read")["elements"] as? [[String: Any]]
        guard let daily = plans?.first(where: { $0["role"] as? String == "option" }),
              daily["selected"] as? Bool == false, let optionID = daily["id"] as? String else {
            throw HelixBrowserError("A custom option omitted its selection state")
        }
        _ = try await tab.web.evaluateJavaScript("plan.firstChild.ariaSelected = 'true'")
        let staleSelection = try await action("click", extra: ["element": optionID])
        try require(staleSelection["ok"] as? Bool == false, "Toggled a changed custom selection")
        let reminders = try await action("click", extra: ["element": handle("Reminders")])
        let enabled = try await tab.web.evaluateJavaScript("plan.querySelector('input').checked")
        try require(reminders["ok"] as? Bool == true && enabled as? Bool == true,
                    "A styled checkbox could not be clicked through its visible label")
        _ = try await tab.web.evaluateJavaScript("""
            plan.innerHTML = '<input type="submit" value="Send"><input type="submit" value="Save draft">' +
                '<svg width="72" height="32"><g role="button"><title>Zoom</title><rect width="72" height="32"/></g></svg>';
            plan.querySelector('g').addEventListener('click', () => plan.dataset.zoomed = 'yes');
            """)
        _ = try await handle("Save draft")
        let zoom = try await action("click", extra: ["element": handle("Zoom")])
        let zoomed = try await tab.web.evaluateJavaScript("plan.dataset.zoomed")
        try require(zoom["clicked"] as? Bool == true && zoomed as? String == "yes", "A labeled SVG control missed its click")
        _ = try await tab.web.evaluateJavaScript("""
            plan.style.cssText = 'position:fixed;left:10px;top:20px;width:160px;height:80px;overflow:auto;z-index:5';
            plan.innerHTML = '<div style="width:420px;height:350px">Pan here</div>';
            const priorY = scrollY;
            """)
        let pan = try await action("scroll", extra: ["x": 30, "y": 50, "dx": 45, "dy": 90])
        let scrolled = try await tab.web.evaluateJavaScript("plan.scrollLeft === 45 && plan.scrollTop === 90 && scrollY === priorY")
        try require((pan["scroll"] as? [String: Any])?["moved"] as? Bool == true && scrolled as? Bool == true,
                    "Scrolling a panel missed its target or moved the page")
        _ = try await tab.web.evaluateJavaScript("""
            plan.innerHTML = Array.from({length: 170}, (_, i) => '<button style="display:block">Row ' + i + '</button>').join('');
            plan.scrollTop = plan.scrollHeight;
            plan.onclick = e => plan.dataset.row = e.target.textContent;
            void 0;
            """)
        _ = try await action("click", extra: ["element": handle("Row 169")])
        let lastRow = try await tab.web.evaluateJavaScript("plan.dataset.row")
        try require(lastRow as? String == "Row 169", "A long form kept returning only its first controls after a scroll")
        _ = try await tab.web.evaluateJavaScript("plan.remove()")
        let details = try await handle("Details")
        _ = try await tab.web.evaluateJavaScript("document.querySelector('#details').value += 'y'; void 0")
        let expanded = try await action("type", extra: ["element": details, "text": "Wrong replacement"])
        try require(expanded["ok"] as? Bool == false, "Overwrote text appended beyond the handle limit")
        let submitter = try await handle("Submit")
        _ = try await tab.web.evaluateJavaScript("document.querySelector('#submitter').formAction = '/second'")
        let changedTarget = try await action("click", extra: ["element": submitter])
        try require(changedTarget["ok"] as? Bool == false, "Accepted a changed form destination")
        let form = try await action("snapshot", extra: ["rect": NSNull()])
        try require(form["image_base64"] is HelixSnapshotPayload, "A visible masked password field blocked the screenshot")
        let link = try await handle("Action")
        let clickedAction = try await action("click", extra: ["element": link])
        try require(clickedAction["ok"] as? Bool == true, "A JavaScript link could not be clicked")
        try require((try await action("read")["text"] as? String)?.contains("Link worked") == true,
                    "WebKit did not run the page's link")
        try require(opened.isEmpty, "A page opened an external app without a click")
        for (label, expected) in [("Email", "mailto:contact@example.invalid"), ("Phone", "tel:+12025550123")] {
            let contact = try await handle(label)
            let result = try await action("click", extra: ["element": contact])
            for _ in 0..<80 where opened.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
            try require(result["ok"] as? Bool == true && opened == [expected], "Failed to route " + label)
            opened.removeAll()
        }
        print("Verified live — JavaScript link and explicit mail and phone links with a simulated system opener")
        let name = try await handle("Name")
        let changed = try await action("type", extra: ["element": name, "text": "Ada"])
        try require(changed["matches"] as? Bool == true, "The selected field was not updated")
        let replay = try await action("type", extra: ["element": name, "text": "wrong"])
        try require(replay["ok"] as? Bool == false, "A stale control was accepted")
        // Astra can read the input and submit button together. Typing must
        // consume the input's ID without discarding the unchanged button.
        guard let formFields = try await action("read")["elements"] as? [[String: Any]],
              let editor = formFields.first(where: { $0["label"] as? String == "Note" })?["id"] as? String,
              let submit = formFields.first(where: { $0["label"] as? String == "Check" })?["id"] as? String else {
            throw HelixBrowserError("Missing form controls")
        }
        let edited = try await action("type", extra: ["element": editor, "text": "Updated <plain text>\nΚαλημέρα"])
        try require(edited["matches"] as? Bool == true, "The editable region did not accept plain text")
        let submitted = try await action("click", extra: ["element": submit])
        try require(submitted["ok"] as? Bool == true, "Typing invalidated an unchanged submit button")
        let checked = try await action("read")
        try require((checked["text"] as? String)?.contains("Correct field") == true, "The form did not confirm its values")
        let shot = try await action("snapshot", extra: ["rect": ["x": 0, "y": 0, "width": 150, "height": 100]])
        try require(shot["image_base64"] is HelixSnapshotPayload, "No image from the controlled area")
        print("Verified live — WebKit form, editable region, stale control rejection, protected field, iframe snapshot")
        func waitForPage(_ path: String) async throws {
            for _ in 0..<200 {
                try await Task.sleep(for: .milliseconds(25))
                if !tab.loading && tab.web.url?.path == path && tab.failure == nil { return }
            }
            throw HelixBrowserError("Failed to reach " + path)
        }
        let external = try await handle("Other site")
        let clicked = try await action("click", extra: ["element": external])
        try require(clicked["ok"] as? Bool == true, "Could not click a link to another site")
        try await waitForPage("/linked")
        guard let destination = tab.origin, destination != root else { throw HelixBrowserError("Origin did not change") }
        _ = try await handle("Check")
        tab.load(URL(string: destination + "/redirect")!)
        try await waitForPage("/arrived")
        try require(tab.origin == root, "Could not follow a cross-site redirect")
        print("Verified live — link and redirect between loopback origins")
        let broker = HelixBrowserBroker(store: store, script: script)
        let status = await broker.execute(["surface": "mac", "action": "status", "owner": "fixture"])
        if HelixBrowserSafety.unlocked() {
            try require(status["ok"] as? Bool == true, "Could not read Mac control status")
        } else {
            try require(status["ok"] as? Bool == false && status["requires_user"] as? Bool == true &&
                        status["error"] as? String == "Unlock this Mac to continue." && !broker.paused,
                        "A locked desktop should report the lock without requesting manual handoff")
            print("Verified live — locked desktop reported without pausing control. Foreground access not exercised.")
        }
        if status["accessibility"] as? Bool == false {
            let denied = await broker.execute(["surface": "mac", "action": "read", "owner": "fixture", "bundle": "org.helix.fixture.form.denied"])
            try require((denied["error"] as? String)?.contains("Accessibility") == true, "Access denial not reported")
            print("Verified live — macOS denied Accessibility, no permission request")
        }
        broker.handoff()
        try require(!broker.paused, "A shortcut paused controls when no action was active")
        print("Verified locally — idle handoff does not pause future actions")
        try await Task.sleep(for: .milliseconds(750))
    }

    @MainActor
    static func windowSmoke(_ root: String, script: String) async throws {
        let broker = HelixBrowserBroker(store: .nonPersistent(), script: script)
        // Release the fixture's references to closed pages before asking
        // WebKit to flush their caches. Keep the viewer for the teardown check.
        let viewer = try await exerciseTaskTabs(root, broker: broker)
        await broker.clearProfile()
        try require(broker.agentTabs.isEmpty && broker.agentTab == nil && viewer.contentView == nil && !broker.isPresented, "Clearing left browser tabs behind")
        print("Verified live — background clicks, drags, keys, scripts, cancellation, tab ownership and manual control")
    }

    @MainActor
    static func exerciseTaskTabs(_ root: String, broker: HelixBrowserBroker) async throws -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 28, y: 28, width: 680, height: 520),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.title = "Helix Browser Fixture"
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        window.contentView = NSHostingView(rootView: PanelFixture(broker: broker))
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        func attached(_ tab: HelixWebTab?) async -> Bool {
            for _ in 0..<60 {
                if let web = tab?.web, web.window === window, web.bounds.width > 0, web.bounds.width <= 380.5 { return true }
                try? await Task.sleep(for: .milliseconds(25))
            }
            return false
        }
        broker.toggle()
        try require(await attached(broker.current) && broker.current?.web.url == nil,
                    "An empty browser must open in the existing window without navigating")
        broker.toggle()
        try require(!broker.isPresented && !broker.paused, "Closing an idle panel must not pause controls")
        if let tab = broker.current { broker.close(tab) }
        func run(_ action: String, _ extra: [String: Any] = [:], caller: String = "fixture") async -> [String: Any] {
            var data: [String: Any] = ["surface": "browser", "owner": caller, "action": action]
            data.merge(extra) { first, _ in first }
            return await broker.execute(data)
        }
        var requestedActivation = false
        let observer = NotificationCenter.default.publisher(for: .init("HelixRevealBrowserPanel"), object: broker)
            .sink { _ in requestedActivation = true }
        defer { observer.cancel() }
        let draftEditor = NSTextField(string: "Unsent")
        window.contentView?.addSubview(draftEditor)
        try require(window.makeFirstResponder(draftEditor), "The draft did not get focus")
        let draftResponder = window.firstResponder
        let download = await run("open", ["url": root + "/attachment"])
        guard let id = download["tab"] as? String, let fileTab = broker.agentTab else {
            throw HelixBrowserError("The attachment did not open in a task tab")
        }
        for _ in 0..<100 where fileTab.transfer.isEmpty { try await Task.sleep(for: .milliseconds(20)) }
        let fileStatus = await run("status", ["tab": id])
        try require((fileStatus["file_status"] as? String)?.contains("Watch Browser") == true &&
                    fileTab.web.window?.isVisible == false,
                    "A hidden download failed silently or opened a dialog")
        guard let parked = fileTab.web.window else { throw HelixBrowserError("Missing task window") }
        parked.ignoresMouseEvents = true
        parked.orderBack(nil)
        _ = await run("close", ["tab": id])
        try require(parked.isVisible && parked.contentView != nil && broker.agentTab == nil,
                    "Closing the last page removed the viewer from its desktop")
        parked.performClose(nil)
        broker.agentMediaPaused = true
        let first = await run("open", ["url": root + "/redirect"])
        try require(!broker.isPresented && window.firstResponder === draftResponder,
                    "Opening a task page displaced the draft or opened the panel")
        try require(first["ok"] as? Bool == true, first["error"] as? String ?? "The browser did not open the first tab")
        try require(first["origin"] as? String == broker.agentTab?.origin && broker.agentTab?.origin != root,
                    "A redirect must expose the destination site")
        guard let viewer = broker.agentTab?.web.window, viewer === parked, viewer !== window, !viewer.isVisible,
              !viewer.isKeyWindow, broker.agentTab?.pointer?.window === viewer else {
            throw HelixBrowserError("A task page should start in its own hidden window")
        }
        viewer.ignoresMouseEvents = true
        // Switching themes without changing the Mac's light/dark mode
        // should recolor the viewer without replacing its page or focus.
        let appearance = HelixAppearance()
        broker.observeAppearance(appearance)
        guard let taskPage = broker.agentTab, let cursor = taskPage.pointer,
              let host = viewer.contentView else { throw HelixBrowserError("Missing task page") }
        let focus = viewer.firstResponder
        cursor.show(at: CGPoint(x: 30, y: 30))
        func accent() -> CGColor? {
            (cursor.layer?.sublayers?.first?.sublayers?.first as? CAShapeLayer)?.strokeColor
        }
        let priorAccent = accent()
        appearance.style = .gouache
        for _ in 0..<40 where accent() == priorAccent { try await Task.sleep(for: .milliseconds(10)) }
        try require(priorAccent != nil && accent() != nil && accent() != priorAccent &&
                    viewer.contentView === host && viewer.firstResponder === focus &&
                    taskPage.web.window === viewer && taskPage.pointer === cursor,
                    "A theme change left the old pointer color or replaced the task page")
        appearance.style = .instrument
        let target = ["tab": first["tab"] as! String]
        func scriptResult(_ script: String, args: [String: Any] = [:]) async throws -> Any {
            let value = await run("js", ["tab": target["tab"]!, "script": script, "args": args])
            guard value["ok"] as? Bool == true, let result = value["result"] else {
                throw HelixBrowserError(value["error"] as? String ?? "Browser script failed")
            }
            return result
        }
        // A silent graph exercises Web Audio without making a sound during the check.
        _ = try await scriptResult("""
            const context = window.silentContext = new AudioContext();
            const gain = context.createGain(), source = context.createOscillator();
            gain.gain.value = 0;
            source.connect(gain).connect(context.destination);
            source.start();
            context.resume();
            """)
        func mediaTime() async throws -> Double {
            guard let value = try await scriptResult("return silentContext.currentTime") as? Double else {
                throw HelixBrowserError("Missing the silent audio clock")
            }
            return value
        }
        try await Task.sleep(for: .milliseconds(320))
        let quiet = try await mediaTime()
        try await Task.sleep(for: .milliseconds(220))
        try require(try await mediaTime() == quiet, "A task page played audio with media paused")
        broker.agentMediaPaused = false
        // Resume the existing page and wait for WebKit to start its audio clock.
        _ = try await scriptResult("silentContext.resume()")
        for _ in 0..<60 {
            if try await mediaTime() > quiet { break }
            try await Task.sleep(for: .milliseconds(25))
        }
        try require(try await mediaTime() > quiet, "Astra’s browser could not resume media")
        broker.agentMediaPaused = true
        _ = try await scriptResult("silentContext.resume()")
        try await Task.sleep(for: .milliseconds(250))
        let paused = try await mediaTime()
        try await Task.sleep(for: .milliseconds(180))
        try require(try await mediaTime() == paused, "An open tab resumed playback while paused")
        broker.agentMediaPaused = false
        _ = try await scriptResult("silentContext.close()")
        // Background WebKit can defer the first frame of a canvas indefinitely.
        _ = try await scriptResult("""
            const frame = document.createElement("canvas");
            frame.style = "position:fixed;left:10px;top:30px;z-index:10;background:blue;transition:transform 80ms";
            const style = document.createElement("style");
            style.textContent = "@keyframes mark { from { background: blue } to { background: lime } }";
            document.head.append(style);
            frame.onclick = () => {
                frame.style.transform = "rotate(180deg)";
                frame.style.animation = "mark 80ms both";
            };
            frame.width = frame.height = 24;
            document.body.append(frame);
            const ctx = frame.getContext("2d");
            requestAnimationFrame(() => {
                ctx.fillStyle = "red";
                ctx.fillRect(0, 0, 12, 24);
            });
            cancelAnimationFrame(requestAnimationFrame(() => ctx.clearRect(0, 0, 24, 24)));
            """)
        func sample() async throws -> NSColor {
            let shot = await run("snapshot", ["tab": target["tab"]!, "rect": ["x": 10, "y": 30, "width": 20, "height": 20]])
            guard let payload = shot["image_base64"] as? HelixSnapshotPayload,
                  let bytes = Data(base64Encoded: payload.base64), let bitmap = NSBitmapImageRep(data: bytes),
                  let pixel = bitmap.colorAt(x: 5, y: 5)?.usingColorSpace(.sRGB), !viewer.isVisible else {
                throw HelixBrowserError("Missing hidden snapshot")
            }
            return pixel
        }
        let initialColor = try await sample()
        try require(initialColor.redComponent > 0.9, "A hidden snapshot missed the page’s animation frame")
        // A click can start a transition and a keyframe animation on a frozen timeline.
        _ = await run("click", ["tab": target["tab"]!, "x": 22, "y": 42])
        try await Task.sleep(for: .milliseconds(160))
        let rotated = try await sample()
        try require(rotated.redComponent < 0.1, "A hidden snapshot missed the rotated canvas")
        try require(rotated.greenComponent > 0.9, "A hidden snapshot missed the animated mark")
        // One cropped Retina frame must preserve point order and pixel locations.
        let colors = await run("sample", ["tab": target["tab"]!,
            "points": [["x": 29, "y": 42], ["x": 14, "y": 40], ["x": 29, "y": 42]]])
        func matches(_ components: [Int], _ pixel: NSColor) -> Bool {
            let channels = [pixel.redComponent, pixel.greenComponent, pixel.blueComponent]
            return components.count == 3 && zip(components, channels).allSatisfy { abs(CGFloat($0) - 255 * $1) <= 2 }
        }
        guard let rgb = colors["rgb"] as? [[Int]], rgb.count == 3, rgb[0] == rgb[2],
              matches(rgb[0], initialColor), matches(rgb[1], rotated),
              colors["image_base64"] == nil else {
            throw HelixBrowserError("Sampled colors missed their points in the hidden window")
        }
        // A progress indicator may need several idle frames after input.
        // Sleeping off the page cannot advance the hidden document's clock.
        _ = try await scriptResult("""
            const note = document.createElement("output");
            note.id = "pending-progress";
            document.body.append(note);
            let remaining = 5;
            requestAnimationFrame(function next() {
                if (--remaining) requestAnimationFrame(next);
                else note.textContent = "Layout ready";
            });
            """)
        let settled = await run("read", ["tab": target["tab"]!, "settle_ms": 320])
        try require((settled["text"] as? String)?.contains("Layout ready") == true && !viewer.isVisible,
                    "One delayed observation left the hidden layout unfinished")
        _ = try await scriptResult("document.getElementById('pending-progress').remove()")
        // After a visual prompt, the pre-click IDs are stale. The field in
        // the new view must still be empty when Astra comes back to fill it.
        let visual = await run("snapshot", ["tab": target["tab"]!, "empty_fields": true])
        guard let inputs = visual["elements"] as? [[String: Any]], inputs.count == 1,
              inputs.first?["label"] as? String == "Name", let reply = inputs.first?["id"] as? String else {
            throw HelixBrowserError("The visual prompt did not return just the empty field")
        }
        _ = try await broker.agentTab?.web.evaluateJavaScript("document.getElementById('name').value = 'Changed'")
        let old = await run("type", ["tab": target["tab"]!, "element": reply, "text": "Answer"])
        try require(old["ok"] as? Bool == false, "A snapshot field overwrote a later edit")
        // A tab selection must never stand in for choosing an option in a form.
        _ = try await scriptResult("""
            const guests = document.createElement("select");
            const caption = document.createElement("label");
            caption.textContent = "Guests";
            caption.style = "position:fixed;left:260px;top:65px;z-index:10";
            guests.add(new Option("One", "1"));
            guests.add(new Option("Three", "3"));
            const group = document.createElement("optgroup");
            group.disabled = true;
            group.append(new Option("Four", "4"));
            guests.append(group);
            guests.onchange = () => { guests.dataset.saved = guests.value; };
            caption.append(guests);
            document.body.append(caption);
            """)
        let booking = await run("read", target)
        guard let fields = booking["elements"] as? [[String: Any]],
              let field = fields.first(where: { $0["label"] as? String == "Guests" }),
              let guests = field["id"] as? String, let options = field["options"] as? [[String: Any]],
              options.last?["disabled"] as? Bool == true,
              let three = options.first(where: { $0["label"] as? String == "Three" })?["value"] as? String else {
            throw HelixBrowserError("Missing guest selector")
        }
        let choice: [String: Any] = ["tab": target["tab"]!, "element": guests, "value": three]
        let chosen = await run("select", choice)
        let saved = try await scriptResult("return document.querySelector('select').dataset.saved || 'none'")
        try require(chosen["matches"] as? Bool == true && saved as? String == "3",
                    "Selecting a form option only switched tabs")
        _ = try await scriptResult("""
            const field = document.createElement("input");
            field.id = "target";
            field.style = "position:fixed;left:80px;top:60px;width:160px;height:40px;z-index:10";
            document.body.append(field);
            """)
        let tap: [String: Any] = ["tab": target["tab"]!, "x": 102, "y": 82]
        let type: [String: Any] = ["tab": target["tab"]!, "text": "Café"]
        try require(await run("click", tap)["posted"] as? Bool == true, "A field click was lost")
        _ = await run("snapshot", ["tab": target["tab"]!, "empty_fields": true])
        let typed = await run("type", type)
        let value = try await scriptResult("return document.getElementById('target').value")
        try require(typed["ok"] as? Bool == true && value as? String == "Café", "Typing after a coordinate click failed")
        _ = await run("click", tap)
        _ = try await broker.agentTab?.web.evaluateJavaScript("document.getElementById('city').focus()")
        try require(await run("type", type)["ok"] as? Bool == false, "A focus change redirected text")
        let reload = await run("reload", target)
        let reloaded = try await scriptResult("return !document.getElementById('target')")
        try require(reload["ok"] as? Bool == true && reloaded as? Bool == true, "Reload left the old document in place")
        let visited = await run("navigate", ["tab": target["tab"]!, "url": root + "/arrived"])
        try require(visited["origin"] as? String == root && broker.agentTab?.web.window === viewer &&
                    broker.agentTabs.count == 1 && !viewer.isVisible, "Navigation changed tabs or reported the wrong origin")
        #if HELIX_BROWSER_LOAD
        for _ in 0..<12 { _ = await run("read", target) }
        var updates = 0
        let counter = broker.objectWillChange.sink { _ in updates += 1 }
        for _ in 0..<3 {
            updates = 0
            let start = ProcessInfo.processInfo.systemUptime
            let cpu = clock()
            for _ in 0..<300 {
                let reply = await run("read", target)
                try require(reply["ok"] as? Bool == true, "The benchmark lost browser control")
            }
            let elapsed = ProcessInfo.processInfo.systemUptime - start
            let seconds = Double(clock() - cpu) / Double(CLOCKS_PER_SEC)
            print("300 reads, \(updates) broker updates, \(seconds) s client CPU, \(elapsed) s elapsed")
        }
        counter.cancel()
        // The page's content is the same, then a small marker moves before each capture.
        _ = try await scriptResult("""
            const mark = document.createElement('div');
            mark.id = 'mark';
            mark.style = 'position:fixed;width:20px;height:20px;background:rgb(255,0,0);left:0;top:0;z-index:9';
            document.body.append(mark);
            return true;
            """)
        for (moving, compare) in [(false, false), (false, true), (true, false), (true, true)] {
            var wall: [Double] = [], bytes = 0, misses = 0, skipped = 0
            var request: [String: Any] = target
            if compare { request["compare"] = "start" }
            let cpu = clock()
            for i in 0..<30 {
                let x = moving ? 20 + i * 7 : 20
                if moving || i == 0 {
                    _ = try await scriptResult("""
                        document.querySelector('#mark').style.left = args.x + 'px';
                        // A hidden WebKit view can suspend animation frames.
                        // The snapshot itself must reflect the latest paint.
                        return true;
                        """, args: ["x": x])
                }
                let start = ProcessInfo.processInfo.systemUptime
                let shot = await run("snapshot", request)
                wall.append((ProcessInfo.processInfo.systemUptime - start) * 1000)
                if compare { request["compare"] = shot["snapshot_id"] }
                if shot["unchanged"] as? Bool == true {
                    try require(compare && !moving && i > 0, "A changed frame was skipped")
                    skipped += 1
                    continue
                }
                guard let payload = shot["image_base64"] as? HelixSnapshotPayload, let scale = shot["scale_x"] as? CGFloat,
                      let data = Data(base64Encoded: payload.base64), let bitmap = NSBitmapImageRep(data: data) else {
                    throw HelixBrowserError(shot["error"] as? String ?? "No snapshot")
                }
                bytes += payload.base64.count
                func red(_ point: Int) -> Bool {
                    let color = bitmap.colorAt(x: Int(CGFloat(point) * scale), y: Int(10 * scale))?.usingColorSpace(.sRGB)
                    return (color?.redComponent ?? 0) > 0.8 && (color?.greenComponent ?? 1) < 0.4
                }
                if !red(x + 2) || !red(x + 17) || red(x - 2) || red(x + 22) { misses += 1 }
            }
            wall.sort()
            print("30 \(moving ? "changed" : "unchanged") snapshots, median \(wall[15]) ms, worst \(wall[29]) ms,",
                  "\(skipped) skipped, \(bytes) base64 bytes total, \(Double(clock() - cpu) / Double(CLOCKS_PER_SEC)) s client CPU with checks, \(misses) misplaced")
            try require(misses == 0, "A snapshot missed the current marker position")
        }
        _ = try await scriptResult("document.querySelector('#mark').remove(); return true;")
        #endif
        // Render a surface that has no action ID and records real page input.
        _ = try await scriptResult("""
            const board = document.createElement("canvas");
            board.id = "board";
            board.width = 270;
            board.height = 110;
            board.style = "position:fixed;left:40px;top:65px;width:270px;height:110px;z-index:5";
            board.getContext("2d").fillRect(0, 0, 270, 110);
            document.body.append(board);
            window.touches = [];
            for (const type of ["pointerdown", "pointermove", "pointerup", "click"]) {
                board.addEventListener(type, e => {
                    if (type === "pointermove" && e.isTrusted && !e.buttons && !e.pressure)
                        touches.push(["move", e.clientX, e.clientY].join(":"));
                    const held = type === "pointerdown" || type === "pointermove";
                    if (e.isTrusted && e.buttons === (held ? 1 : 0)) touches.push([type, e.clientX, e.clientY].join(":"));
                });
            }
            """)
        let layout = await run("read", target)
        guard let regions = layout["regions"] as? [[String: Any]],
              let crop = regions.first(where: { $0["kind"] as? String == "canvas" })?["rect"] as? [String: Int],
              crop == ["x": 40, "y": 65, "width": 270, "height": 110],
              regions.contains(where: { $0["kind"] as? String == "iframe" && $0["id"] == nil }) else {
            throw HelixBrowserError("A read missed the canvas or embedded frame")
        }
        func capture(_ compare: String, format: String = "png") async -> [String: Any] {
            await run("snapshot", ["tab": target["tab"]!, "compare": compare, "rect": crop, "format": format])
        }
        let before = await capture("start")
        guard let token = before["snapshot_id"] as? String, before["image_base64"] is HelixSnapshotPayload else {
            throw HelixBrowserError("Could not start watching the canvas")
        }
        let moved = await run("move", ["tab": target["tab"]!, "x": 81, "y": 103])
        let hovered = try await scriptResult("""
            return touches.includes("move:81:103") && document.getElementById("board").matches(":hover")
                && !touches.some(e => e.startsWith("click:") || e.startsWith("pointerdown:"));
            """)
        try require(moved["posted"] as? Bool == true && hovered as? Bool == true &&
                    !viewer.isVisible && window.firstResponder === draftResponder, "A background hover missed its target or pressed a button")
        _ = try await scriptResult("""
            window.gestures = [];
            for (const name of ["pointerdown", "pointerup", "click", "contextmenu"]) {
                document.getElementById("board").addEventListener(name, e => {
                    if (e.isTrusted) gestures.push([name, e.button, e.buttons, e.shiftKey, e.clientX].join(":"));
                    if (name === "contextmenu") {
                        if (e.defaultPrevented) gestures.push("page menu only");
                        e.preventDefault();
                    }
                });
            }
            """)
        let alternate = await run("click", ["tab": target["tab"]!, "x": 111, "y": 107, "button": "right"])
        let shifted = await run("click", ["tab": target["tab"]!, "x": 113, "y": 109, "modifiers": ["shift"]])
        let capturedClicks = try await scriptResult("return gestures") as? [String] ?? []
        try require(alternate["posted"] as? Bool == true && shifted["posted"] as? Bool == true &&
                    capturedClicks.contains("pointerdown:2:2:false:111") && capturedClicks.contains("pointerup:2:0:false:111") &&
                    capturedClicks.contains("contextmenu:2:2:false:111") && capturedClicks.contains("page menu only") &&
                    capturedClicks.filter({ $0.hasPrefix("click:") }) == ["click:0:0:true:113"] &&
                    !viewer.isVisible && window.firstResponder === draftResponder,
                    "A modified or secondary click lost its gesture or activated the wrong control")
        let coordinate = await run("click", ["tab": target["tab"]!, "x": 71, "y": 98, "element": NSNull()])
        let pressed = try await scriptResult("return touches.includes('click:71:98');")
        try require(coordinate["posted"] as? Bool == true && pressed as? Bool == true &&
                    !viewer.isVisible && window.firstResponder === draftResponder, "A background click missed the canvas")
        let same = await capture(token)
        try require(same["unchanged"] as? Bool == true && same["image_base64"] == nil,
                    "The click marker changed the captured pixels")
        _ = try await scriptResult("document.querySelector('#board').getContext('2d').clearRect(5, 5, 1, 1);")
        let changed = await capture(token)
        guard let changedID = changed["snapshot_id"] as? String, changedID != token,
              changed["image_base64"] is HelixSnapshotPayload else {
            throw HelixBrowserError("A one-pixel change on the canvas was missed")
        }
        let photo = await capture(changedID, format: "jpeg")
        guard let photoID = photo["snapshot_id"] as? String, photoID != changedID,
              photo["mime_type"] as? String == "image/jpeg", let payload = photo["image_base64"] as? HelixSnapshotPayload,
              let bytes = Data(base64Encoded: payload.base64), bytes.starts(with: [0xff, 0xd8, 0xff]),
              let bitmap = NSBitmapImageRep(data: bytes), bitmap.pixelsWide == before["width"] as? Int,
              bitmap.pixelsHigh == before["height"] as? Int else {
            throw HelixBrowserError("Changing the snapshot format did not return the canvas as a full-size JPEG")
        }
        let repeated = await capture(photoID, format: "jpeg")
        try require(repeated["unchanged"] as? Bool == true, "The same JPEG frame was sent twice")
        _ = try await scriptResult("""
            const board = document.querySelector("#board");
            window.press = {frames: 0, down: false, clicks: 0};
            board.onpointerdown = () => {
                press.down = true;
                requestAnimationFrame(function frame() {
                    if (!press.down) return;
                    press.frames++;
                    requestAnimationFrame(frame);
                });
            };
            board.onpointerup = () => { press.down = false; };
            board.onclick = () => { press.clicks++; };
            """)
        let longPress = await run("click", ["tab": target["tab"]!, "x": 80, "y": 110, "duration_ms": 220])
        let delivered = try await scriptResult("return press.frames >= 2 && !press.down && press.clicks === 1;")
        try require(longPress["posted"] as? Bool == true && delivered as? Bool == true,
                    "The page did not observe a held pointer and a single release")
        let path = [["x": 50, "y": 80], ["x": 100, "y": 90], ["x": 160, "y": 150]]
        let dragged = await run("drag", ["tab": target["tab"]!, "path": path])
        let dragEvents = try await scriptResult("""
            document.querySelector("#board").remove();
            return touches.includes("pointerdown:50:80") && touches.includes("pointermove:100:90")
                && touches.includes("pointerup:160:150");
            """)
        try require(dragged["posted"] as? Bool == true && dragEvents as? Bool == true,
                    "An in-page drag lost the start, intermediate point or release")
        viewer.setContentSize(NSSize(width: 760, height: 580))
        viewer.contentView?.layoutSubtreeIfNeeded()
        let stalePoint = await run("click", ["tab": target["tab"]!, "x": 71, "y": 98])
        try require(stalePoint["ok"] as? Bool == false && stalePoint["outcome_unknown"] as? Bool == false,
                    "A point from a different viewport reached the page")
        let draft = await run("read", target)
        guard let fields = draft["elements"] as? [[String: Any]],
              let initial = fields.first(where: { $0["label"] as? String == "Name" })?["id"] as? String else {
            throw HelixBrowserError("Missing fixture field")
        }
        let page = try await scriptResult("""
            window.keySeen = new Promise(resolve => document.addEventListener('keydown',
                event => resolve(event.key + ':' + event.isTrusted), {once: true}));
            return await Promise.resolve(document.querySelector(args.selector).value);
            """, args: ["selector": "#city"])
        try require(page as? String == "Harbor", "The async script did not receive its arguments")
        let stale = await run("key", target.merging(["key": "enter", "element": initial]) { old, _ in old })
        try require(stale["ok"] as? Bool == false, "JavaScript left stale page handles usable")
        guard let web = broker.agentTab?.web, viewer.makeFirstResponder(web) else {
            throw HelixBrowserError("Browser key target is unavailable")
        }
        let escaped = await run("key", ["tab": target["tab"]!, "key": "escape",
                                        "modifiers": NSNull(), "element": NSNull()])
        let seen = try await scriptResult("return Promise.race([window.keySeen, new Promise(r => setTimeout(r, 1000))]);")
        try require(escaped["posted"] as? Bool == true && seen as? String == "Escape:true" && !broker.paused,
                    "A page key reached the Helix handoff shortcut or missed the page")
        // A key pair sent in one turn is invisible to controls that poll
        // held keys on animation frames, particularly in background tabs.
        _ = try await scriptResult("""
            window.steering = {held: new Set(), frames: 0, released: []};
            const observeKeys = event => {
                if (!event.isTrusted || !["ArrowUp", "ArrowLeft"].includes(event.key)) return;
                event.preventDefault();
                if (event.type === "keydown") {
                    steering.started = event.timeStamp;
                    steering.held.add(event.key);
                    if (steering.held.size === 1) requestAnimationFrame(function frame() {
                        if (steering.held.size === 2) steering.frames++;
                        if (steering.held.size) requestAnimationFrame(frame);
                    });
                } else {
                    steering.elapsed = event.timeStamp - steering.started;
                    steering.held.delete(event.key);
                    steering.released.push(event.key);
                }
            };
            window.addEventListener("keydown", observeKeys);
            window.addEventListener("keyup", observeKeys);
            """)
        let held = await run("key", ["tab": target["tab"]!, "keys": ["ArrowUp", "ArrowLeft"], "duration_ms": 220])
        let steered = try await scriptResult("""
            return steering.elapsed >= 150 && steering.frames >= 2 && !steering.held.size &&
                steering.released.join() === "ArrowLeft,ArrowUp";
            """)
        try require(held["posted"] as? Bool == true && steered as? Bool == true,
                    "A hidden page missed held keys or their releases")
        let holding = Task {
            await run("key", ["tab": target["tab"]!, "key": "ArrowUp", "duration_ms": 10_000])
        }
        var pressedArrow = false
        for _ in 0..<100 {
            if try await web.evaluateJavaScript("steering.held.has('ArrowUp')") as? Bool == true {
                pressedArrow = true
                break
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        broker.handoff()
        let holdResult = await holding.value
        broker.resume()
        let released = try await scriptResult("return !steering.held.size && steering.released.length === 3;")
        try require(pressedArrow && holdResult["outcome_unknown"] as? Bool == true && released as? Bool == true,
                    "Handoff failed to interrupt a held key and release it once")
        let fresh = await run("read", target)["elements"] as? [[String: Any]]
        guard let name = fresh?.first(where: { $0["label"] as? String == "Name" })?["id"] as? String else {
            throw HelixBrowserError("No field for the browser focus check")
        }
        let tabKey = await run("key", target.merging(["key": "tab", "element": name]) { old, _ in old })
        let next = try await scriptResult("return document.activeElement.id;")
        try require(tabKey["posted"] as? Bool == true && next as? String == "city",
                    "Tab did not move focus from the requested field")
        let failed = await run("js", target.merging(["script": "throw new Error('fixture failed');"]) { old, _ in old })
        try require(failed["outcome_unknown"] as? Bool == true &&
                    (failed["error"] as? String)?.contains("fixture failed") == true,
                    "An exception after script dispatch was reported as a rejected action")
        let loaded = await run("read", target)
        try require(loaded["ok"] as? Bool == true, "The task tab did not load")
        guard let controls = loaded["elements"] as? [[String: Any]],
              let popup = controls.first(where: { $0["label"] as? String == "Popup" })?["id"] as? String
            else { throw HelixBrowserError("Fixture popup control missing") }
        let second = await run("click", target.merging(["element": popup]) { first, _ in first })
        for _ in 0..<100 {
            if broker.agentTabs.count == 2 && broker.agentTab?.address.hasSuffix("/dialog") == true { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        try require(second["ok"] as? Bool == true && broker.agentTabs.count == 2 &&
                    broker.agentTab?.address.hasSuffix("/dialog") == true, "The linked popup did not open in a new tab")
        try require(await run("read", target)["ok"] as? Bool == false, "Cross-tab input accepted")
        try require(await run("select", target, caller: "unrelated")["ok"] as? Bool == false, "Other task selected a tab")
        let child = await run("open", ["url": root + "/login"], caller: "child")
        try require(child["ok"] as? Bool == true, "One task held the browser while waiting for a subagent")
        let childTabs = await run("tabs", caller: "child")["tabs"] as? [[String: Any]]
        try require(childTabs?.count == 1, "The child task received unrelated tabs")
        let closed = await run("close", ["tab": child["tab"] as! String], caller: "child")
        try require(closed["ok"] as? Bool == true, "Could not close the child tab")
        broker.cancel(owner: "child")
        try require(await run("select", target)["ok"] as? Bool == true, "Tab selection failed")
        try await Task.sleep(for: .milliseconds(250))
        try require(await run("read", target)["ok"] as? Bool == true, "Selection did not restore the page")
        let probe = PickerProbe()
        let last = await run("read", target)
        guard let tab = broker.agentTab, let rows = last["elements"] as? [[String: Any]],
              let control = rows.first(where: { $0["label"] as? String == "Attachment" })?["id"] as? String
        else { throw HelixBrowserError("Fixture attachment control missing") }
        tab.web.uiDelegate = probe
        let blocked = await run("upload", target.merging(["element": control]) { first, _ in first })
        try require(blocked["requires_user"] as? Bool == true && !probe.requested && !viewer.isVisible,
                    "An unseen file request opened a picker or brought the window forward")
        viewer.orderBack(nil)
        let result = await run("upload", target.merging(["element":control]) { original, _ in original })
        for _ in 0..<50 {
            if probe.requested { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        try require(result["ok"] as? Bool == true && probe.requested, "WebKit did not request a user file picker")
        tab.web.uiDelegate = tab
        viewer.performClose(nil)
        try require(!viewer.isVisible && !broker.paused && broker.hasControl,
                    "Closing the viewer stopped the task")
        let status = await run("status", target)
        try require(status["visible"] as? Bool == false && status["selected"] as? Bool == true,
                    "The task confused the selected tab with a visible window")
        let hiddenRead = await run("read", target)
        try require(hiddenRead["ok"] as? Bool == true && !viewer.isVisible,
                    "Working in a hidden tab revealed the browser")
        try require(window.firstResponder === draftResponder, "A page took focus away from the draft")
        viewer.orderBack(nil)
        // Send events only inside this fixture process and its disposable window.
        func key(_ code: UInt16, _ text: String, modifiers: NSEvent.ModifierFlags = []) throws {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: viewer.windowNumber,
                context: nil, characters: text, charactersIgnoringModifiers: text, isARepeat: false, keyCode: code)
            else { throw HelixBrowserError("Could not create a local keyboard event") }
            NSApp.sendEvent(event)
        }
        try require(viewer.makeFirstResponder(tab.web), "The browser did not accept focus")
        try key(47, ".", modifiers: .command)
        try require(broker.hasControl && !broker.paused, "The browser took over Command-period")
        try key(53, "\u{1b}")
        try require(broker.paused && !broker.hasControl, "Escape did not stop browser control")
        broker.resume()
        try require(await run("read", target)["ok"] as? Bool == true, "Browser did not resume after Escape")
        func click(_ point: NSPoint, in targetWindow: NSWindow) throws {
            for kind in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                guard let event = NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: targetWindow.windowNumber,
                    context: nil, eventNumber: 1, clickCount: 1, pressure: 1) else {
                    throw HelixBrowserError("Could not create a local fixture event")
                }
                NSApp.sendEvent(event)
            }
        }
        try click(NSPoint(x: 15, y: 30), in: window)
        try require(!broker.paused, "A click outside the browser interrupted control")
        try click(tab.web.convert(NSPoint(x: 80, y: 160), to: nil), in: viewer)
        try require(broker.paused && broker.owner == nil, "Clicking in the web view did not return manual control")
        try require(await run("select", target)["ok"] as? Bool == false, "Manual takeover did not stop tab changes")
        broker.resume()
        let waiting = Task {
            await run("js", target.merging(["script": """
                window.abortState = "running";
                signal.addEventListener("abort", () => { window.abortState = "stopped"; });
                await new Promise(() => {});
                """]) { first, _ in first })
        }
        for _ in 0..<80 {
            if try await tab.web.evaluateJavaScript("window.abortState") as? String == "running" { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        try require(broker.hasControl && broker.owner == nil && broker.state == "Using the browser",
                    "Settings missed an in-flight script before the first successful action")
        broker.handoff()
        let interrupted = await waiting.value
        let abortState = try await tab.web.evaluateJavaScript("window.abortState") as? String
        try require(interrupted["outcome_unknown"] as? Bool == true && abortState == "stopped",
                    "A handoff left a browser script waiting")
        broker.resume()
        window.orderOut(nil)
        viewer.orderOut(nil)
        let hidden = await run("open", ["url": root + "/hidden"])
        try require(hidden["ok"] as? Bool == true && broker.agentTab?.web.window === viewer &&
                    !viewer.isVisible && !window.isVisible && !broker.paused && broker.current == nil,
                    "Opening a hidden page activated a window or displaced a manual tab")
        try require(!requestedActivation, "An agent tried to bring Helix to the front")
        return viewer
    }

    @MainActor
    static func realMac() async throws {
        guard AXIsProcessTrusted() else {
            print("Blocked — Accessibility is unavailable. No prompt requested.")
            exit(77)
        }
        let bundle = CommandLine.arguments[2]
        let scratch = URL(fileURLWithPath: CommandLine.arguments[3])
        let pid = pid_t(CommandLine.arguments[4])!
        for _ in 0..<100 {
            if FileManager.default.fileExists(atPath: scratch.appendingPathComponent("ready").path) { break }
            try await Task.sleep(for: .milliseconds(50))
        }
        guard bundle.hasPrefix("org.helix.fixture.form."), let fixture = NSRunningApplication(processIdentifier: pid),
              fixture.bundleIdentifier == bundle,
              fixture.bundleURL?.resolvingSymlinksInPath() == scratch.appendingPathComponent("Form.app").resolvingSymlinksInPath()
        else { throw HelixBrowserError("Unexpected fixture identity") }
        let broker = HelixBrowserBroker.shared
        // Simulate a rejected AppKit activation from a background controller.
        // The fallback must actually bring this process to the front.
        var declined: pid_t?
        let background = HelixMacControl(requestActivation: { app in
            declined = app.processIdentifier
            return false
        })
        let recovered = try await background.run("focus", request: ["bundle": bundle], active: {
            !fixture.isTerminated && HelixBrowserSafety.unlocked()
        })
        try require(declined == pid && recovered["pid"] as? pid_t == pid &&
                    NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
                    "Could not recover focus after a declined activation")
        let focusedApp = await broker.execute(["owner": "fixture", "surface": "mac", "bundle": bundle, "action": "focus"])
        try require(focusedApp["pid"] as? pid_t == pid && focusedApp["active"] as? Bool == true,
                    focusedApp["error"] as? String ?? "The form did not take focus")
        func run(_ action: String, _ extra: [String: Any] = [:]) async throws -> [String: Any] {
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid, !fixture.isTerminated
                else { throw HelixBrowserError("Dedicated test window is not active") }
            var request: [String: Any] = ["owner": "fixture", "surface": "mac", "bundle": bundle, "action": action]
            request.merge(extra) { original, _ in original }
            return await broker.execute(request)
        }
        func field(_ value: String) async throws -> String {
            let read = try await run("read")
            guard read["ok"] as? Bool == true, let rows = read["elements"] as? [[String: Any]],
                  !String(describing: rows).contains("fixture-hidden-value"),
                  rows.contains(where: { $0["role"] as? String == "protected" }),
                  let name = rows.first(where: { $0["value"] as? String == value && $0["focused"] as? Bool == true }),
                  let id = name["id"] as? String else {
                throw HelixBrowserError((read["error"] as? String) ?? "Focused or protected field not matched")
            }
            return id
        }
        try await Task.sleep(for: .milliseconds(300))
        let capture = CommandLine.arguments.contains("--capture-fixture") && CGPreflightScreenCaptureAccess()
        let missing = bundle + ".unavailable"
        let failedFocus = await broker.execute(["owner": "fixture", "surface": "mac", "action": "focus", "bundle": missing])
        let previous = try await field("Original")
        let inactive = await broker.execute(["owner": "fixture", "surface": "mac", "action": "inspect",
                                             "bundle": missing, "x": 10, "y": 10])
        let reuse = try await run("type", ["element": previous, "text": "Stale"])
        try require(reuse["ok"] as? Bool == false, "An inactive app check left a previous element usable")
        for result in [failedFocus, inactive] {
            try require(result["ok"] as? Bool == false && result["outcome_unknown"] as? Bool == false &&
                        result["requested_bundle"] as? String == missing && result["foreground_bundle"] as? String == bundle &&
                        (result["error"] as? String)?.contains(missing) == true,
                        "Missing foreground or target after a failed Mac action")
        }
        let first = try await run("read")
        guard let firstHeight = first["window_height"] as? CGFloat else { throw HelixBrowserError("Missing form size") }
        let secure = try await run("inspect", ["x": 150, "y": firstHeight - 69])
        let masked = secure["elements"] as? [[String: Any]]
        try require(masked?.count == 1 && masked?.first?["role"] as? String == "protected" &&
                    masked?.first?["id"] == nil && masked?.first?["value"] == nil,
                    "A point inspection exposed a protected field")
        let inspected = try await run("inspect", ["x": 150, "y": firstHeight - 149])
        guard let items = inspected["elements"] as? [[String: Any]], items.count == 1,
              items[0]["value"] as? String == "Original", let id = items[0]["id"] as? String else {
            throw HelixBrowserError("Point inspection missed the first field")
        }
        if capture {
            let area = ["x": 10, "y": firstHeight - 165, "width": 280, "height": 32]
            let photo = try await run("snapshot", ["format": "jpeg", "rect": area])
            try require(photo["mime_type"] as? String == "image/jpeg", "No JPEG of the focused field")
        }
        let changed = try await run("type", ["element": id, "text": "Alan"])
        try require(changed["matches"] as? Bool == true, "Actual AX change not confirmed")
        let controls = try await run("read")["elements"] as? [[String: Any]]
        guard let checkbox = controls?.first(where: { $0["role"] as? String == "AXCheckBox" }),
              checkbox["value"] as? String == "0", let checkboxID = checkbox["id"] as? String else {
            throw HelixBrowserError("Missing checkbox state")
        }
        try Data().write(to: scratch.appendingPathComponent("toggle"))
        let toggled = scratch.appendingPathComponent("toggled")
        for _ in 0..<100 {
            if FileManager.default.fileExists(atPath: toggled.path) { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        try require(FileManager.default.fileExists(atPath: toggled.path), "Fixture did not toggle the checkbox")
        let retry = try await run("click", ["element": checkboxID])
        try require(retry["ok"] as? Bool == false, "Accepted an outdated checkbox state")
        let choices = try await run("read")["elements"] as? [[String: Any]]
        guard let cityID = choices?.first(where: { $0["label"] as? String == "City" })?["id"] as? String,
              choices?.contains(where: { $0["role"] as? String == "AXRadioButton" && $0["value"] as? String == "1" }) == true
        else { throw HelixBrowserError("The field placeholder or radio state is missing") }
        // The app supplies a new value as the field gains focus. Stop before
        // writing, then make both edits with fresh IDs from the same read.
        let edit = try await run("type", ["element": cityID, "text": "Overwrite", "focus_field": true])
        guard edit["ok"] as? Bool == false, let form = try await run("read")["elements"] as? [[String: Any]],
              let suggested = form.first(where: { $0["value"] as? String == "Suggested" })?["id"] as? String,
              let nameID = form.first(where: { $0["value"] as? String == "Alan" })?["id"] as? String else {
            throw HelixBrowserError("A change during focus went unnoticed")
        }
        let moved = try await run("type", ["element": suggested, "text": "Split", "focus_field": true])
        try require(moved["matches"] as? Bool == true, "The new city was not confirmed")
        let returned = try await run("type", ["element": nameID, "text": "Ada", "focus_field": true])
        try require(returned["matches"] as? Bool == true, "An unused edit target was lost after a checked focus move")
        print("Verified live — field placeholder, radio state, changed value on focus and two edits from one read")
        let stale = try await field("Ada")
        if capture {
            let sample = try await run("sample", ["points": [["x": 20, "y": 50]]])
            try require(sample["rgb"] != nil, "No colors from the first window")
        }
        try Data().write(to: scratch.appendingPathComponent("switch"))
        try await Task.sleep(for: .milliseconds(400))
        let wrong = try await run("type", ["element": stale, "text": "Wrong field"])
        try require(wrong["ok"] as? Bool == false, "Focus change accepted a stale field")
        let read = try await run("read")
        guard let rows = read["elements"] as? [[String: Any]],
              let height = read["window_height"] as? CGFloat,
              let field = rows.first(where: { $0["value"] as? String == "Replace me" }),
              let x = field["x"], let y = field["y"] else {
            throw HelixBrowserError("The second field has no click coordinates.")
        }
        if capture {
            let area = ["x": 50, "y": height - 75, "width": 200, "height": 60]
            let screenshot = try await run("snapshot", ["rect": area, "compare": "start"])
            try require(screenshot["image_base64"] is HelixSnapshotPayload && screenshot["width"] as? Int == 200 &&
                        screenshot["height"] as? Int == 60,
                        (screenshot["error"] as? String) ?? "Unexpected screenshot dimensions")
            guard let payload = screenshot["image_base64"] as? HelixSnapshotPayload,
                  let bytes = Data(base64Encoded: payload.base64),
                  let bitmap = NSBitmapImageRep(data: bytes),
                  let center = bitmap.colorAt(x: 100, y: 30)?.usingColorSpace(.sRGB),
                  center.greenComponent > 0.8, center.redComponent < 0.65, center.blueComponent < 0.65 else {
                throw HelixBrowserError("Snapshot pixels missed the window-relative scroll target")
            }
            guard let token = screenshot["snapshot_id"] as? String else { throw HelixBrowserError("No snapshot ID") }
            let repeated = try await run("snapshot", ["rect": area, "compare": token])
            try require(repeated["unchanged"] as? Bool == true, "The static scroll target changed")
            print("Verified live — 200 × 60 crop from an isolated window with more than 320 controls")
        }
        let wheel = try await run("scroll", ["x": 150, "y": height - 45, "dx": -12, "dy": 48, "element": NSNull()])
        try require(wheel["posted"] as? Bool == true, wheel["error"] as? String ?? "Wheel event failed")
        let click = try await run("click", ["x": x, "y": y, "element": NSNull(), "modifiers": NSNull()])
        try require(click["ok"] as? Bool == true, "Coordinate click with null options failed")
        guard let marker = NSApp.windows.compactMap({ $0 as? HelixMacPointerPanel }).first,
              marker.isVisible, marker.ignoresMouseEvents, !marker.canBecomeKey, !marker.canBecomeMain,
              !marker.collectionBehavior.contains(.canJoinAllSpaces) else {
            throw HelixBrowserError("The click marker is missing or could interrupt the user")
        }
        let rejected = try await run("click", ["element": "expired"])
        try require(rejected["ok"] as? Bool == false && !marker.isVisible, "A rejected click left the old marker visible")
        try await Task.sleep(for: .milliseconds(100))
        let focused = try await run("read")["elements"] as? [[String: Any]]
        try require(focused?.contains(where: { $0["value"] as? String == "Replace me" &&
            $0["focused"] as? Bool == true }) == true, "The wrong field received the click")
        try require(try await run("key", ["key": "a", "modifiers": ["cmd"]])["ok"] as? Bool == true,
                    "The keyboard shortcut failed")
        try require(try await run("type", ["text": "Résumé · 日本語"])["ok"] as? Bool == true, "Unicode typing failed")
        try await Task.sleep(for: .milliseconds(100))
        let typed = try await run("read")
        let updated = typed["elements"] as? [[String: Any]]
        try require(updated?.contains(where: { $0["value"] as? String == "Résumé · 日本語" &&
            $0["focused"] as? Bool == true }) == true, "Events did not type into the intended field")
        print("Verified live — window-relative click, Command-A and Unicode keyboard input")
        let repeated = try await run("click", ["x": x, "y": y])
        try require(repeated["posted"] as? Bool == true && marker.isVisible, "The next click did not restore feedback")
        broker.handoff()
        try require(!marker.isVisible, "The click marker survived handoff")
        let paused = try await run("read")
        try require(paused["requires_user"] as? Bool == true, "Control not paused")
        try Data().write(to: scratch.appendingPathComponent("done"))
    }

    @MainActor
    static func main() {
        NSApplication.shared.setActivationPolicy(CommandLine.arguments[1] == "window" ? .accessory : .prohibited)
        Task { @MainActor in
            do {
                let mode = CommandLine.arguments[1]
                if mode == "window" {
                    let script = try String(contentsOfFile: CommandLine.arguments[4], encoding: .utf8)
                    try await windowSmoke(CommandLine.arguments[3], script: script)
                    exit(0)
                }
                if mode == "mac" { try await realMac(); exit(0) }
                if mode == "login" {
                    try addressAndDownload()
                    try await browserFocus()
                    try checkSelection()
                    try await checkHostIdentity()
                }
                try await exercise(mode, profile: UUID(uuidString: CommandLine.arguments[2])!)
                exit(0)
            } catch {
                print("Browser check failed — \(error)")
                exit(1)
            }
        }
        NSApplication.shared.run()
    }
}
