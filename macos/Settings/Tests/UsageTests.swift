import Foundation

@main
struct UsageTests {
    typealias Object = [String: Any]
    static let observed = 1_800_000_000
    static let start = Date(timeIntervalSince1970: Double(observed))

    static func main() {
        // An unpriced follow-up still counts toward the weighted cache hit rate.
        let first: Object = ["usage": ["input": 100, "cached": 80, "output": 5,
                                       "cache_reported": true, "estimated_cost_usd": 0.01] as Object]
        let next: Object = ["usage": ["input": 300, "cached": 0, "output": 10, "cache_reported": true] as Object]
        precondition(ChatUsage([first, ["usage": ["input": 0]]])?.estimate == 0.01)
        let total = ChatUsage([first, next])!
        precondition(total.cached == 80 && total.share == 0.2 && total.output == 15 && total.estimate == nil)
        let missing = ChatUsage([first, ["usage": ["missing": 1]]])!
        precondition(missing.partial && missing.estimate == nil && missing.share == nil)

        let recent: Object = ["period": "fiveHours", "used": 32, "remaining": 68, "resets_at": observed + 95]
        let weekly: Object = ["period": "weekly", "used": 15.5, "remaining": 84.5,
                              "resets_at": observed + 190_800, "observed_at": observed - 30]
        let provider: Object = [
            "connected": true, "account": "A", "plan_enabled": true,
            "limits": ["account": "A", "observed_at": observed, "windows": [recent, weekly]] as Object
        ]
        let report = UsageSource.report(for: provider)!
        // A separate Usage sign-in can fill a gap, never replace a current
        // service reading or cross an account change.
        let page = UsageSource(account: "A", observedAt: start + 60,
                               windows: [.init(period: .weekly, used: 87, remaining: 13,
                                               resetsAt: start + 1000, observedAt: start + 60, windowMinutes: 10080)])
        let readings = UsageReadings(provider: provider, website: page)
        precondition(readings.current(at: start + 60).map(\.remaining) == [68, 84.5])
        precondition(readings.current(at: start + 900).map(\.remaining) == [13])
        precondition(readings.current(at: start + 960).isEmpty)
        // A schedule that runs out makes SwiftUI redraw every frame.
        precondition(readings.ticks.last == .distantFuture)
        precondition(UsageReadings(provider: [:], website: nil).ticks.last == .distantFuture)
        for change: Object in [["account": "B"], ["pending_removal": true], ["connected": false]] {
            let other = UsageReadings(provider: provider.merging(change) { _, new in new }, website: page)
            precondition(other.current(at: start + 60).isEmpty)
        }
        let windows = report.current(at: start)
        precondition(windows.map(\.remaining) == [68, 84.5])
        precondition(report.ticks.contains(start + 95))
        precondition(report.current(at: start + 95).map(\.period) == [.weekly])
        precondition(report.current(at: start + 869).count == 1)
        precondition(report.current(at: start + 870).isEmpty)
        precondition(report.ticks.contains(start + 870))
        precondition(report.current(at: start - 1).count == 2)
        precondition(report.current(at: start - 5).count == 2)
        precondition(report.current(at: start - 6).isEmpty)
        var older = provider
        let archived = weekly.merging(["observed_at": observed - 1_000]) { _, new in new }
        older["limits"] = ["account": "A", "observed_at": observed, "windows": [recent, archived]] as Object
        let saved = UsageSource.report(for: older)!
        precondition(saved.current(at: start - 5).map(\.period) == [.fiveHours])
        precondition(saved.current(at: start - 6).isEmpty)

        // A cached provider payload from the previous selection cannot supply
        // a reading after switching, signing out or disconnecting an account.
        for change: Object in [["account": "B"], ["pending_removal": true], ["connected": false]] {
            precondition(UsageSource.report(for: provider.merging(change) { _, new in new }) == nil)
        }
        // A provider can return periods other than the three familiar
        // durations, or omit the duration while supplying a balance.
        var varied = provider
        varied["limits"] = ["account": "A", "observed_at": observed, "windows": [
            ["period": "primary", "window_minutes": 60, "used": 82, "remaining": 18],
            ["period": "secondary", "used": 16, "remaining": 84]
        ]] as Object
        guard let variedReport = UsageSource.report(for: varied) else {
            print("Rejected valid 60-minute and unspecified periods")
            exit(1)
        }
        precondition(variedReport.current(at: start).map(\.label) == ["1-hour limit", "Secondary limit"])
        precondition(variedReport.current(at: start + 900).isEmpty)

        var unknown = provider
        unknown["limits"] = nil
        unknown["usage"] = ["input_tokens": 1_250_000]
        unknown["fixture_usage"] = [recent]
        precondition(UsageSource.report(for: unknown) == nil)
        for trial in [[recent, recent], [recent.merging(["remaining": 101]) { _, new in new }]] {
            var rejected = provider
            rejected["limits"] = ["account": "A", "observed_at": observed, "windows": trial] as Object
            precondition(UsageSource.report(for: rejected) == nil)
        }
        precondition(LegacyUsageStore.identifier(for: "A") != LegacyUsageStore.identifier(for: "B"))

        let window = windows[1]
        let reset = window.resetsAt!
        for (seconds, expected) in [(190800, "2d 5h"), (86399, "23h 59m"), (11340, "3h 09m"),
                                    (3599, "59m"), (60, "1m"), (59, "<1m")] {
            precondition(window.countdown(at: reset - Double(seconds)) == expected)
        }
        precondition(window.countdown(at: reset) == nil)
        print("Native usage, profile isolation, independent resets, expiry and countdowns passed.")
    }
}
