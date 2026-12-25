import Foundation

/// What a review covers. The raw value is kept with the step's other fields.
enum HelixReviewScope: String, CaseIterable {
    case uncommitted, branch, commit

    var title: String {
        switch self {
        case .uncommitted: "Uncommitted"
        case .branch: "Branch"
        case .commit: "Commit"
        }
    }
}

/// The built-in review request. It travels as an ordinary message: Astra hands
/// it to a new agent, which starts without the chat, and answers in the chat.
enum HelixReviewRequest {
    /// A revision goes into a Git command, so only plain names are taken.
    static func validRevision(_ text: String) -> Bool {
        text.isEmpty || text.range(of: #"^[\p{L}\p{N}_@][\p{L}\p{N}_./@^~+#=-]*$"#, options: .regularExpression) != nil
    }

    /// `folder` names a linked folder of the project, nil its main one.
    static func text(_ scope: HelixReviewScope, revision: String = "", folder: String? = nil, focus: String = "") -> String {
        let focus = focus.trimmingCharacters(in: .whitespacesAndNewlines)
        let special = focus.isEmpty ? "" : "\n> Look especially closely at this: \(focus)"
        let place = folder.map { " in the linked folder `\($0)`" } ?? ""
        let subject: String
        let source: String
        switch scope {
        case .uncommitted:
            subject = "the uncommitted changes"
            source = "Get them with `git status --short` and `git diff HEAD`, and read new files whole. "
                + "Without a Git repository, look at the path of the folder. Only if it is a working copy that Helix made, "
                + "`…/org.helix.desktop/projects/…/workspace`, the original version is beside it: `diff -ru ../base .`. "
                + "If it is not, or `../base` cannot be read, say that there is nothing to compare with."
        case .branch:
            subject = "the commits of this branch since " + (revision.isEmpty ? "the repository’s default branch" : "`\(revision)`")
            source = revision.isEmpty
                ? "Find the default branch, then get the changes with `git diff DEFAULT...HEAD`."
                : "Get the changes with `git diff \(revision)...HEAD`."
        case .commit:
            subject = revision.isEmpty ? "the last commit" : "commit `\(revision)`"
            source = "Get it with `git show --diff-merges=first-parent \(revision.isEmpty ? "HEAD" : revision)`."
        }
        return """
        Review \(subject)\(place).

        Start one agent for this in the shared workspace and wait for it. It has not seen this chat. \
        Give it the task below word for word and nothing about how or why the changes were made. \
        If you cannot start an agent, say so and stop, because a review by you would not be independent.

        > Review \(subject)\(place). \(source) Read the surrounding code and the callers as needed. Do not change any files.
        > Report only defects you can explain with a concrete case: wrong results, lost data, crashes, broken callers, security holes. \
        Leave out style and praise. For each one give the severity (high, medium or low), the file and line, the case and what goes wrong. \
        If you find none, say so and name what you checked.\(special)

        Check each finding against the code yourself and drop those that do not hold. Do not change any files. \
        Answer with the rest, most severe first. Start each with its severity and a link to the line with the full path, \
        written as `[src/name.rs:12](</full/path/src/name.rs:12>)`: keep the angle brackets and do not escape the path.
        """
    }
}
