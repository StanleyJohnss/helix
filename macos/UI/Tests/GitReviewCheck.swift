import SwiftUI

/// Just the existing message boundary. No app, account, Git or network.
@MainActor final class HelixSession: ObservableObject {
    var diffNotes: [HelixDiffScope: HelixDiffNotes] = [:]
    var provider: HelixObject = ["account": "first"]
    var project: HelixObject? = ["id": "repo", "path": "/project"]
    var worktree: HelixWorktree?
    var threadID: String? = "chat"
    var connected = true, current = true, otherAccount = false, narrow = false
    var failure: String?
    var submitTo: (String, [HelixContext]) -> Bool = { _, _ in false }
    func newChat(in project: String) { self.project = ["id": project]; threadID = "new" }
    func submit(_ id: String, places: [HelixContext]) async throws -> Bool { submitTo(id, places) }
    func closePanel() {}
}

@main struct GitReviewCheck {
    @MainActor static func main() async throws {
        // Swift treats CRLF as a single Character. A split on Character("\n")
        // would silently stage a different raw patch offset.
        let patch = [
            "diff --git a/a b/a", "--- a/a", "+++ b/a", "@@ -4,2 +4,2 @@ fn", " context\r",
            "---old 🦊", "\\ No newline at end of file", "+++new 🦊", "\\ No newline at end of file",
            "@@ -19 +19,2 @@", "-a", "+b", "+c", "diff --git a/b b/b", "--- a/b", "+++ b/b",
            "@@ -0,0 +1 @@", "+\u{301}буквы"
        ].joined(separator: "\n") + "\n"
        let paths = [HelixPatch.Path(name: "путь с пробелом.swift", from: "раньше.swift"), HelixPatch.Path(name: "второй.rs")]
        let diff = try await HelixPatch.read(patch, paths: paths)
        let file = diff.files[0], columns = file.rows(split: true, folded: true)
        precondition(file.hunks.count == 2 && file.additions == 3 && file.removals == 2)
        precondition(!columns.contains { file.lines[$0.id].kind == .unchanged })
        let pair = columns.first { file.lines[$0.id].changed }!
        let before = file.lines[pair.left!], after = file.lines[pair.right!]
        precondition(before.old == 5 && before.new == nil && after.new == 5 && after.old == nil)
        precondition(before.noNewline && after.noNewline && before.emphasis != nil)
        precondition(after.text == "++new 🦊" && before.text == "--old 🦊")
        let change = HelixPatchEdit.lines([after.offset, file.lines.last!.offset])
        let copy: HelixObject = ["status": "copied", "path": "new", "from": "old"]
        let rename: HelixObject = ["status": "renamed", "path": "after", "from": "before"]
        precondition(HelixPatchEdit.filePaths([copy, rename]) == ["new", "after", "before"])
        let request = change.request(path: file.path.name, revision: "seen", staged: true)!
        precondition(request.0 == "unstage_lines" && request.1["lines"] as? [Int] == [7, 12])
        precondition(request.1.string("revision") == "seen" && request.1.string("path") == file.path.name)
        precondition(HelixPatchEdit.discard(1).request(path: "a", revision: "seen", staged: true) == nil)
        precondition(diff.files[1].lines.last?.text == "\u{301}буквы")
        do {
            _ = try HelixPatch(patch, paths: [paths[0]])
            fatalError("A mismatched file list could attach a comment to the wrong path")
        } catch {}

        // No row for a running turn, a child or a turn without edits. The
        // preview never invents totals from the first three paths.
        var turn: HelixObject = ["id": "task", "thread": "chat", "status": "completed", "cwd": "/work"]
        precondition(HelixTurnEdits(turn) == nil)
        turn["changes"] = ["count": 0]
        precondition(HelixTurnEdits(turn) == nil)
        turn["changes"] = ["count": 4, "added": 7, "removed": 2, "files": [
            ["path": "a", "added": 1], ["path": "b", "added": 1], ["path": "c", "added": 1]
        ]] as HelixObject
        let edits = HelixTurnEdits(turn)!
        precondition(edits.title == "Edited 4 files" && edits.preview.count == 3 && edits.more == 1)
        precondition(edits.summary.number("added") == 7 && edits.summary.number("removed") == 2)
        precondition(edits.request.string("thread") == "chat" && edits.request.string("run") == "task")
        turn["status"] = "running"
        precondition(HelixTurnEdits(turn) == nil)
        turn["status"] = "completed"
        turn["parent"] = "root"
        precondition(HelixTurnEdits(turn) == nil)
        let problem = edits.problem(after: ["files": ["a"], "conflicts": ["b.swift"], "safety": "saved",
                                            "errors": [["file": "c.swift", "error": "not writable"]]])!
        precondition(problem.contains("b.swift") && problem.contains("c.swift: not writable") && problem.contains("saved"))
        precondition(edits.problem(after: ["undone": true]) == nil)

        // The owner's note stays separate from the excerpt. A failed submit
        // or a change of account must leave it in the originating chat.
        let session = HelixSession()
        let row: HelixObject = ["id": "isolation", "project": "repo", "thread": "chat", "path": "/work/Одно",
                                "branch": "helix/задача", "base": "origin/topic", "pr_base": "topic"]
        let isolated = HelixWorktree(row)!
        precondition(isolated.cwd == isolated.path)
        let nested = HelixWorktree(row.merging(["cwd": "/work/Одно/Sources"]) { _, new in new })!
        precondition(HelixWorktree(nested.record)?.cwd == "/work/Одно/Sources")
        let saved = try JSONEncoder().encode(isolated.record)
        let restored = try JSONDecoder().decode([String: String].self, from: saved)
        precondition(HelixWorktree(restored) == isolated)
        let detachedRow = row.merging(["thread": NSNull()]) { _, new in new }
        let orphan = HelixWorktree(detachedRow)!
        precondition(orphan.removeRequest["thread"] == nil && orphan.removeRequest.string("worktree") == "isolation")
        session.worktree = isolated
        let scope = HelixDiffScope(session, project: "repo", folder: "/project")
        precondition(scope.request.string("worktree") == "isolation" && scope.request.string("thread") == "chat")
        precondition(scope.worktree?.prBase == "topic")
        let other = HelixDiffScope(session, project: "repo", folder: "/linked")
        precondition(other.worktree == nil && other.request["worktree"] == nil)
        let detached = row.merging(["branch": NSNull(), "created_branch": isolated.branch]) { _, new in new }
        precondition(HelixWorktree.Status(detached)?.checkedOut == "Detached HEAD")
        session.worktree = nil
        let normal = HelixDiffScope(session, project: "repo", folder: "/project")
        precondition(normal != scope && normal.request["worktree"] is NSNull)
        let source = HelixDiffSource(root: "/project", label: "Commit 123", revision: "123")
        let old = source.point(in: file, at: pair.left!)!
        let hunk = source.point(in: file, at: file.hunks[1].header)!
        precondition(old.path == "/project/раньше.swift" && old.location == "line=5" && old.quote.contains("old 5"))
        precondition(hunk.path == "/project/путь с пробелом.swift" && hunk.location == "line=19-20")
        let notes = session.reviewNotes(HelixDiffScope(session, project: "repo", folder: source.root))
        notes.text(at: old).wrappedValue = "Explain this"
        notes.text(at: hunk).wrappedValue = "Проверь границы"
        session.provider = ["account": "other"]
        session.submitTo = { _, _ in fatalError("Wrong account") }
        await notes.send(session)
        session.provider = ["account": "first"]
        // The same thread can move to a checkout while a note is pending.
        session.worktree = isolated
        await notes.send(session)
        precondition(notes.items.count == 2)
        session.worktree = nil
        session.submitTo = { id, items in
            precondition(id == "chat" && items.count == 2 && items[0].quote == old.quote && items[1].comment == "Проверь границы")
            return false
        }
        await notes.send(session)
        precondition(notes.items.count == 2 && notes.error != nil)
        session.submitTo = { _, _ in
            notes.text(at: old).wrappedValue = "New text"
            session.threadID = "elsewhere"
            return true
        }
        await notes.send(session)
        precondition(notes.items.count == 1 && notes.items[0].text == "New text")
        // A standalone chat can open a recorded turn without a linked project.
        // Its notes must stay in that chat, even when the panel is wide.
        session.project = nil
        session.threadID = "private"
        let standalone = HelixDiffScope(session, project: "", folder: "/private/chat")
        precondition(standalone.request.string("thread") == "private")
        let local = session.reviewNotes(standalone)
        local.text(at: old).wrappedValue = "Check this edit"
        session.submitTo = { id, items in
            precondition(id == "private" && items.first?.comment == "Check this edit")
            return true
        }
        await local.send(session)
        precondition(local.items.isEmpty)
        print("Passed Git patch offsets, file boundaries, note routing and failed sends")
    }
}
