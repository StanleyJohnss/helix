import SwiftUI

/// The new-chat strip and the conversation title share one picker.
@MainActor struct HelixProjectBar: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    let threadID: String
    var chatTitle: String?
    private var inHeader: Bool { chatTitle != nil }
    @State private var hover = false
    @State private var pinned = false
    @FocusState private var focused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    private var available: Bool { session.canAssignProject && !draft.sending }
    private var project: HelixObject? { session.project }
    private var taskID: String? { session.thread?["task_folder"] as? String }
    private var title: String { taskID != nil ? "Task folder" : project?.string("name") ?? "Choose project" }

    private var hint: String {
        if taskID != nil { return "Show this task’s files in Finder" }
        if session.active != nil { return "Finish or stop this task before changing its project." }
        if !available { return "The project is fixed for this chat." }
        return project?.folderHint ?? "Link this chat to a project"
    }

    private var projectLabel: String {
        if taskID != nil { return hint }
        return project == nil ? "Choose project" : "Project, " + title
    }

    private func header(_ text: String) -> some View {
        Text(verbatim: text).fontWeight(.medium).lineLimit(1).helixTitle(14)
    }

    var body: some View {
        if let chatTitle {
            if !available && taskID == nil && project == nil {
                header(chatTitle)
            } else {
                trigger
            }
        } else {
            HStack(spacing: 4) {
                trigger
                if project != nil && available {
                    Button {
                        dismiss()
                        session.assignProject(nil, to: threadID)
                    } label: {
                        HelixGlyph(.x, size: 14)
                            .frame(width: 23, height: 23)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .focused($focused)
                    .opacity(hover || pinned || focused || voiceOver ? 1 : 0)
                    .accessibilityLabel("Unlink project")
                    .accessibilityIdentifier("helix.project.unlink")
                    .help("Unlink this chat from the project")
                }
                Spacer(minLength: 0)
                if let project {
                    if let tree = session.worktree {
                        HelixWorktreeBadge(session: session, project: project, tree: tree)
                    } else if available {
                        HelixNewWorktree(session: session, project: project, thread: threadID)
                    }
                }
            }
            .onHover { hover = $0 }
            .onChange(of: pinned) { _, open in if !open { hover = false } }
            .onDisappear { hover = false }
            .padding(.horizontal, 15)
            .frame(height: 34)
        }
    }

    private var trigger: some View {
        Button {
            if let taskID {
                guard let folder = HelixLocalFolder.task(taskID), NSWorkspace.shared.open(folder) else {
                    session.failure = "Couldn’t open this task’s folder."
                    return
                }
                return
            }
            pinned.toggle()
        } label: {
            Group {
                if let chatTitle {
                    header(chatTitle)
                } else {
                    HStack(spacing: 6) {
                        HelixGlyph(.folder)
                        Text(title).lineLimit(1).truncationMode(.middle)
                    }
                    .font(.system(size: 13))
                    .foregroundStyle(project != nil || taskID != nil || hover || pinned ? Color.helixConversation : Color.helixMuted)
                }
            }
            .frame(height: 32)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .keyboardShortcut("p", modifiers: [.command, .shift])
        .accessibilityLabel(Text(verbatim: chatTitle ?? projectLabel))
        .accessibilityIdentifier("helix.project.choose")
        .accessibilityValue(inHeader && project != nil ? projectLabel : taskID == nil && project == nil ? "No project" : "")
        .popover(isPresented: $pinned, arrowEdge: inHeader ? .top : .bottom) { choices.helixDismissiblePopover() }
        .disabled(!available && taskID == nil && !(inHeader && project != nil))
        .help(inHeader && project != nil ? project?.folderHint ?? hint : hint)
        .accessibilityHint(taskID != nil ? "Opens the task folder in Finder." : "Shows the available project actions.")
        .onChange(of: available) { _, enabled in if !enabled { dismiss() } }
        .onDisappear { dismiss() }
    }

    private func dismiss() { pinned = false }

    private var choices: some View {
        VStack(alignment: .leading, spacing: 5) {
            if inHeader, let project {
                Text(verbatim: title).fontWeight(.semibold).lineLimit(1).truncationMode(.middle)
                if let tree = session.worktree {
                    HelixWorktreeBadge(session: session, project: project, tree: tree, onOpen: dismiss)
                }
                Divider()
                Button("New Chat in Project", systemImage: "square.and.pencil") {
                    dismiss()
                    session.newChat(in: project.recordID)
                }
                .disabled(!session.connected)
                Button("Project Folders…", systemImage: "folder.badge.plus") {
                    dismiss()
                    session.dialog = .projectFolders(project)
                }
                .disabled(!session.connected)
                if session.worktree != nil {
                    Button("Git Worktrees…", systemImage: "arrow.triangle.branch") {
                        dismiss()
                        session.dialog = .worktrees(project, draft: nil)
                    }
                    .disabled(!session.connected)
                }
                Button("Show in Finder", systemImage: "folder") {
                    dismiss()
                    project.revealFolders()
                }
                if available {
                    Button("Unlink Project", systemImage: "link") {
                        dismiss()
                        session.assignProject(nil, to: threadID)
                    }
                    Divider()
                }
            }
            if available { projectChoices }
        }
        .buttonStyle(.plain)
        .padding(inHeader ? 12 : 7)
        .frame(width: available ? 308 : 188, alignment: .leading)
    }

    @ViewBuilder private var projectChoices: some View {
        if !session.projects.isEmpty {
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(session.projects, id: \.recordID) { item in
                        HelixProjectChoice(item: item, selected: project?.recordID == item.recordID) {
                            dismiss()
                            session.assignProject(item.recordID, to: threadID)
                        }
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: min(195, CGFloat(session.projects.count) * 44 - 2))
            Divider()
        }
        Button {
            dismiss()
            session.dialog = .linkProject(threadID)
        } label: {
            Label("New Project…", systemImage: "folder.badge.plus")
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 9).frame(height: 29)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// Probe just the chosen draft once. No project-wide status scans at launch.
@MainActor private struct HelixNewWorktree: View {
    @ObservedObject var session: HelixSession
    @Environment(\.helixLocalAccent) private var localAccent
    let project: HelixObject
    let thread: String
    @State private var repository: String?

    var body: some View {
        let key = [project.recordID, thread]
        HStack(spacing: 0) {
            if repository == project.recordID {
                Button {
                    session.dialog = .worktrees(project, draft: thread)
                } label: {
                    HStack(spacing: 4) {
                        HelixGlyph(.split, size: 13)
                        Text("New Worktree").lineLimit(1)
                    }
                    .font(.callout).foregroundStyle(localAccent ?? .helixAccentText)
                    .padding(.vertical, 5).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Start this chat in a separate checkout on a new branch")
                .accessibilityIdentifier("helix.worktree.new")
            }
        }
        .task(id: key) {
            let args: HelixObject = ["project": project.recordID, "thread": thread]
            guard let reply = try? await session.transport.send("git.worktree_status", args) as? HelixObject,
                  !Task.isCancelled, thread == session.threadID, project.recordID == session.project?.recordID else { return }
            if let tree = HelixWorktree(reply.object("worktree")), tree.thread == thread, tree.project == project.recordID {
                session.setWorktree(tree, for: thread, project: project.recordID, replacing: nil)
            } else {
                repository = reply.flag("repo") ? project.recordID : nil
            }
        }
    }
}

@MainActor private struct HelixWorktreeBadge: View {
    @ObservedObject var session: HelixSession
    @Environment(\.helixLocalAccent) private var localAccent
    let project: HelixObject
    let tree: HelixWorktree
    var onOpen: () -> Void = {}
    @State private var latest: HelixWorktree.Status?
    @State private var revision = 0
    @Environment(\.helixType) private var type

    var body: some View {
        let status = latest?.id == tree.id ? latest : nil
        let branch = status?.checkedOut ?? tree.branch
        let label = [branch, status?.summary].compactMap { $0 }.joined(separator: ", ")
        Button {
            onOpen()
            session.dialog = .worktrees(project, draft: nil)
        } label: {
            HStack(spacing: 4) {
                HelixGlyph(.split, size: 13)
                Text(verbatim: branch).font(type.code(11)).lineLimit(1).truncationMode(.middle)
                if let status {
                    if !status.error.isEmpty {
                        Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.helixAmber).accessibilityHidden(true)
                    } else {
                        if status.dirty { Circle().fill(Color.helixAmber).frame(width: 6, height: 6) }
                        if status.ahead > 0 { Text("↑\(status.ahead)").monospacedDigit().fixedSize() }
                    }
                }
            }
            .font(.caption).foregroundStyle(localAccent ?? .helixAccentText)
            .padding(.horizontal, 6).frame(height: 20)
            .background(Color.helixTint, in: HelixShape(6, .continuous))
        }
        .buttonStyle(.plain)
        .help(label + "\n" + tree.path)
        .accessibilityLabel("Manage worktree")
        .accessibilityIdentifier("helix.worktree.manage")
        .accessibilityValue(label)
        .accessibilityHint("Shows the branch, folder and worktree actions.")
        .disabled(!session.connected)
        .task(id: [tree.id, session.thread?.string("last_run") ?? "", session.thread?.string("status") ?? "",
                   String(session.connected), String(revision)]) {
            guard session.connected, let thread = tree.thread else { return }
            let args: HelixObject = ["project": project.recordID, "thread": thread]
            let reply = try? await session.transport.send("git.worktree_status", args) as? HelixObject
            guard !Task.isCancelled, session.threadID == thread, session.worktree?.id == tree.id else { return }
            latest = reply.flatMap { HelixWorktree.Status($0.object("worktree")) }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in revision += 1 }
        .onReceive(NotificationCenter.default.publisher(for: .helixWorktreeChanged)) { notice in
            if notice.object as? String == tree.id { revision += 1 }
        }
    }
}

private struct HelixProjectChoice: View {
    let item: HelixObject
    let selected: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                HelixGlyph(.folder)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.string("name")).lineLimit(1)
                    Text(item.string("path")).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 0)
                if selected { HelixGlyph(.check).foregroundStyle(Color.helixMint) }
            }
            .padding(.horizontal, 9)
            .frame(height: 42)
            .background(hover ? Color.helixTint : .clear, in: HelixShape(7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hover = $0 }
        .help(item.folderHint)
        .accessibilityIdentifier("helix.project.choice." + item.recordID)
        .accessibilityHint("Uses this project for the chat.")
    }
}
