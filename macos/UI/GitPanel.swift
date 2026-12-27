import AppKit
import SwiftUI

/// Git in a project folder: files, commit, push and the pull request. The
/// service runs the owner's `git` and `gh`; this view only asks it to.
@MainActor final class HelixGitModel: ObservableObject {
    /// A commit started in one checkout must never follow a switch to another.
    /// Keep unsent text and in-flight actions when the panel closes.
    private static var models: [HelixDiffScope: HelixGitModel] = [:]
    #if HELIX_UI_TESTING
    static weak var shown: HelixGitModel?
    #endif

    static func of(_ session: HelixSession, project: String, folder: String) -> HelixGitModel {
        let key = HelixDiffScope(session, project: project, folder: folder)
        if models[key] == nil {
            models = models.filter { _, model in
                model.busy != nil || !model.message.isEmpty || !model.requests.isEmpty
            }
        }
        let model = models[key] ?? HelixGitModel(session: session, scope: key)
        models[key] = model
        #if HELIX_UI_TESTING
        shown = model
        #endif
        return model
    }

    /// A pull request being written.
    struct Request: Equatable {
        var title = ""
        var details = ""
        var base = ""
        var draft = false
        var open = false
    }

    @Published var state: HelixObject?
    @Published var hub: HelixObject?
    @Published var busy: String?
    @Published var readingHub = false
    @Published private var requests: [String: Request] = [:]
    @Published var error: String?
    @Published var notice: String?
    @Published var message = ""

    private let scope: HelixDiffScope
    var project: String { scope.project }
    var folder: String { scope.folder }
    var worktree: HelixWorktree? { scope.worktree }
    private let session: HelixSession
    private var turn = 0
    private var hubTurn = 0

    private init(session: HelixSession, scope: HelixDiffScope) {
        self.session = session
        self.scope = scope
    }

    /// Kept by branch, so a checkout never mixes two pull requests.
    var request: Request {
        get { requests[branch] ?? Request() }
        set { requests[branch] = newValue }
    }

    var root: String { state?.string("root") ?? worktree?.path ?? folder }
    var branch: String { state?.string("branch") ?? "" }
    var staged: [HelixObject] { state?.rows("staged") ?? [] }
    var unstaged: [HelixObject] { state?.rows("unstaged") ?? [] }
    var push: HelixObject? { state?["push"] as? HelixObject }
    var pull: HelixObject? { hub?["pr"] as? HelixObject }
    var canCommit: Bool {
        busy == nil && !staged.isEmpty && !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    func ask(_ op: String, _ args: HelixObject = [:]) async throws -> HelixObject {
        let target = args.merging(scope.request) { _, binding in binding }
        return try await session.transport.send("git." + op, target) as? HelixObject ?? [:]
    }

    /// Reads the folder. An answer that a newer read or action has overtaken is dropped.
    func refresh() async {
        guard busy == nil else { return }
        turn += 1
        let asked = turn
        do {
            let next = try await ask("status")
            guard asked == turn else { return }
            show(next)
        } catch {
            guard asked == turn else { return }
            self.error = error.localizedDescription
        }
    }

    private func show(_ next: HelixObject) {
        // A late PR must not follow the user across branches or remotes.
        if next.string("branch") != branch || next.object("push").strings("urls") != (push?.strings("urls") ?? []) {
            hubTurn += 1
            hub = nil
            readingHub = false
        }
        state = next
        if let worktree {
            NotificationCenter.default.post(name: .helixWorktreeChanged, object: worktree.id)
        }
    }

    #if HELIX_UI_TESTING
    /// An explicit smoke-script request for the current pull request.
    func refreshAll() async {
        error = nil
        notice = nil
        await refresh()
        await refreshHub()
    }
    #endif

    func refreshHub() async {
        guard state?.flag("repo") == true, push != nil else { return }
        // Only the latest question counts: an older answer may predate a push.
        hubTurn += 1
        let asked = hubTurn, on = branch
        readingHub = true
        let next: HelixObject
        do { next = try await ask("pr") } catch { next = ["installed": true, "error": error.localizedDescription] }
        guard asked == hubTurn else { return }
        readingHub = false
        if !Task.isCancelled, on == branch { hub = next }
    }

    @discardableResult
    private func act(_ op: String, _ args: HelixObject) async -> HelixObject? {
        guard busy == nil else { return nil }
        busy = op
        turn += 1
        error = nil
        notice = nil
        do {
            let result = try await ask(op, args)
            busy = nil
            return result
        } catch {
            busy = nil
            // Show the files as they are now next to the reason.
            await refresh()
            self.error = error.localizedDescription
            return nil
        }
    }

    func stage(_ add: Bool, _ files: [HelixObject]?) async {
        let args: HelixObject
        if let files {
            args = ["paths": HelixPatchEdit.filePaths(files)]
        } else {
            args = ["all": true]
        }
        if let next = await act(add ? "stage" : "unstage", args) { show(next) }
    }

    func edit(_ edit: HelixPatchEdit, path: String, revision: String, staged: Bool) async -> Bool {
        guard let (op, args) = edit.request(path: path, revision: revision, staged: staged),
              let next = await act(op, args) else { return false }
        show(next)
        return true
    }

    func commit() async {
        guard canCommit, let state else { return }
        let sent = message
        if let next = await act("commit", ["message": sent, "index": state.string("index")]) {
            show(next)
            if message == sent { message = "" }
            notice = "Committed: \(next.string("subject"))"
        }
    }

    func pushBranch() async {
        guard let state, let push else { return }
        let args: HelixObject = ["branch": branch, "head": state.string("head"),
                                 "remote": push.string("remote"), "urls": push.strings("urls")]
        if let next = await act("push", args) {
            show(next)
            notice = "Pushed to \(push.string("remote"))/\(branch)."
            hub = nil
        }
    }

    func compose() {
        var next = request
        if next.title.isEmpty { next.title = state?.string("subject") ?? "" }
        if next.base.isEmpty { next.base = worktree?.prBase ?? hub?.object("repo").string("default") ?? "" }
        next.open = true
        request = next
    }

    func create() async {
        guard let hub else { return }
        let sent = request, on = branch
        let args: HelixObject = ["title": sent.title, "body": sent.details, "base": sent.base, "draft": sent.draft,
                                 "head": hub.string("head"), "repo": hub.object("repo").string("id")]
        if await act("pr_create", args) != nil {
            if requests[on] == sent { requests[on] = nil }
            notice = "Pull request opened."
            await refreshHub()
        } else {
            // The answer can be lost after GitHub made it. Look before a retry.
            await refreshHub()
        }
    }

    /// Changes may have been opened from another project's sidebar menu.
    /// Keep the quote in the reviewed project, in an unsent draft.
    private func addToDraft(_ place: HelixContext) async {
        guard session.connected, scope == HelixDiffScope(session, project: project, folder: folder) else { return }
        if session.threadID == nil || session.project?.recordID != project {
            session.newChat(in: project)
        }
        guard session.project?.recordID == project, session.threadID != nil, session.current,
              !session.otherAccount else {
            error = "Open a chat in this project with the connected account to add this quote."
            return
        }
        await session.ask(place, image: nil)
    }

    /// Other people's words go as a quote, never as the owner's comment.
    func send(comment: HelixObject) async {
        let author = comment.string("author", "Someone")
        var quote = "\(author) in a review: \(comment.string("body"))"
        if quote.count > HelixContext.quoteLimit {
            let rest = "\n… (cut, the rest is at \(link(comment)))"
            quote = String(quote.prefix(HelixContext.quoteLimit - rest.count)) + rest
        }
        let path = comment.string("path")
        let line = comment.number("line")
        let place = path.isEmpty
            ? HelixContext(url: link(comment), title: "Pull request #\(pull?.number("number") ?? 0)", at: "", quote: quote)
            : HelixContext(path: (root as NSString).appendingPathComponent(path), title: (path as NSString).lastPathComponent,
                           at: line > 0 ? "line=\(line)" : "", quote: quote)
        await addToDraft(place)
    }

    func send(check: HelixObject) async {
        let name = check.string("name")
        await addToDraft(HelixContext(url: link(check), title: "Check \(name)", at: "",
            quote: "The check \(name) failed on pull request #\(pull?.number("number") ?? 0), branch \(branch)."))
    }

    private func link(_ item: HelixObject) -> String {
        item.string("url").isEmpty ? pull?.string("url") ?? "" : item.string("url")
    }
}

@MainActor struct HelixGitPanel: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var model: HelixGitModel
    let copy: Bool
    @Environment(\.helixType) private var type
    @State private var page = HelixGitPage.files
    @State private var detail: HelixGitTarget?
    @State private var refresh = 0
    @StateObject private var listing = HelixGitListing()

    var body: some View {
        content
            .onChange(of: page) { detail = nil }
            .onChange(of: model.branch) { detail = nil }
    }

    @ViewBuilder private var content: some View {
        if let state = model.state {
            if !state.flag("repo") {
                HelixEmptyPage("Not a Git repository", icon: "folder", detail: model.folder)
            } else {
                VStack(spacing: 0) {
                    header(state)
                    Divider()
                    HelixSegments(id: "git.page", label: "Git views", items: HelixGitPage.allCases.map { ($0, $0.rawValue, nil) }, selection: $page)
                        .padding(.horizontal, 10).padding(.vertical, 6)
                    if let error = model.error {
                        let message = Text(verbatim: error).font(.callout).foregroundStyle(Color.helixBad)
                            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        ViewThatFits(in: .vertical) {
                            message
                            ScrollView { message }
                        }
                        .frame(maxHeight: 84).padding(8)
                    } else if let notice = model.notice {
                        Text(verbatim: notice).font(.callout).foregroundStyle(Color.helixMuted).padding(8)
                    }
                    if let detail {
                        HelixGitPreview(session: session, model: model, target: detail, refresh: refresh) {
                            if self.detail == detail { self.detail = nil }
                        }
                        .id(detail)
                    } else {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 14) {
                                if page == .files {
                                    if copy {
                                        note("This is the original folder. Apply changes from the working copy in Review first.")
                                    }
                                    files("Staged", model.staged, count: state.number("staged_count"), staged: true)
                                    files("Not staged", model.unstaged, count: state.number("unstaged_count"), staged: false)
                                    commit
                                    Divider()
                                    push(state)
                                } else {
                                    if page == .pulls, model.push != nil {
                                        pullRequest
                                        Divider()
                                        heading("Open pull requests")
                                    }
                                    HelixGitEntries(model: model, list: listing) { detail = $0 }
                                }
                            }
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .id(page)
                    }
                }
                .task(id: HelixGitListing.Key(page: page, branch: model.branch, refresh: refresh)) {
                    await listing.open(page, model: model)
                }
            }
        } else if let error = model.error {
            Text(verbatim: error).font(.callout).foregroundStyle(Color.helixBad).textSelection(.enabled)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).padding(12)
        } else {
            ProgressView().helixStatus("git.loading", "Loading Git status").controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func header(_ state: HelixObject) -> some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: model.branch.isEmpty ? "Detached at \(state.string("head").prefix(8))" : model.branch)
                    .font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                Text(verbatim: model.root).font(.caption).foregroundStyle(.secondary)
                    .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(model.root)
            }
            Spacer(minLength: 0)
            if !state.string("upstream").isEmpty {
                let ahead = state.number("ahead"), behind = state.number("behind"), gone = state["ahead"] is NSNull
                Text(verbatim: gone ? "Upstream gone" : "↑\(ahead) ↓\(behind)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    .help(gone ? "\(state.string("upstream")) no longer exists" : "\(ahead) ahead of and \(behind) behind \(state.string("upstream")), as of the last fetch")
                    .accessibilityIdentifier("helix.git.upstream")
                    .accessibilityLabel(gone ? "Upstream gone" : "\(ahead) ahead, \(behind) behind \(state.string("upstream"))")
            }
            if model.busy != nil || model.readingHub {
                ProgressView().helixStatus("git.progress", "Updating Git status").controlSize(.small)
            }
            if !copy {
                HelixIconButton("doc.text.magnifyingglass", "Review changes with Astra", id: "git.startReview",
                                hint: "Asks a new agent to review this folder’s changes.", size: 25) {
                    let main = session.projects.first { $0.recordID == model.project }?.string("path") == model.folder
                    session.startReview(project: model.project, folder: main ? nil : model.folder)
                }
                .disabled(!session.connected)
            }
            HelixIconButton("arrow.clockwise", "Refresh", id: "git.refresh",
                            hint: "Reads the latest status from Git.", size: 25) {
                Task {
                    model.error = nil
                    model.notice = nil
                    await model.refresh()
                    refresh += 1
                }
            }
            .disabled(model.busy != nil || !session.connected)
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    // MARK: Files

    private func heading(_ text: String) -> some View {
        Text(verbatim: text).font(.caption.weight(.medium)).foregroundStyle(.secondary)
    }

    private func files(_ title: String, _ list: [HelixObject], count: Int64, staged: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                heading(count > 0 ? "\(title) (\(count))" : title)
                Spacer(minLength: 8)
                if count > 0 {
                    Button(staged ? "Unstage All" : "Stage All") { Task { await model.stage(!staged, nil) } }
                        .buttonStyle(.helixSoft).disabled(locked)
                }
            }
            if list.isEmpty {
                Text(staged ? "Nothing to commit yet." : "No other changes.").font(.callout).foregroundStyle(.secondary)
            }
            LazyVStack(spacing: 0) {
                ForEach(Array(list.enumerated()), id: \.offset) { _, file in row(file, staged: staged) }
            }
            if count > Int64(list.count) {
                Text("\(count - Int64(list.count)) more files are not shown.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var locked: Bool { model.busy != nil || !session.connected }

    private func row(_ file: HelixObject, staged: Bool) -> some View {
        let path = file.string("path"), from = file.string("from"), status = file.string("status")
        return HStack(spacing: 6) {
            HStack(spacing: 6) {
                Text(verbatim: path).font(type.code(12)).lineLimit(1).truncationMode(.middle)
                    .help(from.isEmpty ? path : "\(from) → \(path)")
                Spacer(minLength: 0)
                if file.flag("binary") || file["added"] is NSNumber && file["removed"] is NSNumber {
                    HelixDiffStats(change: file)
                }
                Text(status.capitalized).font(.caption2.weight(.medium)).fixedSize()
                    .foregroundStyle(status == "conflict" ? Color.helixAmber : Color.helixChipText)
                    .padding(.horizontal, 6).padding(.vertical, 1).background(Color.helixChip, in: Capsule())
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { open(path) }
            .onTapGesture { detail = .file(path: path, staged: staged) }
            HelixIconButton("doc.text.magnifyingglass", "Review changes to " + path, id: "git.review.\(staged).\(path)",
                            hint: "Opens this file’s diff.", size: 22) {
                detail = .file(path: path, staged: staged)
            }
            HelixIconButton(staged ? "minus" : "plus", "\(staged ? "Unstage" : "Stage") \(path)", id: "git.stage.\(staged).\(path)",
                            hint: "Changes which edits are included in the next commit.", size: 22) {
                Task { await model.stage(!staged, [file]) }
            }
            .disabled(locked)
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
        .contextMenu {
            Button("Review Changes") { detail = .file(path: path, staged: staged) }
            Button("Open in Panel") { open(path) }.disabled(status == "deleted" || path.hasSuffix("/"))
        }
        .accessibilityElement(children: .contain)
    }

    private func open(_ path: String) {
        guard !path.hasSuffix("/") else { return }
        HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: (model.root as NSString).appendingPathComponent(path)))
    }

    // MARK: Commit and push

    private func field(_ label: String, _ text: Binding<String>, id: String, lines: ClosedRange<Int> = 1...1) -> some View {
        TextField(label, text: text, axis: lines.upperBound > 1 ? .vertical : .horizontal)
            .textFieldStyle(.plain).font(.callout).lineLimit(lines)
            .accessibilityLabel(Text(verbatim: label))
            .accessibilityIdentifier("helix.git." + id)
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(Color.helixCanvas, in: HelixShape(7, .continuous))
            .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
    }

    private var commit: some View {
        VStack(alignment: .trailing, spacing: 8) {
            field("Commit message", $model.message, id: "message", lines: 2...8)
            Button(model.busy == "commit" ? "Committing…" : "Commit") { Task { await model.commit() } }
                .buttonStyle(.helixPrimary).disabled(!model.canCommit || !session.connected)
                .accessibilityIdentifier("helix.git.commit")
                .accessibilityHint("Creates a local commit with the staged changes.")
        }
    }

    @ViewBuilder private func push(_ state: HelixObject) -> some View {
        if model.branch.isEmpty {
            note("Check out a branch to push.")
        } else if state.string("head").isEmpty {
            note("Make the first commit to push.")
        } else if let push = model.push {
            let published = push.flag("published"), ahead = push.number("ahead"), behind = push.number("behind")
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: "\(model.branch) → \(push.string("remote"))/\(model.branch)")
                            .font(.callout).lineLimit(2).truncationMode(.middle)
                        Text(verbatim: push.strings("urls").joined(separator: "\n")).font(.caption).foregroundStyle(.secondary)
                            .truncationMode(.middle).textSelection(.enabled)
                    }
                    Spacer(minLength: 8)
                    Button(model.busy == "push" ? "Pushing…" : published ? "Push" : "Publish Branch") {
                        Task { await model.pushBranch() }
                    }
                    .buttonStyle(.helixSoft).disabled(locked || (published && ahead == 0))
                    .accessibilityIdentifier("helix.git.push")
                    .accessibilityHint("Sends this branch to the remote repository.")
                }
                if published, behind > 0 {
                    note("The remote branch has \(behind) \(behind == 1 ? "commit" : "commits") that this one lacks. Bring them in before pushing.")
                } else if published {
                    note(ahead == 0 ? "Everything is pushed." : "\(ahead) \(ahead == 1 ? "commit" : "commits") to push.")
                }
            }
        } else if !state.string("elsewhere").isEmpty {
            note("This branch pushes to \(state.string("elsewhere")), which is not a named remote. Add it as a remote to push from here.")
        } else {
            note("Add a remote to push.")
        }
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text).font(.caption).foregroundStyle(.secondary)
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }

    // MARK: Pull request

    @ViewBuilder private var pullRequest: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let hub = model.hub {
                if !hub.flag("installed") {
                    heading("Pull request")
                    note("Install GitHub CLI (gh) and sign in to open pull requests and see checks and comments here.")
                } else if !hub.string("error").isEmpty {
                    heading("Pull request")
                    note("GitHub CLI: " + hub.string("error"))
                } else {
                    if let pull = model.pull { existing(pull, hub) }
                    if model.pull?.string("state") != "OPEN" { creation(hub) }
                }
            } else {
                heading("Pull request")
                note(model.readingHub ? "Asking GitHub…" : "Refresh to ask GitHub.")
            }
        }
    }

    @ViewBuilder private func creation(_ hub: HelixObject) -> some View {
        let repo = hub.object("repo"), head = hub.string("head")
        if model.request.open {
            VStack(alignment: .leading, spacing: 8) {
                heading("New pull request")
                field("Title", $model.request.title, id: "pull.title")
                field("Description", $model.request.details, id: "pull.description", lines: 3...10)
                field("Base branch", $model.request.base, id: "pull.base")
                Toggle("Draft", isOn: $model.request.draft).toggleStyle(.checkbox).font(.callout)
                    .accessibilityIdentifier("helix.git.pull.draft")
                Text(verbatim: "\(head) → \(repo.string("name")) \(model.request.base)").font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Cancel") { model.request.open = false }.buttonStyle(.helixSoft)
                        .accessibilityIdentifier("helix.git.pull.cancel")
                    Spacer()
                    Button(model.busy == "pr_create" ? "Creating…" : "Create Pull Request") {
                        Task {
                            await model.create()
                            if listing.page == .pulls { await listing.fetch(model, replacing: true) }
                        }
                    }
                    .buttonStyle(.helixPrimary)
                    .accessibilityIdentifier("helix.git.pull.create")
                    .accessibilityHint("Opens a pull request on GitHub.")
                    .disabled(locked || model.request.title.trimmingCharacters(in: .whitespaces).isEmpty
                              || model.request.base.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
        } else if head == repo.string("default") {
            note("Pull requests start from a branch other than \(head).")
        } else {
            HStack {
                note(model.push?.flag("published") == true ? "No open pull request in \(repo.string("name"))."
                     : "Publish the branch to open a pull request in \(repo.string("name")).")
                Spacer(minLength: 8)
                Button("New Pull Request…") { model.compose() }.buttonStyle(.helixSoft)
                    .accessibilityIdentifier("helix.git.pull.compose")
                    .accessibilityHint("Opens the form for a new pull request.")
                    .disabled(locked || model.push?.flag("published") != true)
            }
        }
    }

    @ViewBuilder private func existing(_ pull: HelixObject, _ hub: HelixObject) -> some View {
        let state = pull.string("state")
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(verbatim: "#\(pull.number("number")) \(pull.string("title"))").font(.callout.weight(.medium))
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                external(pull.string("url"), "Open pull request on GitHub", id: "pull")
            }
            note([state == "OPEN" && pull.flag("draft") ? "Draft" : state.capitalized,
                  "into \(hub.object("repo").string("name")) \(pull.string("base"))",
                  decision(pull.string("decision"))].filter { !$0.isEmpty }.joined(separator: ", "))
        }
        let checks = pull.rows("checks")
        VStack(alignment: .leading, spacing: 4) {
            heading(checks.isEmpty ? "No checks" : "Checks")
            ForEach(Array(checks.enumerated()), id: \.offset) { _, item in check(item) }
        }
        let comments = pull.rows("comments"), total = pull.number("comment_count")
        VStack(alignment: .leading, spacing: 8) {
            heading(comments.isEmpty ? "No open comments" : "Comments (\(total))")
            if !hub.string("note").isEmpty { note(hub.string("note")) }
            ForEach(Array(comments.enumerated()), id: \.offset) { _, item in comment(item) }
            if total > Int64(comments.count) { note("The rest are on GitHub.") }
        }
    }

    private func decision(_ value: String) -> String {
        switch value {
        case "APPROVED": "approved"
        case "CHANGES_REQUESTED": "changes requested"
        case "REVIEW_REQUIRED": "review required"
        default: ""
        }
    }

    @ViewBuilder private func external(_ address: String, _ label: String, id: String) -> some View {
        if let url = HelixFormat.webURL(address) {
            HelixIconButton("arrow.up.right", label, id: "git.open." + id,
                            hint: "Opens the link in the default browser.", size: 22) { NSWorkspace.shared.open(url) }
        }
    }

    private func check(_ item: HelixObject) -> some View {
        let state = item.string("state"), name = item.string("name")
        let id = "check." + item.string("workflow") + "." + name
        let look: (String, Color, String) = switch state {
        case "passed": ("checkmark.circle", .helixMuted, "Passed")
        case "failed": ("xmark.circle", .helixBad, "Failed")
        case "skipped": ("minus.circle", .helixMuted, "Skipped")
        default: ("clock", .helixAmber, "Pending")
        }
        return HStack(spacing: 6) {
            Image(systemName: look.0).foregroundStyle(look.1).accessibilityHidden(true)
            Text(verbatim: name).font(.callout).lineLimit(1).truncationMode(.middle)
                .accessibilityIdentifier("helix.git." + id)
                .accessibilityLabel(Text(verbatim: name))
                .accessibilityValue(Text(verbatim: look.2))
            Spacer(minLength: 0)
            if state == "failed" {
                Button("Send to Chat") { Task { await model.send(check: item) } }.buttonStyle(.helixSoft)
                    .accessibilityIdentifier("helix.git.quote." + id)
                    .accessibilityHint(Text(verbatim: "Adds the failure for \(name) to the draft."))
            }
            external(item.string("url"), "Open \(name)", id: id)
        }
    }

    private func comment(_ item: HelixObject) -> some View {
        let path = item.string("path"), line = item.number("line")
        let id = "comment." + (URL(string: item.string("url"))?.fragment ?? item.string("date"))
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(verbatim: item.string("author", "Someone")).font(.caption.weight(.medium))
                if !path.isEmpty {
                    Text(verbatim: line > 0 ? "\(path):\(line)" : path).font(type.code(11))
                        .foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
                if item.flag("outdated") { note("Outdated") }
                Spacer(minLength: 0)
            }
            Text(verbatim: item.string("body")).font(.callout).textSelection(.enabled)
                .lineLimit(12).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 4) {
                Button("Send to Chat") { Task { await model.send(comment: item) } }.buttonStyle(.helixSoft)
                    .accessibilityIdentifier("helix.git.quote." + id)
                    .accessibilityHint("Adds this comment to the draft.")
                external(item.string("url"), "Open comment on GitHub", id: id)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.helixTint, in: HelixShape(9, .continuous))
    }
}
