import AppKit
import SwiftUI

/// Review of a project's working copy. The service owns the diff; this view
/// only lists it and asks the service to apply, discard or refresh.
@MainActor final class HelixChangesModel: ObservableObject {
    struct File: Identifiable {
        let path: String
        let status: String
        let conflict: Bool
        let runsCode: Bool
        let applicable: Bool
        let diff: String?
        let note: String?
        let digest: String
        var id: String { path }
    }

    @Published var loading = false
    @Published var loaded = false
    @Published var copy = false
    @Published var original = ""
    /// The file under review may exist only in Helix's working copy.
    @Published private(set) var workspace: String?
    var reviewRoot: String { worktree?.path ?? workspace ?? folder }
    @Published var files: [File] = []
    @Published var truncated = false
    @Published var checked: Set<String> = []
    @Published var selection: String?
    @Published var message: String?
    @Published var error: String?
    @Published var skipped: [(path: String, reason: String)] = []

    private let session: HelixSession
    private let scope: HelixDiffScope
    var project: String { scope.project }
    var folder: String { scope.folder }
    var worktree: HelixWorktree? { scope.worktree }
    private var target: HelixObject { scope.request }

    init(session: HelixSession, project: String, folder: String) {
        self.session = session
        self.scope = HelixDiffScope(session, project: project, folder: folder)
    }

    func refresh() async {
        loading = true
        defer { loading = false }
        do {
            let value = try await session.transport.send("project.changes", target)
            guard let result = value as? HelixObject else { return }
            guard (result["worktree"] as? HelixObject)?.recordID == worktree?.id else {
                throw CocoaError(.coderReadCorrupt)
            }
            copy = result.flag("copy")
            original = result.string("original")
            workspace = result["workspace"] as? String
            truncated = result.flag("truncated")
            let old = files
            files = result.rows("files").map {
                File(path: $0.string("path"), status: $0.string("status"), conflict: $0.flag("conflict"),
                     runsCode: $0.flag("runs_code"), applicable: $0.flag("applicable"),
                     diff: $0["diff"] as? String, note: $0["note"] as? String, digest: $0.string("digest"))
            }
            let known = Set(files.map(\.path))
            // Nothing starts checked. A check survives a refresh only while the
            // file still has the digest the owner saw when checking it.
            let previous = Dictionary(uniqueKeysWithValues: old.map { ($0.path, $0.digest) })
            checked = Set(files.filter { $0.applicable && checked.contains($0.path) && previous[$0.path] == $0.digest }.map(\.path))
            if let selection, !known.contains(selection) { self.selection = nil }
            if selection == nil { selection = files.first?.path }
            loaded = true
            error = nil
            if let worktree {
                NotificationCenter.default.post(name: .helixWorktreeChanged, object: worktree.id)
            }
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// Sends the digest received with the diff on screen, so the service applies
    /// exactly the version that was reviewed.
    func apply() async {
        guard copy, worktree == nil else { return }
        let chosen = files.filter { checked.contains($0.path) }
        guard !chosen.isEmpty else { return }
        loading = true
        message = nil
        let payload: [HelixObject] = chosen.map { ["path": $0.path, "digest": $0.digest] }
        do {
            let value = try await session.transport.send("project.apply", target.merging(["files": payload]) { _, value in value })
            let result = value as? HelixObject ?? [:]
            let applied = result.strings("applied")
            skipped = result.rows("skipped").map { ($0.string("path"), $0.string("reason")) }
            message = applied.isEmpty ? nil : "Applied \(applied.count) \(applied.count == 1 ? "file" : "files") to the original folder."
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        loading = false
        await refresh()
    }

    func discard() async {
        guard copy, worktree == nil else { return }
        loading = true
        do {
            _ = try await session.transport.send("project.discard", target)
            skipped = []
            message = "Working copy replaced with a fresh copy of the original."
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        loading = false
        await refresh()
    }

    /// Drops one file's changes from the working copy, only if it still is the
    /// version on screen.
    func discard(_ file: File) async {
        guard copy, worktree == nil else { return }
        loading = true
        message = nil
        var failed: String?
        do {
            let payload: [HelixObject] = [["path": file.path, "digest": file.digest]]
            let value = try await session.transport.send("project.discard", target.merging(["files": payload]) { _, value in value })
            let result = value as? HelixObject ?? [:]
            let discarded = result.strings("discarded")
            skipped = result.rows("skipped").map { ($0.string("path"), $0.string("reason")) }
            message = discarded.isEmpty ? nil : "Discarded changes to \(discarded.joined(separator: ", "))."
        } catch {
            failed = error.localizedDescription
        }
        loading = false
        await refresh()
        if let failed { error = failed }
    }
}

@MainActor struct HelixChangesPanel: View {
    @ObservedObject var session: HelixSession
    let project: String
    var run: String?
    var path: String?
    @State private var selection = ""

    var body: some View {
        if project.isEmpty, session.standalone {
            let folder = session.workspaceRoots.first ?? ""
            let scope = HelixDiffScope(session, project: project, folder: folder)
            VStack(spacing: 0) {
                HelixTaskChanges(session: session, turns: edits(in: folder), run: run, path: path)
                HelixDiffNoteBar(session: session)
            }
            .environmentObject(session.reviewNotes(scope))
            .id(scope)
        } else if let record = session.projects.first(where: { $0.recordID == project }) {
            let paths = record.folderPaths
            let folder = paths.contains(selection) ? selection : record.string("path")
            let scope = HelixDiffScope(session, project: project, folder: folder)
            let primary = folder == record.string("path")
            // Links are always external and have the project's trust setting.
            let copy = scope.worktree == nil && (primary ? record.flag("copy") : !record.flag("trusted"))
            // A task is rooted in the active project folder, which can be a
            // subdirectory of the checkout used by Git and branch review.
            let turns = primary && scope.thread != nil ? edits(in: session.workspaceRoots.first ?? folder) : []
            VStack(spacing: 0) {
                if paths.count > 1 {
                    Picker("Folder", selection: Binding(get: { folder }, set: { selection = $0 })) {
                        ForEach(paths, id: \.self) { path in
                            Text(verbatim: path == record.string("path") && session.project?.recordID == project
                                 ? session.worktree?.cwd ?? path : path).tag(path)
                        }
                    }
                    .lineLimit(1).truncationMode(.middle)
                    .padding(.horizontal, 12).padding(.top, 8)
                }
                HelixChangesTabs(session: session, scope: scope, copy: copy,
                                 git: HelixGitModel.of(session, project: project, folder: folder),
                                 turns: turns, run: primary ? run : nil, path: path).id(copy)
                HelixDiffNoteBar(session: session)
            }
            .environmentObject(session.reviewNotes(scope))
            .id(scope)
        }
    }

    /// A chat can change projects. Only an explicit card can open an older
    /// checkout. The card, its diff and its undo stay bound to that run.
    private func edits(in root: String) -> [HelixTurnEdits] {
        session.runs.reversed().compactMap { row in
            guard row.string("cwd") == root || row.recordID == run else { return nil }
            return HelixTurnEdits(row)
        }
    }
}

@MainActor private struct HelixChangesTabs: View {
    @ObservedObject var session: HelixSession
    let scope: HelixDiffScope
    let copy: Bool
    @ObservedObject var git: HelixGitModel
    let turns: [HelixTurnEdits]
    let run: String?
    let path: String?
    @AppStorage("HelixChangesView") private var preferred = "review"
    @State private var choice: String?

    var body: some View {
        let review = copy || scope.worktree != nil
        let repo = git.state?.flag("repo") != false
        let task = run != nil || !turns.isEmpty || !review && !repo
        let items: [(String, String, HelixIcon?)] = [
            review ? ("review", "Review", nil) : nil,
            task ? ("task", "Task", nil) : nil,
            repo ? ("git", "Git", nil) : nil
        ].compactMap { $0 }
        // Card navigation and in-place projects never change the copy preference.
        let wanted = choice ?? (run != nil ? "task" : copy ? preferred : "git")
        let selected = items.contains { $0.0 == wanted } ? wanted : items[0].0
        VStack(spacing: 0) {
            if items.count > 1 {
                HelixSegments(id: "changes.tab", label: "Changes tabs", items: items, selection: Binding(get: { selected }, set: {
                    choice = $0
                    if copy, $0 != "task" { preferred = $0 }
                }), fill: true)
                .padding(.horizontal, 12).padding(.vertical, 8)
            }
            switch selected {
            case "git":
                HelixGitPanel(session: session, model: git, copy: copy)
            case "review":
                HelixFolderChanges(session: session, project: scope.project, folder: scope.folder)
            default:
                if scope.thread == nil {
                    HelixEmptyPage("Open a project chat", icon: "bubble.left",
                                   detail: "Choose a chat in this project to see the files its tasks edited.")
                } else if scope.folder != session.project?.string("path") {
                    HelixEmptyPage("No Git repository", icon: "folder",
                                   detail: "Task snapshots cover the primary project folder. Choose it in the folder menu to review those edits.")
                } else {
                    HelixTaskChanges(session: session, turns: turns, run: run, path: path)
                }
            }
        }
        .task {
            if selected != "review" { await git.refresh() }
        }
        .onChange(of: selected) {
            if selected == "git" { Task { await git.refresh() } }
        }
        // A task or another app can also turn a plain folder into a repository.
        .onChange(of: session.active == nil) {
            if selected != "review" { Task { await git.refresh() } }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if selected != "review" { Task { await git.refresh() } }
        }
        .onReceive(NotificationCenter.default.publisher(for: .helixTurnFilesChanged)) { _ in
            if selected == "git" { Task { await git.refresh() } }
        }
    }
}

@MainActor private struct HelixFolderChanges: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @StateObject private var model: HelixChangesModel
    @State private var confirmDiscard = false
    @State private var discarding: HelixChangesModel.File?

    init(session: HelixSession, project: String, folder: String) {
        self.session = session
        _model = StateObject(wrappedValue: HelixChangesModel(session: session, project: project, folder: folder))
    }

    private var projectRecord: HelixObject? { session.projects.first { $0.recordID == model.project } }
    private var snapshotCopy: Bool { projectRecord?.flag("copy") == true }
    private var snapshotTrusted: Bool { projectRecord?.flag("trusted") == true }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let error = model.error {
                Text(error).foregroundStyle(Color.helixBad).font(.callout).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                Divider()
            }
            content
        }
        .task(id: model.project) { await model.refresh() }
        // A trust change or a new copy alters what is reviewable; follow the snapshot.
        .onChange(of: snapshotCopy) { Task { await model.refresh() } }
        .onChange(of: snapshotTrusted) { Task { await model.refresh() } }
        .onChange(of: session.active == nil) { _, idle in
            if idle { Task { await model.refresh() } }
        }
        .onReceive(NotificationCenter.default.publisher(for: .helixTurnFilesChanged)) { note in
            if note.object as? String == (model.worktree?.cwd ?? model.reviewRoot) {
                Task { await model.refresh() }
            }
        }
        .confirmationDialog("Discard all changes?", isPresented: $confirmDiscard, titleVisibility: .visible) {
            Button("Discard All", role: .destructive) { Task { await model.discard() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The working copy is replaced with a fresh copy of the original folder. Every change in it is lost. The original folder is not touched.")
        }
        .confirmationDialog("Discard changes to this file?", isPresented: Binding(
            get: { discarding != nil }, set: { if !$0 { discarding = nil } }
        ), titleVisibility: .visible, presenting: discarding) { file in
            Button("Discard", role: .destructive) { Task { await model.discard(file) } }
            Button("Cancel", role: .cancel) {}
        } message: { file in
            Text(verbatim: "\(file.path) returns to the version the working copy was made from. Its changes here are lost. The original folder is not touched.")
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                if let tree = model.worktree {
                    Text(verbatim: "\(tree.branch) · Since \(tree.base)").font(.callout.weight(.medium))
                        .lineLimit(1).truncationMode(.middle)
                } else {
                    Text(projectRecord?.string("name") ?? "Project").font(.callout.weight(.medium)).lineLimit(1)
                }
                if !model.original.isEmpty {
                    Text(verbatim: model.original).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(model.original)
                }
            }
            Spacer(minLength: 0)
            if model.loading {
                ProgressView().helixStatus("changes.refreshing", "Checking for changes").controlSize(.small)
            }
            Button("Review…") {
                let main = projectRecord?.string("path") == model.folder
                session.startReview(project: model.project, folder: main ? nil : model.folder)
            }
            .buttonStyle(.helixSoft).disabled(!session.connected)
            .help("Have a new agent look for defects in the changes")
            .accessibilityIdentifier("helix.changes.review")
            HelixIconButton("arrow.clockwise", "Refresh", id: "changes.refresh",
                            hint: "Checks the working copy for new changes.",
                            size: 25) { Task { await model.refresh() } }
                .disabled(model.loading || !session.connected)
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    @ViewBuilder private var content: some View {
        if !model.loaded {
            if model.error == nil {
                ProgressView().helixStatus("changes.loading", "Loading changes").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            else { Spacer() }
        } else if !model.copy && model.worktree == nil {
            HelixEmptyPage("No working copy", icon: "folder")
        } else if model.files.isEmpty {
            VStack(spacing: 10) {
                HelixEmptyPage("No changes", icon: "checkmark.circle")
                notices
            }
            .padding(.bottom, 12)
        } else {
            VStack(spacing: 0) {
                list
                Divider()
                diff
                if model.worktree == nil {
                    Divider()
                    footer
                } else if model.truncated {
                    Text("Some files aren’t shown. Open Git for the staged and unstaged lists.")
                        .font(.caption).foregroundStyle(Color.helixMuted).padding(10)
                }
            }
        }
    }

    private var list: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(model.files) { file in row(file) }
            }
            .padding(.vertical, 4)
        }
        .frame(maxHeight: 210)
    }

    private func row(_ file: HelixChangesModel.File) -> some View {
        let selected = model.selection == file.path
        let canOpen = model.worktree == nil || file.status != "deleted"
        return HStack(alignment: .top, spacing: 8) {
            if model.worktree == nil {
                Toggle("Apply \(file.path)", isOn: Binding(
                    get: { model.checked.contains(file.path) },
                    set: { if $0 { model.checked.insert(file.path) } else { model.checked.remove(file.path) } }
                ))
                .toggleStyle(.checkbox).labelsHidden().disabled(!file.applicable).padding(.top, 1)
                .accessibilityIdentifier("helix.changes.include.\(file.path)")
                .accessibilityHint("Include this file when you apply changes.")
            }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(verbatim: file.path).font(type.code(12)).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                    badge(file.status)
                }
                if file.conflict {
                    warning(model.worktree == nil ? "Changed in the original since the copy was made" : "Unresolved Git conflict",
                            "exclamationmark.arrow.triangle.2.circlepath")
                }
                if file.runsCode {
                    warning("This file can run code, e.g. git hooks, build scripts, .envrc — review carefully", "exclamationmark.triangle.fill")
                }
                if !file.applicable, let note = file.note, !note.isEmpty { warning(note, "info.circle") }
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 5)
        .background(selected ? Color.helixTint : .clear)
        .contentShape(Rectangle())
        .focusable()
        .onKeyPress(.return) {
            model.selection = file.path
            return .handled
        }
        .onTapGesture(count: 2) { if canOpen { open(file) } }
        .onTapGesture { model.selection = file.path }
        .contextMenu {
            if canOpen { Button("Open in Panel") { open(file) } }
            if model.worktree == nil {
                Divider()
                Button("Discard…", role: .destructive) { discarding = file }
                    .disabled(model.loading || !session.connected)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.changes.file." + file.path)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: "Show diff") { model.selection = file.path }
        .accessibilityActions {
            if canOpen { Button("Open in Panel") { open(file) } }
        }
    }

    private func open(_ file: HelixChangesModel.File) {
        let root = file.status == "deleted" && model.worktree == nil ? model.folder : model.reviewRoot
        let path = (root as NSString).appendingPathComponent(file.path)
        HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path))
    }

    private func badge(_ status: String) -> some View {
        let title: String
        switch status {
        case "added": title = "Added"
        case "modified": title = "Modified"
        case "deleted": title = "Deleted"
        case "mode": title = "Mode"
        case "symlink": title = "Symlink"
        case "binary": title = "Binary"
        default: title = status.capitalized
        }
        return Text(title).font(.caption2.weight(.medium)).foregroundStyle(Color.helixChipText)
            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.helixChip, in: Capsule())
    }

    private func warning(_ text: String, _ symbol: String) -> some View {
        Label { Text(text).fixedSize(horizontal: false, vertical: true) } icon: { Image(systemName: symbol).accessibilityHidden(true) }
            .font(.caption).foregroundStyle(Color.helixAmber)
    }

    @ViewBuilder private var diff: some View {
        if let file = model.files.first(where: { $0.path == model.selection }) {
            HStack {
                Text(verbatim: file.path).font(type.code(11)).foregroundStyle(.secondary)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 8)
                if model.worktree == nil {
                    Button("Discard…") { discarding = file }
                        .buttonStyle(.helixSoft)
                        .disabled(model.loading || !session.connected)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 4)
            if let text = file.diff, !text.isEmpty {
                let source = HelixDiffSource(root: model.reviewRoot, label: model.worktree?.branch ?? "Working copy", revision: file.digest)
                HelixWorkingDiff(session: session, source: source, path: file.path) { text }
                    .id([file.path, file.digest])
            } else {
                Text(file.note ?? "No text diff for this file.").font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center).padding(12)
            }
        } else {
            Spacer()
        }
    }

    @ViewBuilder private var notices: some View {
        if let message = model.message { Text(message).font(.callout).foregroundStyle(.secondary).padding(.horizontal, 12) }
        if !model.skipped.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                Text("Skipped").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                ForEach(Array(model.skipped.enumerated()), id: \.offset) { _, item in
                    Text(verbatim: "\(item.path): \(item.reason)").font(.caption).foregroundStyle(Color.helixAmber)
                        .textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12)
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            notices
            if model.truncated {
                Text("The list is truncated. Apply these files, then refresh to see the rest.")
                    .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 12)
            }
            HStack {
                Button("Discard All…", role: .destructive) { confirmDiscard = true }
                Spacer()
                Button("Apply Selected") { Task { await model.apply() } }
                    .buttonStyle(.helixPrimary)
                    .disabled(model.checked.isEmpty)
            }
            .disabled(model.loading || !session.connected)
            .padding(.horizontal, 12)
        }
        .padding(.vertical, 10)
    }
}

/// Recorded task patches and reviewed working copies share the same reader.
/// Git represents some type changes as separate delete and create patches.
@MainActor struct HelixWorkingDiff: View {
    let session: HelixSession
    let source: HelixDiffSource
    let path: String
    var from = ""
    let read: () async throws -> String
    @State private var patch: HelixPatch?
    @State private var part = 0
    @State private var error: String?
    @State private var retry = 0

    var body: some View {
        VStack(spacing: 0) {
            if let patch {
                if patch.files.count > 1 {
                    Picker("Patch", selection: $part) {
                        ForEach(patch.files.indices, id: \.self) { i in
                            Text("Part \(i + 1)").tag(i)
                        }
                    }
                    .padding(8)
                }
                if patch.files.indices.contains(part) {
                    HelixDiffView(session: session, source: source, file: patch.files[part]).id(part)
                } else {
                    HelixEmptyPage("No text diff for this file", icon: "doc")
                }
            } else if let error {
                Text(verbatim: error).foregroundStyle(Color.helixBad).textSelection(.enabled).padding(12)
                Button("Retry") { retry += 1 }.buttonStyle(.helixSoft)
            } else {
                ProgressView().helixStatus("changes.diff", "Loading the diff").controlSize(.small)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: retry) {
            error = nil
            do {
                let text = try await read()
                try Task.checkCancellation()
                let count = text.components(separatedBy: "\ndiff --git ").count
                let files = Array(repeating: HelixPatch.Path(name: path, from: from), count: count)
                let result = try await HelixPatch.read(text, paths: files)
                if !Task.isCancelled { patch = result }
            } catch {
                if !Task.isCancelled { self.error = error.localizedDescription }
            }
        }
    }
}
