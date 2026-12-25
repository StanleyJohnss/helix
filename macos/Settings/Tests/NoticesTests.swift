import Foundation
import UserNotifications

@main
struct NoticesTests {
    typealias Object = [String: Any]

    static func chat(_ status: String, run: String? = "a", _ started: Int = 100, _ ended: Int? = nil) -> Object {
        var row: Object = ["id": "chat", "title": "Fix the build", "status": status]
        row["last_run"] = run
        row["last_started"] = started
        row["last_ended"] = ended
        return row
    }

    static func news(_ old: Object?, _ new: Object, seen: TimeInterval = 170) -> Bool {
        !HelixNotices.ended(old.map { [$0] } ?? [], [new], since: Date(timeIntervalSince1970: seen)).isEmpty
    }

    @MainActor static func main() {
        for state in ["ready", "running", "waiting", "paused"] {
            precondition(news(chat(state), chat("completed", 100, 160)))
            precondition(news(chat(state), chat("failed", 100, 160)))
        }
        // A short task, a stopped one, one still running and one already seen.
        precondition(!news(chat("running"), chat("completed", 100, 159)))
        precondition(!news(chat("running"), chat("cancelled", 100, 900)))
        precondition(!news(chat("running"), chat("running")))
        precondition(!news(chat("completed", 100, 160), chat("completed", 100, 160)))
        // It started and ended while the service could not be reached.
        precondition(news(chat("completed", 100, 160), chat("completed", run: "b", 200, 300)))
        precondition(news(chat("idle", run: nil, 0), chat("failed", 200, 300)))
        // A rewind brings back an older task. A branch or an import adds a chat.
        precondition(!news(chat("completed", run: "b", 200, 300), chat("completed", 100, 190)))
        // Undoing the rewind brings back the newer one, which ended long ago.
        precondition(!news(chat("completed", 100, 190), chat("completed", run: "b", 200, 300), seen: 900))
        precondition(!news(chat("idle", run: nil, 0), chat("failed", 200, 300), seen: 900))
        precondition(!news(nil, chat("completed", 100, 900)))

        let suite = "helix-notices-\(ProcessInfo.processInfo.processIdentifier)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        var sent: [UNNotificationRequest] = []
        let notices = HelixNotices(defaults: defaults) { sent.append($0) }
        func send() -> [String] {
            sent = []
            notices.question("q", in: "chat")
            notices.approval("p", in: "chat")
            notices.ended(chat("completed", 100, 160))
            notices.ended(chat("failed", run: "b", 200, 300))
            return sent.map(\.content.title)
        }
        precondition(notices.mode == .all)
        precondition(send() == ["Helix has a question", "Helix needs your approval", "Task finished", "Task failed"])
        precondition(sent[2].content.body == "Fix the build" && sent[2].identifier == "a")
        precondition(sent.allSatisfy { $0.content.userInfo["thread"] as? String == "chat" })
        precondition(sent[0].content.userInfo["question"] as? String == "q")
        notices.mode = .needed
        precondition(send() == ["Helix has a question", "Helix needs your approval"])
        notices.mode = .off
        precondition(send().isEmpty)
        precondition(HelixNotices(defaults: defaults).mode == .off)
        print("Finished, failed, short and rewound tasks, notification settings and links passed.")
    }
}
