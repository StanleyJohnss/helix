import Foundation

struct PlannerSchedule: Identifiable, Decodable {
    let id: String
    let revision: Int64
    let project: String
    let account: String
    let title: String
    let prompt: String
    let date: String
    let time: String
    let zone: String
    let `repeat`: String
    let mode: String
    let grants: [String]
    let gmail: String?
    let topic: String?
    let wake: Bool
    let status: String
    let nextDue: Int64?
    let activeRun: String?
    let pending: Pending?
    let blocked: String?
    let last: PlannerRun?

    struct Pending: Decodable {
        let latestDue: Int64
        let count: Int
    }

    var ended: Bool { status == "finished" || status == "cancelled" }
    var canEdit: Bool { !ended && !(activeRun != nil && `repeat` == "once") }
    var timing: String {
        let prefix: String
        switch `repeat` {
        case "once": prefix = date
        case "weekly": prefix = "Weekly from \(date)"
        default: prefix = `repeat`.capitalized
        }
        return "\(prefix) at \(time) · \(zone)"
    }
}

struct PlannerRun: Identifiable, Decodable {
    let runId: String
    let revision: Int64
    let status: String
    let result: String?
    let zone: String
    let firstDue: Int64
    let latestDue: Int64
    let actual: Int64
    let count: Int
    let lateBy: Int64

    var id: String { runId }
    var delay: String {
        var parts: [String] = []
        if count > 1 { parts.append("\(count) runs combined") }
        if lateBy > 0 {
            let days = lateBy / 86400
            let hours = lateBy / 3600 % 24
            let minutes = lateBy / 60 % 60
            var units: [String] = []
            if days > 0 { units.append("\(days)d") }
            if hours > 0 { units.append("\(hours)h") }
            if minutes > 0 { units.append("\(minutes)m") }
            if lateBy % 60 > 0 { units.append("\(lateBy % 60)s") }
            parts.append(units.joined(separator: " ") + " late")
        }
        return parts.joined(separator: " · ")
    }
}

func plannerDecode<T: Decodable>(_ type: T.Type, _ input: Any) throws -> T {
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try decoder.decode(type, from: JSONSerialization.data(withJSONObject: input, options: [.fragmentsAllowed]))
}

func plannerStamp(_ timestamp: Int64, zone: String, seconds: Bool = false) -> String {
    let date = Date(timeIntervalSince1970: TimeInterval(timestamp))
    var style = Date.FormatStyle(date: .abbreviated, time: seconds ? .standard : .shortened)
    style.timeZone = TimeZone(identifier: zone) ?? .gmt
    return style.format(date)
}

struct PlannerContext {
    typealias Object = [String: Any]
    let projects: [Object]
    let selectedProject: String
    let provider: Object
    let gmail: String?
    let wake: Object
    let fixture: Bool

    init(_ snapshot: Object) {
        let projects = snapshot["projects"] as? [Object] ?? []
        self.projects = projects
        let threads = snapshot["threads"] as? [Object] ?? []
        let selected = threads.first { $0["id"] as? String == snapshot["thread"] as? String }
        selectedProject = selected?["project"] as? String ?? projects.first?["id"] as? String ?? ""
        provider = snapshot["provider"] as? Object ?? [:]
        let mail = snapshot["gmail"] as? Object ?? [:]
        gmail = mail["connected"] as? Bool == true ? mail["account"] as? String : nil
        wake = snapshot["wake"] as? Object ?? [:]
        fixture = snapshot["fixture"] as? Bool == true
    }

    var account: String { provider["account"] as? String ?? "" }
    var connected: Bool { provider["connected"] as? Bool == true || fixture }
    var canCreate: Bool {
        !projects.isEmpty && !account.isEmpty && connected &&
            (fixture || (provider["model"] is String && provider["plan_enabled"] as? Bool == true &&
                         provider["usage_limited"] as? Bool != true))
    }

    func projectName(_ id: String) -> String {
        projects.first { $0["id"] as? String == id }?["name"] as? String ?? "Missing project"
    }

    func profileName(_ id: String) -> String {
        let accounts = provider["accounts"] as? [Object]
        if let label = accounts?.first(where: { $0["id"] as? String == id })?["label"] as? String {
            return label
        }
        if id == account, let label = provider["label"] as? String { return label }
        return id
    }

    func accessIssue(for task: PlannerSchedule) -> (message: String, pane: String)? {
        guard !task.ended else { return nil }
        if let accounts = provider["accounts"] as? [Object] {
            let original = accounts.first { $0["id"] as? String == task.account }
            if original?["connected"] as? Bool != true {
                return ("Reconnect the original ChatGPT profile to run this task.", "chatgpt")
            }
            if original?["plan_enabled"] as? Bool == false || original?["usage_limited"] as? Bool == true {
                return ("Plan usage is unavailable on this task’s ChatGPT profile.", "chatgpt")
            }
        }
        if let mailbox = task.gmail, mailbox != gmail {
            return ("Reconnect \(mailbox) or edit the task to remove Gmail access.", "gmail")
        }
        return nil
    }
}

struct PlannerDraft: Identifiable {
    let id = UUID()
    let source: PlannerSchedule?
    let account: String
    var project: String
    var title: String
    var prompt: String
    var wallTime: Date
    var frequency: String
    var zone: String
    var wake: Bool
    var grants: Set<String>
    var gmail: String?
    var topic: String
    var mode: String

    static let access = [
        ("workspace", "Workspace"), ("search", "Web search"), ("gmail", "Gmail"),
        ("browser", "Browser"), ("personal", "Personal tab"), ("mac", "Mac apps"),
        ("extensions", "Extensions")
    ]

    // Preserve wall-clock fields, even during a DST gap. The Rust calendar alone
    // resolves them in the selected zone and owns every change to the next due time.
    static var wallCalendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        return calendar
    }

    init(context: PlannerContext, source: PlannerSchedule? = nil, now: Date = Date()) {
        self.source = source
        account = source?.account ?? context.account
        project = source?.project ?? context.selectedProject
        title = source?.title ?? ""
        prompt = source?.prompt ?? ""
        zone = source?.zone ?? TimeZone.current.identifier
        frequency = source?.repeat ?? "once"
        wake = source?.wake ?? false
        grants = Set(source?.grants ?? [])
        gmail = source?.gmail
        topic = source?.topic ?? ""
        mode = source?.mode ?? "local"
        let calendar = Self.wallCalendar
        if let source {
            let date = source.date.split(separator: "-").compactMap { Int($0) }
            let time = source.time.split(separator: ":").compactMap { Int($0) }
            if date.count == 3 && time.count == 2,
               let parsed = calendar.date(from: .init(year: date[0], month: date[1], day: date[2],
                                                      hour: time[0], minute: time[1])) {
                wallTime = parsed
                return
            }
        }
        var today = calendar.dateComponents(in: TimeZone.current, from: now)
        today = DateComponents(year: today.year, month: today.month, day: today.day, hour: 9)
        wallTime = (calendar.date(from: today) ?? now).addingTimeInterval(86400)
    }

    var arguments: [String: Any] {
        let components = Self.wallCalendar.dateComponents([.year, .month, .day, .hour, .minute], from: wallTime)
        let date = String(format: "%04d-%02d-%02d", components.year!, components.month!, components.day!)
        let time = String(format: "%02d:%02d", components.hour!, components.minute!)
        var fields: [String: Any] = [
            "account": account, "project": project,
            "title": title.trimmingCharacters(in: .whitespacesAndNewlines),
            "prompt": prompt, "date": date, "time": time, "zone": zone, "repeat": frequency,
            "wake": wake, "grants": grants.sorted(), "mode": mode
        ]
        if let source {
            fields["id"] = source.id
            fields["revision"] = source.revision
        }
        fields["gmail"] = gmail.map { $0 as Any } ?? NSNull()
        let publicTopic = topic.trimmingCharacters(in: .whitespacesAndNewlines)
        fields["topic"] = grants.contains("search") && !publicTopic.isEmpty ? publicTopic as Any : NSNull()
        return fields
    }

    func issue(in context: PlannerContext) -> String? {
        if source == nil && (context.account != account || !context.connected) {
            return "Your ChatGPT profile changed. Reopen this form to use the current profile."
        }
        if !context.projects.contains(where: { $0["id"] as? String == project }) {
            return "Choose an available project."
        }
        if grants.contains("gmail") && (gmail == nil || gmail != context.gmail) {
            return "Reconnect the original Gmail account or remove Gmail access."
        }
        if mode == "persistent", context.account == account,
           let capabilities = context.provider["capabilities"] as? [String: String],
           capabilities["persistent"] == "Unavailable" {
            return "Persistent is unavailable on this profile. Choose Local continuation to proceed."
        }
        if grants.contains("search") && topic.unicodeScalars.count > 1024 {
            return "Use up to 1,024 characters for the public topic."
        }
        if title.unicodeScalars.count > 120 { return "Use up to 120 characters for the title." }
        if prompt.unicodeScalars.count > 32768 { return "Use up to 32,768 characters for instructions." }
        return nil
    }

    func ready(in context: PlannerContext) -> Bool {
        !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        issue(in: context) == nil
    }
}
