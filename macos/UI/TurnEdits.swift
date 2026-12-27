import Foundation

/// The snapshot contains totals for the whole turn but only its first few paths.
/// Keep the recorded chat and checkout with the edit, even after a project switch.
struct HelixTurnEdits: Identifiable {
    let id: String
    let thread: String
    let root: String
    let started: Int64
    let summary: HelixObject

    init?(_ run: HelixObject) {
        guard let changes = run["changes"] as? HelixObject, changes.number("count") > 0,
              run.string("parent").isEmpty, !run.isActive else { return nil }
        id = run.recordID
        thread = run.string("thread")
        root = run.string("cwd")
        started = run.number("started")
        summary = changes
    }

    var count: Int { Int(summary.number("count")) }
    var title: String { count == 1 ? "Edited 1 file" : "Edited \(count) files" }
    var preview: ArraySlice<HelixObject> { summary.rows("files").prefix(3) }
    var more: Int { count - preview.count }
    var undone: Bool { summary.flag("undone") }
    var request: HelixObject { ["thread": thread, "run": id] }

    /// The service may have restored some paths and left others untouched.
    func problem(after result: HelixObject) -> String? {
        let conflicts = result.strings("conflicts")
        let errors = result.rows("errors").map { error in
            [error.string("file"), error.string("error")].filter { !$0.isEmpty }.joined(separator: ": ")
        }
        guard !result.flag("undone") || !conflicts.isEmpty || !errors.isEmpty else { return nil }
        var parts = [root]
        if !conflicts.isEmpty {
            parts.append("These files contain conflicting edits. Helix left them unchanged.\n" +
                         conflicts.joined(separator: "\n"))
        }
        if !errors.isEmpty { parts.append(errors.joined(separator: "\n")) }
        if let safety = result["safety"] as? String { parts.append("Helix saved a safety snapshot before undo.\n" + safety) }
        return parts.joined(separator: "\n\n")
    }
}
