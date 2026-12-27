import Foundation

/// Public announcements never supply personal balances or resume requests.
struct ResetStatus: Decodable {
    struct Announcement: Decodable {
        enum Kind: String, Decodable { case regular, banked }
        struct Source: Decodable { let url: String? }

        let id: String
        let resetType: Kind
        let announcedAt: Date
        let source: Source?
        let status: String?
        let scheduledFor: Date?

        var link: URL? { source?.url.flatMap(HelixFormat.webURL) }
        var expiresAt: Date { announcedAt + 24 * 60 * 60 }
    }

    struct Watch: Decodable {
        let observedAt, expiresAt: Date
    }

    private let latestReset, scheduledReset: Announcement?
    private let activeWatch: Watch?

    private enum CodingKeys: CodingKey { case latestReset, scheduledReset, activeWatch }

    init(from decoder: Decoder) throws {
        // An explicit null means idle. A missing field must not seed the baseline.
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        latestReset = try fields.decode(Announcement?.self, forKey: .latestReset)
        scheduledReset = try fields.decode(Announcement?.self, forKey: .scheduledReset)
        activeWatch = try fields.decode(Watch?.self, forKey: .activeWatch)
        for reset in [latestReset, scheduledReset].compactMap({ $0 }) {
            guard !reset.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw CocoaError(.fileReadCorruptFile)
            }
        }
    }

    static func decode(_ data: Data) throws -> Self {
        struct Response: Decodable { let data: ResetStatus }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .custom { decoder in
            let value = try decoder.singleValueContainer().decode(String.self)
            if let date = try? Date(value, strategy: .iso8601) { return date }
            return try Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true))
        }
        return try decoder.decode(Response.self, from: data).data
    }

    func latest(at now: Date) -> Announcement? {
        guard let latestReset, latestReset.announcedAt <= now else { return nil }
        return latestReset
    }

    /// A past scheduled time alone is never evidence that a reset happened.
    func scheduled(at now: Date) -> Announcement? {
        guard let scheduledReset, scheduledReset.status == "scheduled",
              scheduledReset.announcedAt <= now, let date = scheduledReset.scheduledFor, date > now else { return nil }
        return scheduledReset
    }

    func presentation(at now: Date, dismissed: Set<String>) -> ResetNotice? {
        let recent = latest(at: now).flatMap { now < $0.expiresAt && !dismissed.contains($0.id) ? $0 : nil }
        // A credit can be used right now. Dismissing it reveals the next announcement.
        if let recent, recent.resetType == .banked {
            return ResetNotice(id: recent.id, kind: .banked, text: "Banked reset available · Redeem in Usage",
                               link: HelixFormat.usageURL, expiresAt: recent.expiresAt)
        }
        if let upcoming = scheduled(at: now), let date = upcoming.scheduledFor {
            return ResetNotice(id: upcoming.id, kind: .scheduled,
                               text: "Reset scheduled · " + Self.schedule(date, from: now),
                               link: upcoming.link, expiresAt: date)
        }
        if let watch = activeWatch, watch.observedAt <= now, now < watch.expiresAt {
            return ResetNotice(id: "watch", kind: .watch, text: "Unscheduled reset expected soon",
                               link: nil, expiresAt: watch.expiresAt)
        }
        if let recent {
            let minutes = Int(now.timeIntervalSince(recent.announcedAt) / 60)
            let ago = switch minutes {
            case 0: "just now"
            case 1..<60: "\(minutes)m ago"
            default: "\(minutes / 60)h ago"
            }
            return ResetNotice(id: recent.id, kind: .regular, text: "Limits reset · " + ago,
                               link: nil, expiresAt: recent.expiresAt)
        }
        return nil
    }

    private static func schedule(_ date: Date, from now: Date) -> String {
        let calendar = Calendar.autoupdatingCurrent
        let time = date.formatted(date: .omitted, time: .shortened)
        if calendar.isDate(date, inSameDayAs: now) {
            let minutes = Int(date.timeIntervalSince(now) / 60)
            let countdown = switch minutes {
            case 0: "<1m"
            case 1..<60: "\(minutes)m"
            case _ where minutes.isMultiple(of: 60): "\(minutes / 60)h"
            default: String(format: "%dh %02dm", minutes / 60, minutes % 60)
            }
            return "\(time) (in \(countdown))"
        }
        if let tomorrow = calendar.date(byAdding: .day, value: 1, to: now),
           calendar.isDate(date, inSameDayAs: tomorrow) { return "Tomorrow, \(time)" }
        return date.formatted(.dateTime.month(.abbreviated).day().hour().minute())
    }
}

struct ResetNotice {
    enum Kind { case regular, banked, scheduled, watch }
    let id: String
    let kind: Kind
    let text: String
    let link: URL?
    let expiresAt: Date
    var dismissible: Bool { kind == .banked || kind == .regular }
}
