import AppKit
import WebKit

@main @MainActor
struct UsageTests {
    enum Failure: Error { case hidden, values, conflicting }

    static func main() {
        checkAccess()
        checkRefresh()
        _ = NSApplication.shared.setActivationPolicy(.accessory)
        Task {
            do {
                try await visiblePage()
                print("Usage isolation, backoff and visible WebKit labels passed.")
            } catch {
                fputs("Usage fixture failed. No page contents were logged.\n", stderr)
                exit(1)
            }
            NSApp.stop(nil)
            NSApp.postEvent(NSEvent.otherEvent(with: .applicationDefined, location: .zero, modifierFlags: [],
                timestamp: 0, windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0)!, atStart: true)
        }
        NSApp.run()
    }

    static func checkAccess() {
        precondition(UsageSource.route(UsageSource.page) == .usage)
        precondition(UsageSource.route(URL(string: "https://chatgpt.com/#settings/Usage")) == .usage)
        for path in ["https://chatgpt.com/c/123", "https://chatgpt.com.example.org/settings/usage",
                     "http://chatgpt.com/settings/usage", "https://auth.openai.com/login"] {
            precondition(UsageSource.route(URL(string: path)) != .usage)
        }
        precondition(UsageSource.storeID(for: "A") != UsageSource.storeID(for: "B"))
        let now = Date()
        let observed = WebAllowance(account: "A", limits: [], observed: now)
        precondition(observed.current(for: "A", now: now))
        precondition(!observed.current(for: "B", now: now))
        precondition(!observed.current(for: "A", now: now.addingTimeInterval(300)))
        let imminent = UsageLimit(period: .weekly, remaining: 2, reset: "in 30 seconds")
        precondition(!WebAllowance(account: "A", limits: [imminent], observed: now)
            .current(for: "A", now: now.addingTimeInterval(30)))
    }

    static func checkRefresh() {
        let now = Date(timeIntervalSince1970: 0)
        var gate = UsageRefreshGate()
        precondition(gate.begin(now: now))
        precondition(!gate.begin(now: now))
        gate.failed(now: now, retryAfter: "75")
        precondition(!gate.begin(now: now.addingTimeInterval(74)))
        precondition(gate.begin(now: now.addingTimeInterval(75)))
        gate.failed(now: now.addingTimeInterval(75), retryAfter: "Thu, 01 Jan 1970 00:05:00 GMT")
        precondition(!gate.begin(now: now.addingTimeInterval(299)))
        precondition(gate.begin(now: now.addingTimeInterval(300)))
    }

    static func visiblePage() async throws {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let web = WKWebView(frame: .zero, configuration: configuration)
        let frame = NSRect(x: 35, y: 35, width: 520, height: 450)
        let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        window.alphaValue = 0.02
        window.contentView = web
        defer { window.close() }

        // Local HTML only. Never visit a provider or use a signed-in website store.
        let html = """
        <!DOCTYPE html><meta http-equiv="Content-Security-Policy" content="default-src 'none'">
        <aside>Weekly limit 4% remaining</aside>
        <main><h2>Usage</h2>
        <section><div>5-hour limit</div><span>88% remaining</span><p>Resets at 3:45 PM</p></section>
        <section><div>Недельный лимит</div><span>Использовано 10%</span><p>Сброс через 2 ч</p></section>
        <section hidden>Weekly limit 25% remaining</section>
        <section><div>Monthly limit</div><span>32%</span></section>
        </main>
        """
        web.loadHTMLString(html, baseURL: URL(string: "https://usage.invalid/settings/usage")!)
        let world = WKContentWorld.world(name: "org.helix.desktop.usage")
        let query = UsageSource.visibleLimits.replacingOccurrences(of: "https://chatgpt.com", with: "https://usage.invalid")
        func read() async throws -> [UsageLimit] {
            let raw = try await web.callAsyncJavaScript(query, arguments: [:], in: nil, contentWorld: world)
            return try UsageSource.decode(raw)
        }
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while web.isLoading {
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            try await Task.sleep(for: .milliseconds(25))
        }
        let hidden = try await read()
        guard hidden.isEmpty else { throw Failure.hidden }
        window.orderFrontRegardless()
        var rows: [UsageLimit] = []
        while rows.isEmpty && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(25))
            rows = try await read()
        }
        guard rows == [
            UsageLimit(period: .fiveHours, remaining: 88, reset: "at 3:45 PM"),
            UsageLimit(period: .weekly, remaining: 90, reset: "через 2 ч")
        ] else { throw Failure.values }
        _ = try await web.callAsyncJavaScript("""
            document.querySelector('main').innerHTML = '<h2>Usage</h2>' +
                '<section>Weekly limit 17% left</section>' +
                '<section>Weekly limit 34% left</section>' +
                '<section>5-hour limit remaining 33% used</section>' +
                '<section>Monthly credits 80% remaining</section>';
            """, arguments: [:], in: nil, contentWorld: world)
        guard try await read().isEmpty else { throw Failure.conflicting }
    }
}
