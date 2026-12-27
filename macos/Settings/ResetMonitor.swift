import Combine
import Foundation

/// One opt-in per Mac user. Announcements are public and independent of account switches.
@MainActor
final class ResetMonitor: ObservableObject {
    static let shared = ResetMonitor(defaults: .standard, notices: .shared)

    private enum Key {
        static let enabled = "HelixUnscheduledResets"
        static let baseline = "HelixResetsBaseline"
        static let seen = "HelixResetsSeen"
        static let dismissed = "HelixResetsDismissed"
    }

    @Published private(set) var enabled: Bool
    @Published private var status: ResetStatus?
    @Published private var dismissed: Set<String>
    private var seen: Set<String>
    private let defaults: UserDefaults
    private let notices: HelixNotices
    private lazy var poller = ResetPoller { [weak self] data in try self?.receive(data) }

    init(defaults: UserDefaults, notices: HelixNotices) {
        self.defaults = defaults
        self.notices = notices
        enabled = defaults.bool(forKey: Key.enabled)
        seen = Set(defaults.stringArray(forKey: Key.seen) ?? [])
        dismissed = Set(defaults.stringArray(forKey: Key.dismissed) ?? [])
    }

    func setEnabled(_ value: Bool) {
        guard enabled != value else { return }
        defaults.removeObject(forKey: Key.baseline)
        defaults.set(value, forKey: Key.enabled)
        enabled = value
        if value {
            start()
        } else {
            poller.stop()
            status = nil
        }
    }

    func start() {
        if enabled { poller.start() }
    }

    func refresh() {
        if enabled { poller.refresh() }
    }

    func receive(_ data: Data, at now: Date = .now) throws {
        guard enabled else { return }
        let update = try ResetStatus.decode(data)
        status = update
        // Seed on the first successful snapshot after opt-in. Keep its date
        // across launches so a delayed, older ID cannot trigger an alert.
        let baseline = defaults.object(forKey: Key.baseline) as? Date
        func record(_ announcement: ResetStatus.Announcement) -> Bool {
            guard seen.insert(announcement.id).inserted else { return false }
            defaults.set(seen.sorted(), forKey: Key.seen)
            guard let baseline else { return false }
            return announcement.announcedAt >= baseline
        }
        if let reset = update.latest(at: now), record(reset), now < reset.expiresAt {
            notices.reset(reset.id, reset.resetType == .banked ? .banked : .regular(reset.announcedAt))
        }
        if let reset = update.scheduled(at: now), let date = reset.scheduledFor, record(reset) {
            notices.reset(reset.id, .scheduled(date, reset.link))
        }
        if baseline == nil { defaults.set(now, forKey: Key.baseline) }
    }

    func presentation(at now: Date) -> ResetNotice? {
        enabled ? status?.presentation(at: now, dismissed: dismissed) : nil
    }

    func dismiss(_ id: String) {
        if dismissed.insert(id).inserted {
            defaults.set(dismissed.sorted(), forKey: Key.dismissed)
        }
    }
}
