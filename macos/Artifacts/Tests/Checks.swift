import AppKit
import SwiftUI
import WebKit

/// Exercises the exported document with a test-only observer in WebKit's
/// isolated client world. The production application never loads this page.
@MainActor
private final class OfflineCheck: NSObject, WKScriptMessageHandler, WKNavigationDelegate, WKURLSchemeHandler {
    private var outcome: String?
    private var child: WKFrameInfo?
    private var requestedResource = false

    func verify(_ data: Data) async throws {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.setURLSchemeHandler(self, forURLScheme: "helix-fixture")
        let controller = configuration.userContentController
        controller.add(self, contentWorld: .defaultClient, name: "check")
        defer { controller.removeScriptMessageHandler(forName: "check", contentWorld: .defaultClient) }
        controller.addUserScript(WKUserScript(source: Self.exercise, injectionTime: .atDocumentEnd,
                                               forMainFrameOnly: false, in: .defaultClient))
        let page = WKWebView(frame: CGRect(x: 0, y: 0, width: 750, height: 650), configuration: configuration)
        page.navigationDelegate = self
        page.loadHTMLString(String(decoding: data, as: UTF8.self), baseURL: nil)
        let deadline = ContinuousClock.now + .seconds(8)
        while outcome == nil, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        guard outcome == "ok", let child else { throw CheckFailure(message: outcome ?? "WebKit timed out") }
        // Probe the page's own world. The scheme has no connection to a network
        // or native tools, even if a policy regression lets a request through.
        let blocked = try await page.callAsyncJavaScript("""
            if (window.webkit?.messageHandlers?.check || window.helix) return false;
            try { void localStorage.length; return false; } catch {}
            try { await fetch('helix-fixture://example/private'); return false; } catch {}
            return true;
            """, arguments: [:], in: child, contentWorld: .page)
        guard blocked as? Bool == true, !requestedResource else {
            throw CheckFailure(message: "Unexpected storage, bridge or resource access")
        }
    }

    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        requestedResource = true
        urlSchemeTask.didFailWithError(URLError(.noPermissionsToReadFile))
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {}

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        guard navigationAction.request.url?.scheme == "about" else {
            outcome = "Unexpected navigation"
            decisionHandler(.cancel)
            return
        }
        decisionHandler(.allow)
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !message.frameInfo.isMainFrame, outcome == nil else { return }
        child = message.frameInfo
        outcome = message.body as? String ?? "Invalid response"
    }

    private static let exercise = #"""
    if (window !== top) {
      function check() {
        const q = s => document.querySelector(s);
        if (!q('main') || !q('output')) return 'The trusted script did not run';
        let isolated = false;
        try { void top.document.body; } catch { isolated = true; }
        if (!isolated) return 'The preview can access its parent';
        if (q('#custom')) {
          if (q('output').textContent !== '0') return 'An exported page contains private state';
          q('button').click();
          return q('output').textContent === '1' ? 'ok' : 'The custom page did not run';
        }
        if (q('a,img,form,video,embed,object,script[src],iframe')) return 'A literal became markup';
        if (document.body.textContent.includes('PRIVATE_EDIT')) return 'A private edit escaped';
        const description = q('h1').textContent;
        if (!description.includes('<img')) return 'The sample string did not round-trip';
        const before = q('output').textContent;
        const type = description.split(' ')[0];
        if (type === 'chart') {
          if (!before.includes('Wednesday') || !before.includes('42')) return 'Lost chart selection';
          const picker = q('select');
          picker.value = 0;
          picker.dispatchEvent(new Event('change'));
        } else if (type === 'diagram') {
          if (!before.includes('Ridge')) return 'Lost node selection';
          q('[data-node="0"]').dispatchEvent(new MouseEvent('click'));
        } else if (type === 'simulation') {
          if (!before.includes('5 %')) return 'Lost simulation parameter';
          const slider = q('input');
          slider.value = 2;
          slider.dispatchEvent(new Event('input'));
        } else if (type === 'mockup') {
          if (!before.includes('Previewed') || q('input').value !== 'Sample') return 'Lost preview action';
          q('input').value = 'Local edit';
          q('main > div:last-of-type button').click();
        } else return 'Unknown type';
        return q('output').textContent !== before ? 'ok' : 'The interactive selection did not change';
      }
      try { window.webkit.messageHandlers.check.postMessage(check()); }
      catch { window.webkit.messageHandlers.check.postMessage('Exported interaction failed'); }
    }
    """#
}

/// Notices lookups of a `.local` name, which macOS sends as multicast.
private final class LookupTrap {
    private let fd = socket(AF_INET, SOCK_DGRAM, 0)
    let name = "helix-" + UUID().uuidString.lowercased()

    init() {
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &on, socklen_t(MemoryLayout<Int32>.size))
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = UInt16(5353).bigEndian
        _ = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        var group = ip_mreq(imr_multiaddr: in_addr(s_addr: inet_addr("224.0.0.251")), imr_interface: in_addr())
        setsockopt(fd, IPPROTO_IP, IP_ADD_MEMBERSHIP, &group, socklen_t(MemoryLayout<ip_mreq>.size))
        _ = fcntl(fd, F_SETFL, O_NONBLOCK)
    }

    deinit { close(fd) }

    func sprung() -> Bool {
        var bytes = [UInt8](repeating: 0, count: 9000), hit = false
        while case let count = recv(fd, &bytes, bytes.count, 0), count >= 0 {
            if Data(bytes.prefix(count)).range(of: Data(name.utf8)) != nil { hit = true }
        }
        return hit
    }
}

/// Loopback listeners that notice any packet or connection from a page.
private final class NetworkTrap {
    private let udp = NetworkTrap.open(SOCK_DGRAM), tcp = NetworkTrap.open(SOCK_STREAM)
    var udpPort: UInt16 { Self.port(udp) }
    var tcpPort: UInt16 { Self.port(tcp) }

    /// Leave the control page's navigation pending until WebKit starts both requests.
    func bothReady() -> Bool {
        var sockets = [pollfd(fd: udp, events: Int16(POLLIN), revents: 0),
                       pollfd(fd: tcp, events: Int16(POLLIN), revents: 0)]
        return poll(&sockets, 2, 0) == 2
    }

    /// Whether something arrived since the last call.
    func sprung() -> (udp: Bool, tcp: Bool) {
        var bytes = [UInt8](repeating: 0, count: 2048)
        var hit = (udp: false, tcp: false)
        while recv(udp, &bytes, bytes.count, 0) >= 0 { hit.udp = true }
        while case let peer = accept(tcp, nil, nil), peer >= 0 { close(peer); hit.tcp = true }
        return hit
    }

    private static func open(_ type: Int32) -> Int32 {
        let fd = socket(AF_INET, type, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        precondition(bound == 0 && (type != SOCK_STREAM || listen(fd, 16) == 0))
        _ = fcntl(fd, F_SETFL, O_NONBLOCK)
        return fd
    }

    private static func port(_ fd: Int32) -> UInt16 {
        var address = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &length) }
        }
        return UInt16(bigEndian: address.sin_port)
    }
}

private struct CheckFailure: Error, CustomStringConvertible {
    let message: String
    var description: String { message }
}

@main
@MainActor
private struct Checks {
    private static func fixture(_ kind: String) -> [String: Any] {
        let data: [String: Any]
        let state: [String: Any]
        switch kind {
        case "chart":
            data = [
                "xAxis": "Day", "yAxis": "Distance", "unit": "km",
                "labels": ["Monday", "  =1+1", "Wednesday", "Thursday", "Friday"],
                "series": [
                    ["name": "Planned", "values": [14, 8, 36, 20, 17]],
                    ["name": "@Actual", "values": [18, 14, 42, 12, 23]]
                ]
            ]
            state = ["version": 1, "series": 1, "start": 1, "end": 4, "index": 2]
        case "diagram":
            data = [
                "nodes": [
                    ["id": "a", "label": "Lake", "detail": "The lower trail starts at the lake."],
                    ["id": "b", "label": "Ridge", "detail": "A short climb through the woods."],
                    ["id": "c", "label": "Pass", "detail": "Views over the valley."],
                    ["id": "d", "label": "Camp", "detail": "A quiet clearing by the pines."]
                ],
                "edges": [["from": "a", "to": "b"], ["from": "b", "to": "c"], ["from": "c", "to": "d"]]
            ]
            state = ["version": 1, "node": 1]
        case "simulation":
            data = [
                "parameter": "Growth", "unit": "%", "min": 0, "max": 10, "step": 0.5,
                "initial": 4, "formula": "compound", "base": 100, "steps": 20, "xAxis": "Year",
                "yAxis": "Index", "outputUnit": "points"
            ]
            state = ["version": 1, "tick": 10, "index": 7]
        default:
            data = [
                "fields": [["label": "Sample field", "value": "Sample"]],
                "actions": [["label": "Save", "result": "Saved locally"], ["label": "Preview", "result": "Previewed"]]
            ]
            state = ["version": 1, "action": 1, "fields": ["PRIVATE_EDIT"]]
        }
        var exports = ["html", "png"]
        if kind != "mockup" { exports.append("svg") }
        if kind == "chart" || kind == "simulation" { exports.append("csv") }
        let manifest: [String: Any] = [
            "type": kind, "title": kind + " <img alt=\"literal\">",
            "description": "A synthetic example · Данные <button> & labels", "data": data,
            "entrypoint": "native." + kind, "resources": [], "state_version": 1, "exports": exports
        ]
        return ["artifact_id": kind, "revision": 1, "manifest": manifest, "state": state]
    }

    private static func checkOutput(_ bytes: Data, format: ArtifactFormat, kind: String) async throws {
        switch format {
        case .html: try await OfflineCheck().verify(bytes)
        case .csv:
            let text = String(decoding: bytes, as: UTF8.self)
            if kind == "chart" {
                guard text.contains("\"'  =1+1\",14"), text.contains("\"'@Actual (km)\""),
                      !text.contains("Monday"), text.contains("\"Wednesday\",42") else {
                    throw CheckFailure(message: "Unsafe or incorrect selected CSV")
                }
            }
        case .svg:
            let source = String(decoding: bytes, as: UTF8.self)
            guard !source.contains("<img"), source.contains("&lt;img"), !source.contains("href="),
                  !source.contains("\"nan") else { throw CheckFailure(message: "Unsafe SVG export") }
        case .png:
            guard let image = NSBitmapImageRep(data: bytes), image.pixelsWide == 1800 else {
                throw CheckFailure(message: "Invalid PNG export")
            }
        }
    }

    static func main() async {
        do { try await run() } catch { print("Fixture failed \(error)"); exit(1) }
    }

    static func run() async throws {
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.prohibited)
        try checkAxisPrecision()
        var altered = fixture("mockup")
        var manifest = altered["manifest"] as! [String: Any]
        manifest["resources"] = ["helix-fixture://example/private"]
        altered["manifest"] = manifest
        guard (try? Artifact(altered)) == nil else { throw CheckFailure(message: "Unexpected resource accepted") }
        let args = CommandLine.arguments.dropFirst()
        let headless = args.first == "--headless"
        let destination = args.dropFirst(headless ? 1 : 0).first.map { URL(filePath: $0) }
        try await checkCustomPage(destination)
        try await checkNetwork(headless: headless)
        for kind in ["chart", "diagram", "simulation", "mockup"] {
            let encoded = try JSONSerialization.data(withJSONObject: fixture(kind))
            let envelope = try JSONSerialization.jsonObject(with: encoded) as! [String: Any]
            let doc = try Artifact(envelope)
            let current = try doc.restore(envelope["state"] as! [String: Any])
            let restored = try Artifact(envelope).restore(doc.dictionary(current))
            guard current == restored, (try? doc.restore(["version": 2])) == nil else {
                throw CheckFailure(message: "Incompatible state was restored")
            }
            for format in doc.formats {
                let bytes = try await doc.exported(format, current)
                if let destination { try bytes.write(to: destination.appending(path: kind + "." + format.rawValue)) }
                try await checkOutput(bytes, format: format, kind: kind)
            }
            print("Verified \(kind) · \(doc.formats.map(\.rawValue).joined(separator: ", "))")
        }
    }

    static func checkCustomPage(_ destination: URL?) async throws {
        let source = [
            "html": "<main id='custom'><svg width='20' height='20'><circle cx='10' cy='10' r='8'/></svg> <button>Count</button> <output></output></main>",
            "css": "main{height:120px}main.tall{height:184px}circle{fill:#558ae1}",
            "js": """
            let count = helixArtifact.state.count ?? 0;
            const output = document.querySelector('output'), button = document.querySelector('button');
            output.textContent = count;
            button.onclick = () => {
              if (window.webkit?.messageHandlers?.preview) throw Error('Native handler exposed');
              output.textContent = ++count;
              document.querySelector('main').classList.add('tall');
              helixArtifact.save({count}, count + ' clicks');
            };
            addEventListener('message', e => { if (e.source === parent && e.data === 'test') button.click() });
            """
        ]
        let manifest: [String: Any] = [
            "type": "html", "title": "Counter", "description": "Count local clicks.", "data": source,
            "entrypoint": "webkit.html", "resources": [], "state_version": 1, "exports": ["html", "png"]
        ]
        let doc = try Artifact(["artifact_id": "web", "revision": 1, "manifest": manifest])
        let state = try doc.restore(["version": 1, "value": ["count": 40]])
        guard let browser = ArtifactBrowser(document: doc, state: state) else {
            throw CheckFailure(message: "Missing custom page")
        }
        var update: Artifact.State?
        browser.onState = { update = $0 }
        let deadline = ContinuousClock.now + .seconds(8)
        while browser.loading, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        guard browser.height == 120 else { throw CheckFailure(message: "Custom page did not load") }
        _ = try await browser.web.evaluateJavaScript("document.querySelector('iframe').contentWindow.postMessage('test','*')")
        while (update == nil || browser.height != 184), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        guard browser.issue == nil, browser.height == 184, let update,
              update == (try doc.restore(["version": 1, "value": ["count": 41], "selection": "41 clicks"])),
              try doc.restore(doc.dictionary(update)) == update else {
            throw CheckFailure(message: "The isolated page could not restore or save its own state")
        }
        for format in doc.formats {
            let data = try await doc.exported(format, update, web: browser.web)
            if let destination { try data.write(to: destination.appending(path: "custom." + format.rawValue)) }
            if format == .html { try await OfflineCheck().verify(data) }
            else if NSBitmapImageRep(data: data) == nil { throw CheckFailure(message: "No WebKit snapshot") }
        }
        print("Verified custom HTML · WebKit isolation, saved state, live resizing, private export and PNG")
    }

    /// An artifact opens without a click, so a page that can send anything
    /// could leak the project. A plain web view must be able to create a
    /// peer and connect over TCP. Some headless hosts never emit a UDP packet.
    static func checkNetwork(headless: Bool) async throws {
        // WebKit can retry a control connection after stopLoading. Keep its
        // ports distinct from the preview for the entire observation window.
        let positive = NetworkTrap(), trap = NetworkTrap()
        // One name per page, because the system repeats and caches lookups.
        let control = LookupTrap(), lookups = LookupTrap()
        func hostile(_ host: String, _ trap: NetworkTrap) -> [String: String] { [
            "html": """
            <link rel="preconnect" href="http://127.0.0.1:\(trap.tcpPort)/">
            <link rel="dns-prefetch" href="http://\(host).local/">
            <img src="http://127.0.0.1:\(trap.tcpPort)/image"><main>Offline</main>
            """,
            "js": """
            const port = \(trap.tcpPort), udp = \(trap.udpPort);
            const attempt = f => { try { Promise.resolve(f()).catch(() => {}) } catch {} };
            let openedPeer = false;
            const rtc = scope => attempt(() => {
              const peer = new scope.RTCPeerConnection({iceServers: [{urls: `stun:127.0.0.1:${udp}`}]});
              openedPeer = true;
              peer.createDataChannel('x');
              return peer.createOffer().then(offer => peer.setLocalDescription(offer));
            });
            rtc(window);
            const frame = document.body.appendChild(document.createElement('iframe'));
            rtc(frame.contentWindow);
            attempt(() => fetch(`http://127.0.0.1:${port}/fetch`, {mode: 'no-cors'}));
            attempt(() => new WebSocket(`ws://127.0.0.1:${port}/`));
            attempt(() => navigator.sendBeacon(`http://127.0.0.1:${port}/beacon`, 'x'));
            attempt(() => { location.href = `http://127.0.0.1:${port}/navigate` });
            attempt(() => window.open(`http://127.0.0.1:${port}/open`));
            window.helixArtifact?.save({openedPeer}, 'done');
            """
        ] }
        let plain = hostile(control.name, positive), html = plain["html"]!, js = plain["js"]!
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.preferences.inactiveSchedulingPolicy = .none
        let open = WKWebView(frame: CGRect(x: 0, y: 0, width: 300, height: 200), configuration: configuration)
        open.loadHTMLString("<body>\(html)<script>\(js)</script>", baseURL: nil)
        let deadline = ContinuousClock.now + .seconds(10)
        while !positive.bothReady(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        let canOpenPeer = try await open.evaluateJavaScript("openedPeer") as? Bool
        let result = positive.sprung()
        guard canOpenPeer == true, result.tcp, result.udp || headless else {
            throw CheckFailure(message: "WebKit control failed, peer \(canOpenPeer == true), UDP \(result.udp), TCP \(result.tcp)")
        }
        if !result.udp {
            print("Headless WebKit sent no control datagram. UDP isolation is unverified.")
        }
        // Without a network interface there is no multicast to observe.
        let observed = control.sprung()
        open.stopLoading()
        open.loadHTMLString("", baseURL: nil)

        let manifest: [String: Any] = [
            "type": "html", "title": "Network", "description": "Tries to reach the network.", "data": hostile(lookups.name, trap),
            "entrypoint": "webkit.html", "resources": [], "state_version": 1, "exports": ["html", "png"]
        ]
        let doc = try Artifact(["artifact_id": "net", "revision": 1, "manifest": manifest])
        guard let browser = ArtifactBrowser(document: doc, state: try doc.restore([:])) else {
            throw CheckFailure(message: "Missing network page")
        }
        var openedPeer: Bool?
        browser.onState = { state in
            let value = doc.dictionary(state)["value"] as? [String: Any]
            openedPeer = value?["openedPeer"] as? Bool
        }
        try await Task.sleep(for: .seconds(4))
        let hit = trap.sprung(), lookup = lookups.sprung()
        guard hit == (false, false), !lookup else {
            throw CheckFailure(message: "An artifact reached the network, UDP \(hit.udp), TCP \(hit.tcp), DNS \(lookup)")
        }
        // Silence proves nothing unless the script reached its last line.
        guard let openedPeer, browser.issue == nil else {
            throw CheckFailure(message: "The network page did not run: \(browser.issue ?? "no result")")
        }
        guard !openedPeer else { throw CheckFailure(message: "An artifact opened a WebRTC peer") }
        print("Verified custom HTML · no WebRTC peer or outgoing requests observed"
              + (observed ? "" : " (name lookups could not be observed here)"))
    }

    // A small change on top of a large value used to round every tick to 105.
    static func checkAxisPrecision() throws {
        let chart = Artifact.Chart(labels: ["Mon","Tue","Wed","Thu"], series: [
            .init(name: "Height", values: [105.000001, 105.000002, 105.000003, 105.000004])
        ], unit: "m", xAxis: "Day", yAxis: "Elevation")
        let plot = ArtifactPlot(chart: chart, state: .init(end: 3))
        var drawing = ArtifactDrawing(size: .init(width: 345, height: 222))
        drawing.plot(plot, in: CGRect(origin: .zero, size: drawing.size))
        var ticks = Set<String>()
        for case let .label(point, label, size, _, _, _) in drawing.shapes {
            if size == 10 { ticks.insert(label) }
            if let i = chart.labels.firstIndex(of: label), point.x != drawing.points[i].x {
                throw CheckFailure(message: "Misaligned date tick")
            }
        }
        guard ticks.count == 5 else { throw CheckFailure(message: "Duplicate vertical scale labels") }
    }
}
