import CryptoKit
import Foundation

/// Sum the session’s merged runs only when the popover is open. A snapshot
/// delta can omit unchanged runs or replace a run after a late title request.
struct ChatUsage {
    let input, cached, output: Int64?
    let partial: Bool
    let share, estimate: Double?

    init?(_ runs: [[String: Any]]) {
        var total: Int64 = 0, hits: Int64 = 0, generated: Int64 = 0
        var cost: Double? = 0
        var incomplete = false, hasCache = false
        for run in runs {
            guard let usage = run["usage"] as? [String: Any] else { continue }
            let read = (usage["input"] as? NSNumber)?.int64Value ?? 0
            let written = (usage["output"] as? NSNumber)?.int64Value ?? 0
            let known = usage["cache_reported"] as? Bool == true
            if (usage["missing"] as? NSNumber)?.intValue ?? 0 > 0 { incomplete = true }
            guard known || read > 0 || written > 0 else { continue }
            total += read
            generated += written
            if known {
                hasCache = true
                hits += (usage["cached"] as? NSNumber)?.int64Value ?? 0
            } else { incomplete = true }
            if let usd = usage["estimated_cost_usd"] as? NSNumber {
                cost = cost.map { $0 + usd.doubleValue }
            } else { cost = nil }
        }
        guard hasCache || incomplete else { return nil }
        partial = incomplete || hits > total
        input = partial && total == 0 ? nil : total
        cached = hasCache ? hits : nil
        output = partial && generated == 0 ? nil : generated
        share = partial || total == 0 ? nil : Double(hits) / Double(total)
        estimate = partial ? nil : cost
    }
}

/// A single dated reading. Service metadata and the optional Usage page
/// share the same expiry and percentage formatting rules.
struct UsageSource: Decodable {
    enum Period: String, Decodable, CaseIterable {
        case fiveHours, weekly, monthly, primary, secondary
        var label: String {
            switch self {
            case .fiveHours: "5-hour limit"
            case .weekly: "Weekly limit"
            case .monthly: "Monthly limit"
            case .primary: "Primary limit"
            case .secondary: "Secondary limit"
            }
        }
    }

    struct Window: Decodable, Identifiable {
        let period: Period
        let used, remaining: Double
        let resetsAt, observedAt: Date?
        let windowMinutes: Int?

        var label: String {
            guard period == .primary || period == .secondary, let minutes = windowMinutes else {
                return period.label
            }
            if minutes.isMultiple(of: 1440) { return "\(minutes / 1440)-day limit" }
            if minutes.isMultiple(of: 60) { return "\(minutes / 60)-hour limit" }
            return "\(minutes)-minute limit"
        }

        var id: Period { period }
        var percent: String {
            let style = FloatingPointFormatStyle<Double>.Percent.percent.precision(.fractionLength(0...2))
            if remaining > 0 && remaining < 0.01 { return "<" + 0.0001.formatted(style) }
            if remaining < 100 && remaining > 99.99 { return ">" + 0.9999.formatted(style) }
            return (remaining / 100).formatted(style)
        }

        func countdown(at now: Date) -> String? {
            guard let resetsAt, resetsAt > now else { return nil }
            let seconds = Int(resetsAt.timeIntervalSince(now))
            if seconds >= 86400 { return "\(seconds / 86400)d \((seconds / 3600) % 24)h" }
            if seconds >= 3600 { return String(format: "%dh %02dm", seconds / 3600, (seconds / 60) % 60) }
            return seconds < 60 ? "<1m" : "\(seconds / 60)m"
        }
    }

    let account: String
    let observedAt: Date
    let windows: [Window]
    private static let maxMinutes = 15
    // A small backwards clock correction should not hide an accepted
    // provider report. Expiry and reset still use their exact timestamps.
    private static let clockTolerance: TimeInterval = 5

    private func expiry(of window: Window) -> Date {
        let deadline = (window.observedAt ?? observedAt) + Double(Self.maxMinutes * 60)
        return min(deadline, window.resetsAt ?? .distantFuture)
    }

    /// The transport has already decoded the JSON. Reject booleans even
    /// though Foundation also bridges them to NSNumber.
    private static func number(_ value: Any?) -> Double? {
        guard let value = value as? NSNumber, CFGetTypeID(value) != CFBooleanGetTypeID(),
              value.doubleValue.isFinite else { return nil }
        return value.doubleValue
    }

    static func report(for provider: [String: Any]) -> Self? {
        guard provider["connected"] as? Bool == true, provider["pending_removal"] as? Bool != true,
              let account = provider["account"] as? String, !account.isEmpty,
              let limits = provider["limits"] as? [String: Any],
              limits["account"] as? String == account,
              let list = limits["windows"] as? [[String: Any]], (1...Period.allCases.count).contains(list.count),
              let observed = number(limits["observed_at"]) else { return nil }
        var windows: [Window] = []
        for row in list {
            guard let raw = row["period"] as? String, let period = Period(rawValue: raw),
                  let used = number(row["used"]), let remaining = number(row["remaining"]) else { return nil }
            let resets = number(row["resets_at"])
            let read = number(row["observed_at"])
            let minutes = number(row["window_minutes"]).flatMap { Int(exactly: $0) }
            func absent(_ key: String) -> Bool { row[key] == nil || row[key] is NSNull }
            guard resets != nil || absent("resets_at"), read != nil || absent("observed_at"),
                  minutes != nil || absent("window_minutes") else { return nil }
            windows.append(Window(period: period, used: used, remaining: remaining,
                                  resetsAt: resets.map { Date(timeIntervalSince1970: $0) },
                                  observedAt: read.map { Date(timeIntervalSince1970: $0) },
                                  windowMinutes: minutes))
        }
        let report = Self(account: account, observedAt: Date(timeIntervalSince1970: observed), windows: windows)
        guard Set(report.windows.map(\.period)).count == report.windows.count,
              report.windows.allSatisfy({ limit in
                  (0...100).contains(limit.used) && (0...100).contains(limit.remaining)
                      && (1...527040).contains(limit.windowMinutes ?? 1)
                      && abs(limit.remaining + limit.used - 100) <= 0.01
                      && (limit.observedAt ?? report.observedAt) <= report.observedAt
                      && (limit.resetsAt ?? report.observedAt) < .distantFuture
              }) else { return nil }
        return report
    }

    func current(at now: Date) -> [Window] {
        guard now + Self.clockTolerance >= observedAt else { return [] }
        return windows.filter { now < expiry(of: $0) }
    }

    /// Only local redraws. Include exact reset times even when they fall
    /// between minute updates. Other periods remain usable after one expires.
    var ticks: [Date] {
        var dates = Set((0...Self.maxMinutes).map { observedAt + Double($0 * 60) })
        dates.insert(observedAt - Self.clockTolerance)
        for window in windows {
            let end = expiry(of: window)
            if end > observedAt { dates.insert(end) }
            if let reset = window.resetsAt {
                for threshold in [86399.0, 3599.0, 59.0] {
                    let change = reset - threshold
                    if change > observedAt && change < end { dates.insert(change) }
                }
            }
        }
        return dates.sorted()
    }
}

/// Preserve the old, account-specific identifier only for explicit removal.
/// Never open the data store or use its contents to infer account identity.
enum LegacyUsageStore {
    static func identifier(for account: String) -> UUID {
        let digest = SHA256.hash(data: Data(("helix.usage.v1/" + account).utf8))
        var bytes = Array(digest.prefix(16))
        bytes[6] = bytes[6] & 15 | 0x80
        bytes[8] = bytes[8] & 63 | 0x80
        return bytes.withUnsafeBytes { UUID(uuid: $0.loadUnaligned(as: uuid_t.self)) }
    }
}

/// Prefer a current provider reading. A web sign-in is user-confirmed and
/// must never affect request admission, recovery or a different registration.
struct UsageReadings {
    private let plan: UsageSource?
    private let website: UsageSource?

    init(provider: [String: Any], website: UsageSource?) {
        plan = UsageSource.report(for: provider)
        if provider["connected"] as? Bool == true, provider["pending_removal"] as? Bool != true,
           let account = provider["account"] as? String, !account.isEmpty, website?.account == account {
            self.website = website
        } else { self.website = nil }
    }

    func current(at now: Date) -> [UsageSource.Window] {
        let windows = plan?.current(at: now) ?? []
        return windows.isEmpty ? website?.current(at: now) ?? [] : windows
    }

    func fromWebsite(at now: Date) -> Bool {
        plan?.current(at: now).isEmpty != false && website?.current(at: now).isEmpty == false
    }

    /// SwiftUI redraws every frame once an explicit schedule runs out, so the
    /// last date never comes.
    var ticks: [Date] {
        let dates = (plan?.ticks ?? []) + (website?.ticks ?? [])
        return (dates.isEmpty ? [.now] : Set(dates).sorted()) + [.distantFuture]
    }
}
