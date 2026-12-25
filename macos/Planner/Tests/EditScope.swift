import Foundation

// A selected chat or account can change while a schedule is being edited.
// The update must still identify the original scope, revision and local time.
@main
struct EditScope {
    static func main() throws {
        var fields: [String: Any] = [
            "id": "briefing", "revision": 3, "title": "Briefing", "prompt": "Review mail.",
            "project": "work", "account": "original", "gmail": "a@example.invalid",
            "date": "2027-03-28", "time": "02:30", "zone": "Europe/Berlin", "repeat": "daily",
            "wake": false, "mode": "local", "status": "active",
            "model": "fixture-mini", "effort": "minimal"
        ]
        let task = try plannerDecode(PlannerSchedule.self, fields)
        var snapshot: [String: Any] = [
            "projects": [["id": "personal"], ["id": "work"]],
            "provider": ["account": "another", "connected": true],
            "gmail": ["connected": true, "account": "a@example.invalid"]
        ]
        let context = PlannerContext(snapshot)
        let new = PlannerDraft(context: context).arguments
        guard new["project"] as? String == PlannerContext.taskFolder,
              new["gmail"] as? String == context.gmail, new["topic"] == nil, new["grants"] == nil else {
            print("A new task failed to bind its connected account or supplied obsolete tool settings.")
            exit(1)
        }
        var draft = PlannerDraft(context: context, source: task)
        draft.title = "Revised briefing"
        let values = draft.arguments
        guard draft.ready(in: context),
              values["id"] as? String == task.id, values["revision"] as? Int64 == task.revision,
              values["project"] as? String == task.project, values["account"] as? String == task.account,
              values["model"] as? String == task.model, values["effort"] as? String == task.effort,
              values["gmail"] as? String == task.gmail, values["date"] as? String == task.date,
              values["time"] as? String == task.time, values["zone"] as? String == task.zone else {
            print("The update lost its original scope or wall time.")
            exit(1)
        }
        snapshot["gmail"] = ["connected": true, "account": "b@example.invalid"]
        let switched = PlannerContext(snapshot)
        let edit = PlannerDraft(context: switched, source: task)
        guard edit.ready(in: switched), edit.arguments["gmail"] as? String == task.gmail else {
            print("A mailbox change blocked the edit or replaced the original mailbox.")
            exit(1)
        }
        snapshot["provider"] = [
            "account": task.account, "connected": true, "persistent_available": true,
            "capabilities": ["persistent": "Not tested"]
        ]
        let untested = PlannerContext(snapshot)
        var proposed = PlannerDraft(context: untested)
        proposed.title = task.title
        proposed.prompt = task.prompt
        proposed.mode = "persistent"
        guard !proposed.ready(in: untested) else {
            print("A catalog entry alone allowed an unverified Persistent schedule.")
            exit(1)
        }
        fields["mode"] = "persistent"
        fields.removeValue(forKey: "effort")
        let saved = PlannerDraft(context: untested, source: try plannerDecode(PlannerSchedule.self, fields))
        guard saved.mode == "persistent", saved.ready(in: untested) else {
            print("An existing Persistent task lost its mode or could no longer be edited.")
            exit(1)
        }
        snapshot["provider"] = [
            "account": task.account, "connected": true, "persistent_available": true,
            "capabilities": ["persistent": "Verified"]
        ]
        guard proposed.ready(in: PlannerContext(snapshot)) else {
            print("A verified profile could not schedule a Persistent task.")
            exit(1)
        }
        // A trigger replaces the time only when the owner chooses one.
        guard new["trigger"] == nil, edit.arguments["trigger"] == nil else {
            print("A task with a time mentioned a trigger.")
            exit(1)
        }
        var mail = PlannerDraft(context: context)
        mail.title = "Invoices"
        mail.prompt = "File them."
        mail.start = .mail
        guard !mail.ready(in: context) else {
            print("A mail trigger without a search could be saved.")
            exit(1)
        }
        mail.query = " from:billing "
        let request = mail.arguments["trigger"] as? [String: Any]
        guard mail.ready(in: context), request?["type"] as? String == "mail",
              request?["query"] as? String == "from:billing", request?["daily_limit"] as? Int == 20 else {
            print("A mail trigger lost its search or its default limit.")
            exit(1)
        }
        fields["repeat"] = "once"
        fields["active_run"] = "run"
        fields["trigger"] = ["type": "folder", "path": "/inbox", "daily_limit": 5, "used_today": 2,
                             "watching": true, "waiting": 0] as [String: Any]
        let watched = try plannerDecode(PlannerSchedule.self, fields)
        var folder = PlannerDraft(context: context, source: watched)
        guard watched.canEdit, watched.nextLabel(at: Date()) == "Watching", folder.start == .folder,
              (folder.arguments["trigger"] as? [String: Any])?["daily_limit"] as? Int == 5 else {
            print("Editing a folder trigger lost its settings.")
            exit(1)
        }
        folder.start = .time
        guard folder.arguments["trigger"] is NSNull, folder.wallTime > Date() else {
            print("Switching a trigger to a time kept the trigger or offered a past time.")
            exit(1)
        }
        print("Scheduled tasks kept their identities and required verification for new Persistent runs.")
    }
}
