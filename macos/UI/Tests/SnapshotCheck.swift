import Foundation

@main enum SnapshotCheck {
    static func main() {
        streamEdits()
        retainedHistory()
        earlyCompletion()
        print("Snapshot edits, retained history and job receipts passed.")
    }

    /// A stale boundary or a hole must request a fresh snapshot. Edits to
    /// unloaded records are safe to skip only when an earlier page exists.
    static func streamEdits() {
        let current: [HelixObject] = [["id": 7, "text": "First"], ["id": 9, "text": "Second"]]
        let delta: [HelixObject] = [
            ["id": 4, "text": "Older"], ["id": 7, "text": "Revised"], ["id": 10, "text": "Last"]
        ]
        let merge = HelixSnapshotMerge.events
        let rows = merge(current, true, delta, 9)
        precondition(rows?.map { $0.string("text") } == ["Revised", "Second", "Last"])
        precondition(merge(current, false, delta, 9) == nil)
        precondition(merge(current, true, delta, 8) == nil)
        precondition(merge(current, true, [["id": 8]], 9) == nil)
        precondition(merge(current, true, [["id": 11], ["id": 10]], 9) == nil)
    }

    static func retainedHistory() {
        let runs: [HelixObject] = [
            ["id": "old"], ["id": "parent"], ["id": "child", "parent": "parent"], ["id": "latest"]
        ]
        let records: [HelixObject] = [
            ["id": 1, "run": "old", "kind": "user"],
            ["id": 2, "run": "parent", "kind": "user"],
            ["id": 3, "run": "child", "kind": "assistant"],
            ["id": 4, "run": "child", "kind": "ask"],
            ["id": 5, "run": "latest", "kind": "artifact"]
        ]
        let window: [HelixObject] = [["id": 6, "run": "child", "kind": "result"]]
        let kept = HelixSnapshotMerge.kept(records, of: runs, in: window)
        precondition(kept.map { $0.number("id") } == [2, 4, 5])
        let overlap = kept + window + [["id": 4, "text": "Revised question"]]
        let joined = HelixSnapshotMerge.kept(overlap, below: window)
        precondition(joined.map { $0.number("id") } == [2, 4, 5])
        precondition(joined[1].string("text") == "Revised question")
        let views = HelixSnapshotMerge.artifacts(
            ["artifacts": [["artifact_id": "a", "revision": 1], ["artifact_id": "b", "revision": 2]]],
            adding: ["artifacts": [["artifact_id": "a", "revision": 3]]])
        precondition(views.map { $0.number("revision") } == [3, 2])
    }

    /// The final result can arrive before its queue receipt. Keep the tool
    /// identity, prefer its job's outcome and leave unrelated jobs alone.
    static func earlyCompletion() {
        let records: [HelixObject] = [
            ["kind": "job", "data": ["job": "a", "tool": "bash", "status": "done", "output": "Saved"]],
            ["kind": "tool", "data": ["operation_id": "a", "tool": "workspace", "path": "report.md"]],
            ["kind": "result", "text": "Result", "data": ["operation_id": "a", "status": "queued", "path": NSNull()]],
            ["kind": "job", "data": ["job": "b", "status": "running"]]
        ]
        let rows = HelixActivityReceipts.merge(records)
        precondition(rows.map { $0.string("kind") } == ["tool", "job"])
        let result = rows[0].object("data")
        precondition(result.string("tool") == "workspace" && result.string("path") == "report.md")
        precondition(result.string("output") == "Saved" && result.string("status") == "done")
        precondition(rows[1].object("data").string("job") == "b")
    }
}
