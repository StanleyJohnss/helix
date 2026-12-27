import Foundation
import UserNotifications

@main @MainActor
struct ResetTests {
    static func response(_ latest: String = "null", scheduled: String = "null", watch: String = "null") -> Data {
        Data("""
        {"data":{"latest_reset":\(latest),"scheduled_reset":\(scheduled),"active_watch":\(watch),
                 "stats":{"total":42}},"meta":{"api_version":"v1"}}
        """.utf8)
    }

    static func reset(_ id: String, type: String = "regular", at: String = "2026-12-27T09:00:00.000Z") -> String {
        """
        {"id":"\(id)","reset_type":"\(type)","announced_at":"\(at)","text":"Fixture","source":{"type":"observed"}}
        """
    }

    static func schedule(_ id: String, announced: String = "2026-12-27T11:57:00Z",
                         date: String = #""2026-12-28T00:00:00.000Z""#,
                         url: String = "https://example.org/news") -> String {
        """
        {"id":"\(id)","status":"scheduled","reset_type":"regular","announced_at":"\(announced)",
         "scheduled_for":\(date),"source":{"type":"x_post","url":"\(url)"}}
        """
    }

    static func main() throws {
        let now = try Date("2026-12-27T12:00:00Z", strategy: .iso8601)
        let suite = "helix-reset-tests-\(UUID())"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        var sent: [UNNotificationRequest] = []
        let notices = HelixNotices(defaults: defaults) { sent.append($0) }
        notices.mode = .off // Chat preferences are independent.
        var monitor = ResetMonitor(defaults: defaults, notices: notices)
        func row(_ seconds: TimeInterval = 0) -> ResetNotice? { monitor.presentation(at: now + seconds) }
        func read(_ data: Data) throws { try monitor.receive(data, at: now) }

        let old = reset("old")
        let upcoming = schedule("planned", announced: "2026-12-27T11:10:00Z")
        let scheduled = response(old, scheduled: upcoming)
        try read(scheduled)
        precondition(!monitor.enabled && row() == nil && sent.isEmpty)
        monitor.setEnabled(true)
        // Invalid responses cannot consume the first successful check.
        for invalid in ["{", "{}", #"{"data":{}}"#, #"{"data":{"latest_reset":false}}"#] {
            precondition((try? read(Data(invalid.utf8))) == nil)
        }
        precondition((try? read(response(reset("")))) == nil)
        try monitor.receive(scheduled, at: now - 1800)
        precondition(row()?.kind == .scheduled && row()?.link?.absoluteString == "https://example.org/news")
        let time = (now + 12 * 3600).formatted(date: .omitted, time: .shortened)
        let today = Calendar.current.isDate(now, inSameDayAs: now + 12 * 3600)
        precondition(row()?.text == "Reset scheduled · " + (today ? "\(time) (in 12h)" : "Tomorrow, \(time)"))
        precondition(row()?.dismissible == false && row(12 * 3600)?.kind == .regular)
        try read(scheduled)
        precondition(sent.isEmpty)
        try read(response(old))
        precondition(row()?.text == "Limits reset · 3h ago" && row()?.dismissible == true)
        precondition(row(21 * 3600) == nil)
        monitor.dismiss("old")
        precondition(row() == nil)

        let watch = """
        {"level":"strong","reset_chance_percent":85,"forecast_window":"soon",
         "observed_at":"2026-12-27T11:59:00Z","expires_at":"2026-12-27T12:30:00Z"}
        """
        try read(response(watch: watch))
        precondition(row()?.text == "Unscheduled reset expected soon" && row()?.dismissible == false)
        precondition(row(-61) == nil && row(1800) == nil && sent.isEmpty)
        try read(response())
        precondition(row() == nil)

        // A delayed snapshot can introduce a different ID that predates opt-in.
        try read(response(reset("earlier", at: "2026-12-27T08:40:00Z")))
        precondition(row()?.id == "earlier" && sent.isEmpty)

        // Neither a missing time nor a past schedule announces a completed reset.
        for date in ["null", #""2026-12-27T12:00:00Z""#, #""2026-12-25T20:00:00Z""#] {
            try read(response(scheduled: schedule("inactive", date: date)))
            precondition(row() == nil && sent.isEmpty)
        }
        try read(response(reset("stale", at: "2026-12-26T12:00:00Z")))
        precondition(row() == nil && sent.isEmpty)

        let banked = reset("credit", type: "banked", at: "2026-12-27T11:50:00Z")
        try read(response(banked, scheduled: upcoming))
        precondition(row()?.kind == .banked && row()?.link == HelixFormat.usageURL && row()?.dismissible == true)
        precondition(row(24 * 3600) == nil)
        precondition(sent.count == 1 && sent[0].content.title == "Banked reset available")
        precondition(sent[0].content.body == "Open ChatGPT Usage to redeem your reset credit.")
        monitor.dismiss("credit")
        precondition(row()?.kind == .scheduled)

        // Relaunch with a mix of old, repeated and new IDs, including a schedule
        // that later becomes the executed reset with the same announcement ID.
        monitor = ResetMonitor(defaults: defaults, notices: notices)
        precondition(monitor.enabled)
        try read(response(banked))
        precondition(row() == nil && sent.count == 1)
        try read(response(old))
        precondition(row() == nil && sent.count == 1)
        let fresh = reset("fresh", at: "2026-12-27T11:58:00+00:00")
        let both = response(fresh, scheduled: schedule("later"))
        try read(both)
        try read(both)
        precondition(sent.map(\.content.title) == ["Banked reset available", "Usage limits reset", "Usage reset scheduled"])
        precondition(sent.map(\.identifier) == ["reset.credit", "reset.fresh", "reset.later"])
        let local = (now + 12 * 3600).formatted(.dateTime.month(.abbreviated).day().hour().minute())
        precondition(sent[2].content.body == "Scheduled for \(local).")
        precondition(sent[2].content.userInfo["announcement"] as? String == "https://example.org/news")
        precondition((try? read(response(reset("bad", at: "not a date")))) == nil && row()?.id == "later")
        try read(response(reset("later", at: "2026-12-27T11:59:00Z")))
        precondition(row()?.kind == .regular && sent.count == 3)
        try read(response(scheduled: schedule("later", url: "file:///tmp/fixture")))
        precondition(row()?.kind == .scheduled && row()?.link == nil)
        precondition(notices.recorded.compactMap { $0["reset"] } == ["credit", "fresh", "later"])

        monitor.setEnabled(false)
        let duringPause = response(reset("paused"))
        try read(duringPause)
        precondition(row() == nil && sent.count == 3)
        monitor.setEnabled(true)
        try read(duringPause)
        try read(response(fresh))
        precondition(row()?.id == "fresh" && sent.count == 3)
        print("Reset status, expiry, first opt-in, notifications, dismissal and relaunch passed.")
    }
}
