import Foundation

/// The binding is stable for the lifetime of a checkout. Live Git status stays
/// out of snapshots, restart files and diff identities.
struct HelixWorktree: Hashable, Identifiable {
    let id: String
    let project: String
    let thread: String?
    let branch: String
    let base: String
    let prBase: String?
    let path: String
    /// The project may be a subdirectory of the checkout.
    let cwd: String

    init?(_ row: HelixObject) {
        let created = row.string("created_branch", row.string("branch"))
        guard !row.recordID.isEmpty, !row.string("project").isEmpty,
              !created.isEmpty, row.string("path").hasPrefix("/") else { return nil }
        id = row.recordID
        project = row.string("project")
        thread = row["thread"] as? String
        branch = created
        base = row.string("base")
        prBase = row["pr_base"] as? String
        path = row.string("path")
        cwd = row.string("cwd").hasPrefix("/") ? row.string("cwd") : path
    }

    var record: [String: String] {
        var fields = ["id": id, "project": project, "branch": branch, "base": base, "path": path, "cwd": cwd]
        fields["thread"] = thread
        fields["pr_base"] = prBase
        return fields
    }

    var removeRequest: HelixObject {
        var fields: HelixObject = ["project": project, "worktree": id]
        fields["thread"] = thread
        return fields
    }

    static func suggestion(_ name: String, draft: String) -> String {
        let words = name.lowercased().split { !$0.isLetter && !$0.isNumber }
        let slug = String(words.joined(separator: "-").prefix(24))
        return "helix/" + (slug.isEmpty ? "" : slug + "-") + String(draft.prefix(8))
    }

    struct Status: Identifiable {
        let tree: HelixWorktree
        var id: String { tree.id }
        let dirty: Bool
        let ahead: Int64
        let draft: Bool
        let ignored: Bool
        let active: Bool
        let missing: Bool
        let checkedOut: String
        let removable: Bool
        let error: String
        let reason: String

        init?(_ row: HelixObject) {
            guard let tree = HelixWorktree(row) else { return nil }
            self.tree = tree
            dirty = row.flag("dirty")
            ahead = row.number("ahead")
            draft = row.flag("draft")
            ignored = row.flag("ignored")
            active = row.flag("active")
            missing = row.flag("missing")
            checkedOut = row.string("branch", "Detached HEAD")
            removable = row.flag("removable")
            error = row.string("error")
            reason = row.string("reason")
        }

        var summary: String {
            if !error.isEmpty { return error }
            var parts = [dirty ? "Uncommitted changes" : "Clean"]
            if ahead > 0 { parts.append("\(ahead) ahead") }
            if ignored { parts.append("Ignored files") }
            if active { parts.append("Task active") }
            return parts.joined(separator: " · ")
        }
    }
}

extension Notification.Name {
    /// Refresh the visible badge after a Git action without polling the disk.
    static let helixWorktreeChanged = Notification.Name("HelixWorktreeChanged")
}
