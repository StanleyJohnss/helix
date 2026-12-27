import AppKit
import SwiftUI

/// Creating a checkout is an explicit action on a draft. The project also
/// lists retained checkouts after their original chats have been deleted.
@MainActor struct HelixWorktreePanel: View {
    @ObservedObject var session: HelixSession
    let project: HelixObject
    let draft: String?
    @State private var items: [HelixWorktree.Status] = []
    @State private var branches: [String] = []
    @State private var base = ""
    @State private var branch = ""
    @State private var loaded = false
    @State private var loading = false
    @State private var busy = false
    @State private var error: String?
    @State private var notice: String?
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                HelixGlyph(.split, size: 20).foregroundStyle(Color.helixAccentText)
                Text(draft == nil ? "Git Worktrees" : "New Worktree").font(type.heading(19))
                Spacer()
                if busy || loading {
                    ProgressView().helixStatus("worktree.progress", "Updating worktrees").controlSize(.small)
                }
                if draft == nil {
                    HelixIconButton("arrow.clockwise", "Refresh worktrees", id: "worktree.refresh",
                                    hint: "Checks the project for updated worktrees.", size: 25) {
                        Task { await refresh() }
                    }
                    .disabled(!session.connected || busy || loading)
                }
            }
            Text(verbatim: project.string("name")).font(type.regular(13)).lineLimit(1).truncationMode(.middle)
            if let draft {
                createForm(draft)
            } else if loaded {
                if items.isEmpty {
                    Text("Choose New Worktree above the message field in a new project chat.")
                        .foregroundStyle(Color.helixMuted)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    worktrees
                }
            }
            if let error {
                Text(verbatim: error).foregroundStyle(Color.helixBad).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let notice {
                Text(verbatim: notice).foregroundStyle(Color.helixMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button(draft == nil ? "Done" : "Cancel") { session.dialog = nil }
                    .accessibilityIdentifier("helix.worktree.close")
                    .keyboardShortcut(.cancelAction).disabled(busy)
                if let draft {
                    Button("Create Worktree") { Task { await create(draft) } }
                        .accessibilityIdentifier("helix.worktree.create")
                        .buttonStyle(.helixPrimary)
                        .keyboardShortcut(.defaultAction)
                        .disabled(!canCreate(draft))
                }
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .interactiveDismissDisabled(busy)
        .task {
            if let draft { branch = HelixWorktree.suggestion(project.string("name"), draft: draft) }
            await refresh()
        }
    }

    private func createForm(_ draft: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Astra will work in a separate checkout of the primary folder. Uncommitted changes in your current checkout stay there.")
                .foregroundStyle(Color.helixMuted)
                .fixedSize(horizontal: false, vertical: true)
            Text("New branch").fontWeight(.medium).padding(.top, 4)
            TextField("helix/branch", text: $branch).accessibilityLabel("New branch")
                .accessibilityIdentifier("helix.worktree.branch")
                .font(type.code(13)).textFieldStyle(.roundedBorder)
            Text("Start from").fontWeight(.medium).padding(.top, 4)
            HStack(spacing: 6) {
                TextField("Branch, tag or commit", text: $base).accessibilityLabel("Start from")
                    .accessibilityIdentifier("helix.worktree.base")
                    .accessibilityHint("Enter a branch, tag or commit.")
                    .font(type.code(13)).textFieldStyle(.roundedBorder)
                if !branches.isEmpty {
                    Menu("Branches") {
                        ForEach(branches, id: \.self) { name in
                            Button { base = name } label: { Text(verbatim: name) }
                        }
                    }
                    .fixedSize()
                }
            }
            if session.threadID != draft || session.project?.recordID != project.recordID {
                Text("The chat changed. Reopen New Worktree in the intended chat.")
                    .foregroundStyle(Color.helixAmber)
            }
        }
        .disabled(busy || !loaded)
    }

    private var worktrees: some View {
        VStack(alignment: .leading, spacing: 10) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 9) {
                    ForEach(items) { item in
                        if item.id != items.first?.id { Divider() }
                        row(item)
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: min(330, CGFloat(items.count) * 152))
            Text("Removing a clean worktree keeps its branch. Future tasks in that chat will use the usual project folder.")
                .font(.caption).foregroundStyle(Color.helixMuted)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func row(_ item: HelixWorktree.Status) -> some View {
        let tree = item.tree
        let chat = session.threads.first { $0.recordID == tree.thread }
        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 4) {
                Text(verbatim: item.checkedOut).font(type.code(13)).lineLimit(1).truncationMode(.middle)
                    .help(item.checkedOut)
                Spacer(minLength: 0)
                HelixIconButton("folder", "Show in Finder", id: "worktree.reveal.\(tree.id)",
                                hint: "Opens the worktree folder in Finder.", size: 24) {
                    if !NSWorkspace.shared.open(URL(fileURLWithPath: tree.path, isDirectory: true)) {
                        error = "Couldn’t open the worktree folder."
                    }
                }
                HelixIconButton("doc.on.doc", "Copy path", id: "worktree.copy.\(tree.id)",
                                hint: "Copies this worktree’s full path.", size: 24) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(tree.path, forType: .string)
                }
            }
            Text(verbatim: tree.path).font(type.code(11)).foregroundStyle(Color.helixMuted)
                .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(tree.path)
            Text(verbatim: item.summary).font(.callout)
                .foregroundStyle(item.error.isEmpty ? Color.helixOutput : .helixBad)
                .fixedSize(horizontal: false, vertical: true)
            if !item.removable, !item.reason.isEmpty, item.error != item.reason {
                Text(verbatim: item.reason).font(.caption).foregroundStyle(Color.helixMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                if let chat {
                    Button { session.showWorktree(tree, draft: false) } label: {
                        Text(verbatim: chat.string("title", "Open Chat")).lineLimit(1)
                    }
                    .buttonStyle(.plain).foregroundStyle(Color.helixAccentText)
                    .help("Open this chat")
                } else if item.draft {
                    Button("Open Draft") { session.showWorktree(tree, draft: true) }
                        .buttonStyle(.plain).foregroundStyle(Color.helixAccentText)
                } else {
                    Text("No linked chat").font(.caption).foregroundStyle(Color.helixMuted)
                }
                Spacer(minLength: 0)
                Button(item.missing ? "Detach" : "Remove Worktree") { Task { await remove(item) } }
                    .accessibilityIdentifier("helix.worktree.remove.\(tree.id)")
                    .buttonStyle(.helixSoft).controlSize(.small).fixedSize()
                    .disabled(!item.removable)
                    .help(item.removable ? (item.missing ? "Forget the missing path" : "Remove this checkout and keep the branch") : item.reason)
            }
            .disabled(!session.connected || busy || loading)
        }
        .padding(.vertical, 4)
    }

    private func refresh() async {
        guard session.connected, !loading else { return }
        loading = true
        defer { loading = false }
        error = nil
        do {
            let args: HelixObject = ["project": project.recordID, "branches_only": draft != nil]
            let value = try await session.transport.send("git.worktree_list", args)
            guard !Task.isCancelled, let reply = value as? HelixObject else { return }
            items = reply.rows("worktrees").compactMap(HelixWorktree.Status.init)
            if reply["repo"] as? Bool == false, draft != nil || items.isEmpty {
                error = "The primary folder isn’t a Git repository."
                return
            }
            branches = reply.strings("branches")
            if base.isEmpty { base = reply.string("current").isEmpty ? "HEAD" : reply.string("current") }
            loaded = true
        } catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }

    private func canCreate(_ thread: String) -> Bool {
        guard session.threadID == thread, session.project?.recordID == project.recordID,
              session.canAssignProject, !session.draft(thread).sending,
              session.composingNewChat || session.thread?.flag("empty") == true else { return false }
        return loaded && !busy && !loading && !branch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func create(_ thread: String) async {
        let key = "assign-" + thread
        guard canCreate(thread), session.working.insert(key).inserted else { return }
        busy = true
        error = nil
        defer { session.working.remove(key); busy = false }
        let args: HelixObject = ["project": project.recordID, "thread": thread,
                                 "branch": branch, "base": base.isEmpty ? "HEAD" : base]
        do {
            let response = try await session.transport.send("git.worktree_create", args)
            guard let reply = response as? HelixObject, let tree = HelixWorktree(reply.object("worktree")),
                  tree.thread == thread, tree.project == project.recordID else { throw CocoaError(.coderReadCorrupt) }
            session.setWorktree(tree, for: thread, project: project.recordID, replacing: nil)
            session.dialog = nil
            if let warning = reply["warning"] as? String { session.failure = warning }
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func remove(_ item: HelixWorktree.Status) async {
        let tree = item.tree
        let key = "assign-" + (tree.thread ?? tree.id)
        guard !busy, !loading, item.removable, session.connected, session.working.insert(key).inserted else { return }
        busy = true
        notice = nil
        error = nil
        defer { session.working.remove(key); busy = false }
        do {
            let response = try await session.transport.send("git.worktree_remove", tree.removeRequest)
            guard let reply = response as? HelixObject, reply.flag("removed") else { throw CocoaError(.coderReadCorrupt) }
            if let thread = tree.thread {
                session.setWorktree(nil, for: thread, project: project.recordID, replacing: tree.id)
            }
            items.removeAll { $0.id == tree.id }
            notice = item.missing ? "Detached the missing worktree." : "Removed the checkout. Git kept the branch \(tree.branch)."
        } catch {
            await refresh()
            self.error = error.localizedDescription
        }
    }
}
