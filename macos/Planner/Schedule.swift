import Foundation

struct PlannerSchedule: Identifiable, Decodable {
    let id: String
    let revision: Int64
    let project: String
    let account: String
    let model: String?
    let effort: String?
    let title: String
    let prompt: String
    let date: String
    let time: String
    let zone: String
    let `repeat`: String
    let mode: String
    let gmail: String?
    let wake: Bool
    let status: String
    let nextDue: Int64?
    let activeRun: String?
    let pending: Pending?
    let blocked: String?
    let last: PlannerRun?
    let trigger: Trigger?

    struct Pending: Decodable {
        let latestDue: Int64
        let count: Int
    }

    /// What starts the task instead of a time. Older schedules have none.
    struct Trigger: Decodable {
        let type: String
        let query: String?
        let path: String?
        let dailyLimit: Int
        let usedToday: Int
        let watching: Bool
        let waiting: Int

        var isMail: Bool { type == "mail" }
        var label: String {
            isMail ? "New mail matching “\(query ?? "")”" : "Changes in \(((path ?? "") as NSString).abbreviatingWithTildeInPath)"
        }
        var symbol: String { isMail ? "envelope" : "folder" }
    }

    var ended: Bool { status == "finished" || status == "cancelled" }
    var canEdit: Bool { !ended && !(activeRun != nil && `repeat` == "once" && trigger == nil) }
    var canRunNow: Bool { status != "cancelled" && activeRun == nil }
    var canDelete: Bool { ended && activeRun == nil }
    private var wallDay: Date? { try? Date.ISO8601FormatStyle().year().month().day().parse(date) }
    var startDate: String {
        guard let wallDay else { return date }
        var style = Date.FormatStyle(date: .abbreviated, time: .omitted)
        style.timeZone = .gmt
        return style.format(wallDay)
    }

    var timing: String {
        if let trigger { return trigger.label }
        let prefix: String
        switch `repeat` {
        case "once": prefix = "Once"
        case "weekly":
            if let day = wallDay {
                var weekday = Date.FormatStyle().weekday(.wide)
                weekday.timeZone = .gmt
                prefix = "Every \(weekday.format(day))"
            } else {
                prefix = "Weekly from \(date)"
            }
        default: prefix = `repeat`.capitalized
        }
        return "\(prefix) at \(time)"
    }

    /// Keep relative dates in the task’s zone, including while travelling.
    func nextLabel(at now: Date) -> String {
        if let trigger { return trigger.watching ? "Watching" : "Starting" }
        guard let nextDue else { return pending == nil ? "No next run" : "Pending" }
        let date = Date(timeIntervalSince1970: TimeInterval(nextDue))
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: zone) ?? .gmt
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now),
                                           to: calendar.startOfDay(for: date)).day
        guard days == 0 || days == 1 else { return plannerStamp(nextDue, zone: zone) }
        var style = Date.FormatStyle(date: .omitted, time: .shortened)
        style.timeZone = calendar.timeZone
        return (days == 0 ? "Today" : "Tomorrow") + " at " + style.format(date)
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
    let manual: Bool?
    let trigger: String?
    let usage: Usage?

    struct Usage: Decodable {
        let input, output, cached, missing: Int64
    }

    var id: String { runId }
    var delay: String {
        var parts: [String] = []
        if let trigger {
            let noun = trigger == "mail" ? "new message" : "changed file"
            parts.append("\(count) \(noun)\(count == 1 ? "" : "s")")
        } else if count > 1 { parts.append("\(count) runs combined") }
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
    static let taskFolder = "task-folder"
    let projects: [Object]
    let selectedProject: String
    let provider: Object
    let gmail: String?
    private let checkingMail: Bool
    let wake: Object
    let fixture: Bool

    init(_ snapshot: Object) {
        let projects = snapshot["projects"] as? [Object] ?? []
        self.projects = projects
        let threads = snapshot["threads"] as? [Object] ?? []
        let selected = threads.first { $0["id"] as? String == snapshot["thread"] as? String }
        selectedProject = selected?["project"] as? String ?? Self.taskFolder
        provider = snapshot["provider"] as? Object ?? [:]
        let mail = snapshot["gmail"] as? Object ?? [:]
        checkingMail = mail["loading"] as? Bool == true
        gmail = mail["connected"] as? Bool == true ? mail["account"] as? String : nil
        wake = snapshot["wake"] as? Object ?? [:]
        fixture = snapshot["fixture"] as? Bool == true
    }

    var account: String { provider["account"] as? String ?? "" }
    var connected: Bool { provider["connected"] as? Bool == true || fixture }
    var canCreate: Bool {
        !account.isEmpty && connected &&
            (fixture || (provider["model"] is String && provider["plan_enabled"] as? Bool == true &&
                         provider["usage_limited"] as? Bool != true))
    }

    func projectName(_ id: String) -> String {
        if id == Self.taskFolder { return "Task folder" }
        guard let project = projects.first(where: { $0["id"] as? String == id }),
              let name = project["name"] as? String else { return "Missing project" }
        if projects.contains(where: { $0["id"] as? String != id && $0["name"] as? String == name }),
           let path = project["path"] as? String {
            return "\(name) · \((path as NSString).abbreviatingWithTildeInPath)"
        }
        return name
    }

    func profileName(_ id: String) -> String {
        let accounts = provider["accounts"] as? [Object] ?? []
        let profile = accounts.first { $0["id"] as? String == id } ?? (id == account ? provider : [:])
        if accounts.count <= 1, let name = profile["display_name"] as? String, !name.isEmpty {
            return name
        }
        return profile["label"] as? String ?? "ChatGPT · \(id.prefix(8))"
    }

    func mailLabel(_ mailbox: String) -> String {
        checkingMail || gmail == mailbox ? mailbox : mailbox + " · Not connected"
    }

    func planIssue(for task: PlannerSchedule) -> String? {
        guard task.status != "cancelled" else { return nil }
        if let accounts = provider["accounts"] as? [Object] {
            let original = accounts.first { $0["id"] as? String == task.account }
            if original?["connected"] as? Bool != true {
                return "Reconnect the original ChatGPT profile to run this task."
            }
            if original?["plan_enabled"] as? Bool == false || original?["usage_limited"] as? Bool == true {
                return "Plan usage is unavailable on this task’s ChatGPT profile."
            }
        }
        return nil
    }
}

struct PlannerDraft: Identifiable {
    let id = UUID()
    let source: PlannerSchedule?
    let account: String
    let model: String?
    var project: String
    var title: String
    var prompt: String
    var wallTime: Date
    var frequency: String
    var start: Start
    var query: String
    var folder: String
    var dailyLimit: Int
    var zone: String
    var wake: Bool
    let gmail: String?
    var mode: String

    enum Start: String { case time, mail, folder }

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
        model = source == nil ? context.provider["model"] as? String : source?.model
        project = source?.project ?? context.selectedProject
        title = source?.title ?? ""
        prompt = source?.prompt ?? ""
        zone = source?.zone ?? TimeZone.current.identifier
        frequency = source?.repeat ?? "once"
        wake = source?.wake ?? false
        start = source?.trigger.map { $0.isMail ? .mail : .folder } ?? .time
        query = source?.trigger?.query ?? ""
        folder = source?.trigger?.path ?? ""
        dailyLimit = source?.trigger?.dailyLimit ?? 20
        // Editing a schedule must not silently bind a different mailbox.
        gmail = source == nil ? context.gmail : source?.gmail
        mode = source?.mode ?? "local"
        let calendar = Self.wallCalendar
        // A trigger has no time of its own to offer when switching to a schedule.
        if let source, source.trigger == nil {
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
            "wake": wake, "mode": mode
        ]
        switch start {
        case .time:
            // Only an edit that removes a trigger has to say so.
            if source?.trigger != nil { fields["trigger"] = NSNull() }
        case .mail:
            fields["trigger"] = ["type": "mail", "daily_limit": dailyLimit,
                                 "query": query.trimmingCharacters(in: .whitespacesAndNewlines)] as [String: Any]
        case .folder:
            fields["trigger"] = ["type": "folder", "path": folder, "daily_limit": dailyLimit] as [String: Any]
        }
        if start != .time { fields["wake"] = false }
        if let source {
            fields["id"] = source.id
            fields["revision"] = source.revision
        }
        if let model { fields["model"] = model }
        if mode == "persistent" { fields["effort"] = NSNull() }
        else if let effort = source?.effort { fields["effort"] = effort }
        fields["gmail"] = gmail.map { $0 as Any } ?? NSNull()
        return fields
    }

    func persistentIssue(in context: PlannerContext) -> String? {
        guard context.account == account else {
            return "Switch to this task’s ChatGPT profile to check Persistent support."
        }
        let selected: PlannerContext.Object
        if let model {
            let models = context.provider["models"] as? [PlannerContext.Object] ?? []
            guard let entry = models.first(where: { $0["slug"] as? String == model }) else {
                return "This task’s model is unavailable. Refresh the model list in Settings."
            }
            selected = entry
        } else {
            selected = context.provider
        }
        let capabilities = selected["capabilities"] as? PlannerContext.Object
        let support = capabilities?["persistent"] as? String
        if support == "Unavailable" || selected["persistent_available"] as? Bool == false {
            return "Persistent is unavailable for this model."
        }
        guard support == "Verified" else {
            return "Complete a Persistent chat with this model and profile before scheduling one."
        }
        return nil
    }

    func issue(in context: PlannerContext) -> String? {
        if source == nil && (context.account != account || !context.connected) {
            return "Your ChatGPT profile changed. Reopen this form to use the current profile."
        }
        if project != PlannerContext.taskFolder && !context.projects.contains(where: { $0["id"] as? String == project }) {
            return "Choose an available project."
        }
        if mode == "persistent", source?.mode != "persistent", let issue = persistentIssue(in: context) {
            return issue
        }
        if start == .mail, gmail == nil {
            return source == nil ? "Connect Gmail in Settings to start on new mail."
                : "This task has no Gmail account. Create another task to start on new mail."
        }
        if start == .mail, query.unicodeScalars.count > 500 { return "Use up to 500 characters for the Gmail search." }
        if title.unicodeScalars.count > 120 { return "Use up to 120 characters for the title." }
        if prompt.utf8.count > 256 * 1024 { return "Use up to 256 KiB of task instructions." }
        return nil
    }

    func ready(in context: PlannerContext) -> Bool {
        !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        (start != .mail || !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) &&
        (start != .folder || !folder.isEmpty) &&
        issue(in: context) == nil
    }
}
