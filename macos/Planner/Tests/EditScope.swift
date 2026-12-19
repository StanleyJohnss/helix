import Foundation

// A selected chat or account can change while a schedule is being edited.
// The update must still identify the original scope, revision and local time.
@main
struct EditScope {
    static func main() throws {
        let task = try plannerDecode(PlannerSchedule.self, [
            "id": "briefing", "revision": 3, "title": "Briefing", "prompt": "Review mail.",
            "project": "work", "account": "original", "grants": ["gmail"], "gmail": "a@example.invalid",
            "date": "2027-03-28", "time": "02:30", "zone": "Europe/Berlin", "repeat": "daily",
            "wake": false, "mode": "local", "status": "active"
        ])
        var snapshot: [String: Any] = [
            "projects": [["id": "personal"], ["id": "work"]],
            "provider": ["account": "another", "connected": true],
            "gmail": ["connected": true, "account": "a@example.invalid"]
        ]
        let context = PlannerContext(snapshot)
        var draft = PlannerDraft(context: context, source: task)
        draft.title = "Revised briefing"
        let values = draft.arguments
        guard draft.ready(in: context),
              values["id"] as? String == task.id, values["revision"] as? Int64 == task.revision,
              values["project"] as? String == task.project, values["account"] as? String == task.account,
              values["gmail"] as? String == task.gmail, values["date"] as? String == task.date,
              values["time"] as? String == task.time, values["zone"] as? String == task.zone else {
            print("The update lost its original scope or wall time.")
            exit(1)
        }
        snapshot["gmail"] = ["connected": true, "account": "b@example.invalid"]
        guard !draft.ready(in: PlannerContext(snapshot)) else {
            print("The editor accepted a different mailbox.")
            exit(1)
        }
        print("Scheduled task edit kept its original account, project, revision and wall time.")
    }
}
