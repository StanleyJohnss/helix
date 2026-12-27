import AppKit
import WebKit

@main @MainActor
struct UsagePageTests {
    static func main() async throws {
        _ = NSApplication.shared.setActivationPolicy(.accessory)
        let url = URL(string: "https://chatgpt.com/settings/usage")!
        precondition(UsagePage.isUsage(url))
        precondition(UsagePage.isUsage(URL(string: "https://chatgpt.com/#settings/Usage")))
        for address in ["https://chatgpt.com/c/123", "https://chatgpt.com.example.org/settings/usage",
                        "http://chatgpt.com/settings/usage", "https://chatgpt.com:8443/settings/usage"] {
            precondition(!UsagePage.isUsage(URL(string: address)))
        }

        // Load just local HTML, with no network access or signed-in store. The
        // same reader has to work when the sign-in window has been closed.
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 960, height: 700), configuration: configuration)
        let now = ISO8601DateFormatter().date(from: "2026-12-19T15:30:00Z")!
        func read(_ cards: String, hydrate: String? = nil) async throws -> [UsageSource.Window] {
            web.loadHTMLString("""
                <!DOCTYPE html><meta http-equiv="Content-Security-Policy" content="default-src 'none'">
                <aside>Weekly limit 4% remaining</aside>
                <main><h2>Usage</h2>\(cards)</main>
                """, baseURL: url)
            let deadline = Task {
                try await Task.sleep(for: .seconds(10))
                preconditionFailure("Usage page did not report its limits")
            }
            defer { deadline.cancel() }
            let (loaded, signal) = AsyncStream<Void>.makeStream()
            let observer = web.observe(\.isLoading, options: [.initial, .new]) { page, _ in
                if !page.isLoading { signal.finish() }
            }
            var load = loaded.makeAsyncIterator()
            _ = await load.next()
            observer.invalidate()
            let (readings, updates) = AsyncStream<[UsageSource.Window]>.makeStream()
            let page = UsagePage(web, observedAt: now) { updates.yield($0) }
            defer { page.cancel() }
            var iterator = readings.makeAsyncIterator()
            let first = await iterator.next()!
            guard let hydrate else { return first }
            precondition(first.isEmpty)
            _ = try await web.callAsyncJavaScript("document.querySelector('main').innerHTML = cards;",
                                                  arguments: ["cards": hydrate], in: nil, contentWorld: .page)
            return await iterator.next()!
        }
        let hydrated = try await read("<section>Loading…</section>", hydrate: "<section>Weekly limit 45% left</section>")
        precondition(hydrated.map(\.remaining) == [45], "The detached Usage page missed a DOM change")
        let weekly = try await read("""
            <section><div>Weekly limit</div><span><b>13</b>% left</span><p>Resets Dec 22, 8:00 AM UTC+02:00</p></section>
            <section hidden>Weekly limit 25% remaining</section>
            """)
        precondition(weekly.map(\.remaining) == [13], "An offscreen weekly limit should be readable")
        precondition(weekly[0].resetsAt == now + 225000 && weekly[0].observedAt == now)
        let limits = try await read("""
            <section><div>5-hour limit</div><span>88% remaining</span><p>Resets in 2h 10m</p></section>
            <section><div>Недельный лимит</div><span>Использовано 10,5%</span><p>Сброс через 2 дня 5 часов</p></section>
            """)
        precondition(limits.map(\.period) == [.fiveHours, .weekly])
        precondition(limits.map(\.remaining) == [88, 89.5])
        precondition(limits.map(\.resetsAt) == [now + 7800, now + 190800])
        let dialog = try await read("""
            <section>Weekly limit 2% left</section>
            <div role="dialog"><div role="tabpanel"><h2>Использование</h2>
                <section>5‑часовой лимит — Осталось 75%</section>
                <section>Лимит на неделю — 13% осталось · Сброс 22 декабря 2026 г. в 06:00 GMT</section>
            </div></div>
            """)
        precondition(dialog.map(\.remaining) == [75, 13])
        precondition(dialog.last?.resetsAt == now + 225000)
        let conflicting = try await read("""
            <section>Weekly limit 17% left</section>
            <section>Weekly limit 34% left</section>
            <section>5-hour limit remaining 33% used</section>
            <section>Monthly credits 80% remaining</section>
            <section>Monthly limit 32%</section>
            """)
        precondition(conflicting.isEmpty)
        print("Offscreen Usage cards, localized readings, reset dates and ambiguous percentages passed.")
    }
}
