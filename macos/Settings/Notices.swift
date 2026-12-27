import AppKit
import UserNotifications

/// macOS asks for permission only after a click on Allow or Enable.
@MainActor
final class HelixNotices: ObservableObject {
    enum Mode: String, CaseIterable {
        case all, needed, off

        var title: String {
            switch self {
            case .all: "Everything"
            case .needed: "When Helix needs me"
            case .off: "Off"
            }
        }
    }

    static let shared = HelixNotices()
    static let preference = "HelixNotifications"
    /// Shorter tasks end while the user still remembers them.
    nonisolated static let worthTelling: Int64 = 60

    @Published private(set) var status: UNAuthorizationStatus?
    @Published var mode: Mode {
        didSet { defaults.set(mode.rawValue, forKey: Self.preference) }
    }
    private let defaults: UserDefaults
    private let add: ((UNNotificationRequest) -> Void)?
    #if HELIX_UI_TESTING
    /// Test builds record what they would show, so no check depends on permission.
    private(set) var recorded: [[String: String]] = []
    #endif

    init(defaults: UserDefaults = .standard, add: ((UNNotificationRequest) -> Void)? = nil) {
        self.defaults = defaults
        self.add = add
        mode = defaults.string(forKey: Self.preference).flatMap(Mode.init) ?? .all
    }

    private var center: UNUserNotificationCenter? {
        #if HELIX_UI_TESTING
        nil
        #else
        Bundle.main.bundleIdentifier == nil ? nil : .current()
        #endif
    }

    func refresh() {
        guard let center else { return }
        Task { status = await center.notificationSettings().authorizationStatus }
    }

    /// Asks once. Later, only macOS settings can change the answer.
    func allow() async throws {
        guard let center else { return }
        if await center.notificationSettings().authorizationStatus == .notDetermined {
            _ = try await center.requestAuthorization(options: [.alert])
        } else if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") {
            NSWorkspace.shared.open(url)
        }
        status = await center.notificationSettings().authorizationStatus
    }

    func question(_ id: String, in thread: String) {
        guard mode != .off else { return }
        post(id, "Helix has a question", "Open the chat to review it.", ["thread": thread, "question": id])
    }

    func ended(_ thread: [String: Any]) {
        guard mode == .all, let id = thread["id"] as? String, let run = thread["last_run"] as? String else { return }
        post(run, thread["status"] as? String == "failed" ? "Task failed" : "Task finished",
             thread["title"] as? String ?? "", ["thread": id])
    }

    enum UsageReset {
        case regular(Date)
        case banked
        case scheduled(Date, URL?)
    }

    /// Reset alerts have their own opt-in, independent of the chat picker.
    func reset(_ id: String, _ event: UsageReset) {
        let title, body: String
        var info = ["reset": id]
        let stamp = Date.FormatStyle.dateTime.month(.abbreviated).day().hour().minute()
        switch event {
        case .regular(let date):
            title = "Usage limits reset"
            body = "Reset announced \(date.formatted(stamp))."
        case .banked:
            title = "Banked reset available"
            body = "Open ChatGPT Usage to redeem your reset credit."
        case .scheduled(let date, let link):
            title = "Usage reset scheduled"
            body = "Scheduled for \(date.formatted(stamp))."
            info["announcement"] = link?.absoluteString
        }
        post("reset." + id, title, body, info)
    }

    private func post(_ id: String, _ title: String, _ body: String, _ info: [String: String]) {
        #if HELIX_UI_TESTING
        recorded.append(info.merging(["title": title, "body": body]) { old, _ in old })
        #endif
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.userInfo = info
        let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        if let add { add(request) } else if status == .authorized { center?.add(request) }
    }

    /// Chats whose long task ended between two lists, the old one read at `seen`.
    /// A rewind or its undo can bring an earlier task back as the last one, and
    /// that is not news.
    nonisolated static func ended(_ old: [[String: Any]], _ new: [[String: Any]], since seen: Date) -> [[String: Any]] {
        func number(_ row: [String: Any], _ key: String) -> Int64 { (row[key] as? NSNumber)?.int64Value ?? 0 }
        let before = Dictionary(old.map { ($0["id"] as? String ?? "", $0) }) { first, _ in first }
        return new.filter { thread in
            guard ["completed", "failed"].contains(thread["status"] as? String),
                  let run = thread["last_run"] as? String,
                  number(thread, "last_ended") - number(thread, "last_started") >= worthTelling,
                  let known = before[thread["id"] as? String ?? ""] else { return false }
            if known["last_run"] as? String == run {
                return ["ready", "running", "waiting", "paused"].contains(known["status"] as? String)
            }
            // Times are whole seconds, and the old list took a moment to arrive.
            return number(thread, "last_started") > number(known, "last_started")
                && number(thread, "last_ended") >= Int64(seen.timeIntervalSince1970) - 5
        }
    }
}
