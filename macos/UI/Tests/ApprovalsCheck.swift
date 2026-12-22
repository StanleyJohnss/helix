import Foundation

/// Approvals parse like open questions: only pending rows with an id are shown,
/// and "Allow for this task" appears only when the scopes include "task".
@main private struct ApprovalsCheck {
    static func main() {
        let once: HelixObject = ["id": "a1", "thread": "t1", "status": "pending", "class": "fetch", "scopes": ["once"]]
        let task: HelixObject = ["id": "a2", "thread": "t1", "status": "pending", "class": "fetch", "scopes": ["once", "task"]]
        let done: HelixObject = ["id": "a3", "thread": "t2", "status": "approved", "scopes": ["once"]]
        let snapshot: HelixObject = ["approvals": [once, task, done]]
        let pending = HelixApprovals.pending(snapshot)
        precondition(pending.map(\.recordID) == ["a1", "a2"], "Only pending approvals are listed")
        precondition(HelixApprovals.pending([:]).isEmpty, "A snapshot without approvals is empty")
        precondition(!HelixApprovals.allowsTask(once) && HelixApprovals.allowsTask(task), "Task scope follows scopes")
        precondition(HelixApprovals.explanation(once).hasPrefix("Downloads these crates"), "Fetch explanation")
        precondition(HelixApprovals.explanation(["class": "other"]).hasPrefix("Needs your approval"), "Unknown class")
    }
}
