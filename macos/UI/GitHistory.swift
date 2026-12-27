import SwiftUI

enum HelixGitPage: String, CaseIterable {
    case files = "Files", history = "History", pulls = "Pull Requests"
}

enum HelixGitTarget: Hashable {
    case file(path: String, staged: Bool)
    case commit(sha: String, subject: String)
    case pull(repo: String, number: Int64, head: String, title: String)

    var page: HelixGitPage {
        switch self {
        case .file: .files
        case .commit: .history
        case .pull: .pulls
        }
    }

    var label: String {
        switch self {
        case .file(let path, _): path
        case .commit(let sha, let subject): "\(sha.prefix(8))  \(subject)"
        case .pull(_, let number, _, let title): "#\(number)  \(title)"
        }
    }

    func request() -> (String, HelixObject) {
        switch self {
        case .file(let path, let staged): ("diff", ["path": path, "staged": staged])
        case .commit(let sha, _): ("commit_diff", ["sha": sha])
        case .pull(let repo, let number, let head, _): ("pr_view", ["repo": repo, "number": number, "head": head])
        }
    }

    func source(root: String, branch: String, reply: HelixObject) -> HelixDiffSource {
        let suffix = branch.isEmpty ? "" : " on " + branch
        return switch self {
        case .file(_, let staged):
            HelixDiffSource(root: root, label: (staged ? "Staged changes" : "Unstaged changes") + suffix, revision: reply.string("revision"))
        case .commit(let sha, _):
            HelixDiffSource(root: root, label: "Commit " + sha, revision: sha)
        case .pull(let repo, let number, let head, _):
            HelixDiffSource(root: root, label: "\(repo) #\(number) at \(head)", revision: head)
        }
    }
}

/// Only the open page reads from Git or GitHub. Keep the loaded pages while
/// opening a detail and pin Git log pagination to the first page's head.
@MainActor final class HelixGitListing: ObservableObject {
    struct Key: Equatable {
        let page: HelixGitPage
        let branch: String
        let refresh: Int
    }

    struct Entry: Identifiable {
        let target: HelixGitTarget
        let author: String
        let detail: String
        var id: String {
            switch target {
            case .commit(let sha, _): sha
            case .pull(let repo, let number, _, _): "\(repo)#\(number)"
            case .file(let path, _): path
            }
        }
    }

    @Published private(set) var entries: [Entry] = []
    @Published private(set) var loading = false
    @Published private(set) var more = false
    @Published private(set) var error: String?
    private(set) var page = HelixGitPage.files
    private var generation = 0
    private var cursor = ""
    private var offset = 0

    func open(_ next: HelixGitPage, model: HelixGitModel) async {
        generation += 1
        page = next
        entries = []
        loading = false
        more = false
        error = nil
        switch next {
        case .files: return
        case .history: await fetch(model, replacing: true)
        case .pulls:
            async let current: Void = model.refreshHub()
            await fetch(model, replacing: true)
            await current
        }
    }

    func fetch(_ model: HelixGitModel, replacing: Bool = false) async {
        guard page != .files, replacing || (!loading && more), !Task.isCancelled else { return }
        generation += 1
        let asked = generation
        loading = true
        error = nil
        defer { if asked == generation { loading = false } }
        var args: HelixObject = ["offset": replacing ? 0 : offset]
        if page == .history, !replacing { args["head"] = cursor }
        do {
            let result = try await model.ask(page == .history ? "history" : "pr_list", args)
            guard asked == generation, !Task.isCancelled else { return }
            let rows: [HelixObject]
            if page == .pulls {
                guard result.flag("installed") else {
                    error = "Install GitHub CLI (gh) and sign in to view pull requests."
                    return
                }
                guard result.string("error").isEmpty else { error = result.string("error"); return }
                guard replacing || cursor == result.string("repo") else {
                    error = "The repository changed. Refresh Pull Requests."
                    return
                }
                cursor = result.string("repo")
                rows = result.rows("prs")
            } else {
                cursor = result.string("head")
                rows = result.rows("commits")
            }
            offset = (replacing ? 0 : offset) + rows.count
            var batch = replacing ? [] : entries
            var seen = Set(batch.map(\.id))
            for item in rows {
                let target: HelixGitTarget, detail: String
                if page == .history {
                    target = .commit(sha: item.string("sha"), subject: item.string("subject"))
                    detail = HelixFormat.date(item.number("time"))
                } else {
                    target = .pull(repo: cursor, number: item.number("number"),
                                   head: item.string("head"), title: item.string("title"))
                    detail = (item.flag("draft") ? "Draft · " : "") + item.string("branch") + " → " + item.string("base")
                }
                let entry = Entry(target: target, author: item.string("author"), detail: detail)
                if seen.insert(entry.id).inserted { batch.append(entry) }
            }
            entries = batch
            more = result.flag("more")
        } catch {
            if asked == generation && !Task.isCancelled { self.error = error.localizedDescription }
        }
    }
}

@MainActor struct HelixGitEntries: View {
    let model: HelixGitModel
    @ObservedObject var list: HelixGitListing
    let select: (HelixGitTarget) -> Void
    @Environment(\.helixType) private var type

    var body: some View {
        ForEach(list.entries) { entry in
            let details = [entry.author, entry.detail].filter { !$0.isEmpty }.joined(separator: " · ")
            Button { select(entry.target) } label: {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: entry.target.label).font(type.medium(13)).lineLimit(3)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: details)
                            .font(type.regular(11.5)).foregroundStyle(Color.helixMuted)
                            .lineLimit(2).truncationMode(.middle)
                    }
                    Spacer(minLength: 0)
                    HelixGlyph(.chevr, size: 13).foregroundStyle(Color.helixMuted)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).help(entry.target.label)
            .accessibilityIdentifier("helix.git.entry.\(entry.id)")
            .accessibilityLabel(Text(verbatim: entry.target.label))
            .accessibilityValue(Text(verbatim: details))
            .accessibilityHint("Shows the changed files and their diffs.")
        }
        if let error = list.error {
            Text(verbatim: error).font(.callout).foregroundStyle(Color.helixBad).textSelection(.enabled)
        } else if list.loading {
            ProgressView()
                .helixStatus("git.entries.progress", list.page == .history ? "Loading commit history" : "Loading pull requests")
                .controlSize(.small).frame(maxWidth: .infinity)
        } else if list.entries.isEmpty {
            Text(list.page == .history ? "No commits yet." : "No open pull requests.")
                .font(.callout).foregroundStyle(Color.helixMuted)
        }
        if list.more {
            Button(list.page == .history ? "Older Commits" : "More Pull Requests") {
                Task { await list.fetch(model) }
            }
            .buttonStyle(.helixSoft).disabled(list.loading)
            .accessibilityIdentifier("helix.git.entries.more")
        }
    }
}
