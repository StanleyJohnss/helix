import SwiftUI

@MainActor struct HelixThreadRow: View, Equatable {
    // The list observes the session. A stream delta in one chat shouldn't
    // invalidate every other button, context menu and running indicator.
    struct Destination: Equatable, Identifiable {
        let id, name: String
        let current: Bool
    }
    private struct Presentation: Equatable {
        let id, title, status: String
        let shortcut: Bool
        let projectName: String?
        let prompt: String?
        let sections: [Destination]
        let nested, compact, pinned, archived, selected, question, unread, connected, pinning: Bool
        let agents: [Int]
        let wake: Int64
    }
    /// Where titles start, after the column for the state of a chat.
    static let inset: CGFloat = 35

    let session: HelixSession
    let thread: HelixObject
    let assign: (String?) -> Void
    let addSection: () -> Void
    private let presentation: Presentation
    @State private var hover = false
    @State private var renaming = false
    private enum Part { case row, menu, archive }
    @FocusState private var focus: Part?
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    private var showActions: Bool { hover || focus != nil || voiceOver }
    private var rowID: String { (presentation.shortcut ? "running." : "chat.") + thread.recordID }
    @State private var name = ""

    init(session: HelixSession, thread: HelixObject, projectName: String?, nested: Bool, shortcut: Bool = false, archived: Bool = false,
         request: Bool = false, compact: Bool, sections: [Destination],
         assign: @escaping (String?) -> Void, addSection: @escaping () -> Void) {
        self.session = session
        self.thread = thread
        self.assign = assign
        self.addSection = addSection
        let id = thread.recordID
        let question = session.preferredQuestion(in: id)
        let prompt: String?
        if request, let question {
            prompt = question.rows("items").first?.string("title") ?? "Question"
        } else {
            prompt = nil
        }
        presentation = Presentation(
            id: id, title: thread.string("title", "New Chat"), status: thread.string("status"), shortcut: shortcut,
            projectName: projectName, prompt: prompt, sections: sections, nested: nested, compact: compact, pinned: thread.flag("pinned"),
            archived: archived,
            // Only the chat's own place is marked as open.
            selected: !shortcut && id == session.threadID,
            question: question != nil,
            unread: !archived && session.hasUnreadResult(thread), connected: session.connected,
            pinning: session.working.contains("pin-" + id),
            agents: (thread["agents"] as? [NSNumber])?.map(\.intValue) ?? [], wake: thread.number("wake_at")
        )
    }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.session === rhs.session && lhs.presentation == rhs.presentation
    }

    private var pinned: Bool { presentation.pinned }
    private var pinLabel: String { pinned ? "Unpin Chat" : "Pin Chat" }
    private var pinKey: String { "pin-" + thread.recordID }
    /// A chat at work or waiting for the user must stay in sight.
    private var canArchive: Bool { !thread.isActive && !presentation.question }
    private var archiveLabel: String { presentation.archived ? "Unarchive Chat" : "Archive Chat" }

    private func toggleArchive() {
        if presentation.archived { session.unarchive([thread.recordID]) }
        else if canArchive { session.archive(thread) }
    }

    private var canPin: Bool { presentation.connected && !presentation.pinning }

    private func togglePin() {
        guard canPin else { return }
        session.request("thread.pin", ["thread": thread.recordID, "pinned": !pinned], key: pinKey)
    }

    /// The state has its own column in front of the title, so the list can be
    /// scanned for work. Never color a waiting chat as if it were busy.
    @ViewBuilder private var mark: some View {
        if presentation.question || thread.isActive {
            HelixStrand(state: presentation.question ? .ask : HelixState(presentation.status), animateRunning: true)
        } else if presentation.unread {
            Circle().fill(presentation.selected && HelixStyle.current.inks ? Color.helixRowSelectionMark : .helixSidebarMint)
                .frame(width: 7, height: 7)
        }
    }

    /// Agents keep their colors here, so a chat shows who is at work without
    /// being opened.
    @ViewBuilder private var detail: some View {
        if thread.isActive {
            if ["running", "ready"].contains(presentation.status) || !presentation.agents.isEmpty {
                HelixPips(hues: presentation.agents.map(HelixHue.agent)).transition(.opacity)
            } else if !presentation.question, let time = wakeLabel {
                Text(time).font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(presentation.selected ? Color.helixRowSelectionMark : .helixMuted).lineLimit(1)
            }
        }
    }

    /// Short enough to sit beside a title: the time today, the date later.
    private var wakeLabel: String? {
        guard let wake = HelixWait(thread).wake else { return nil }
        return wake.timeIntervalSinceNow < 86_400 ? wake.formatted(date: .omitted, time: .shortened)
            : wake.formatted(.dateTime.month(.abbreviated).day())
    }

    /// The same commands behind the dots and a right click.
    @ViewBuilder private var actions: some View {
        Button("Open Chat") { session.show(.chat(thread.recordID)) }
        // An archived chat keeps its pin and section for its return.
        if !presentation.archived {
            Button(pinLabel, systemImage: pinned ? "pin.slash" : "pin", action: togglePin)
                .disabled(!canPin)
            Menu("Move to Section") {
                ForEach(presentation.sections) { section in
                    Toggle(section.name, isOn: Binding { section.current } set: { assign($0 ? section.id : nil) })
                }
                if !presentation.sections.isEmpty { Divider() }
                Button("New Section…", action: addSection)
            }
            if presentation.sections.contains(where: \.current) {
                Button("Remove from Section") { assign(nil) }
            }
        }
        Button("Rename Chat…", systemImage: "pencil") {
            name = presentation.title
            renaming = true
        }
        .disabled(!presentation.connected)
        Button("Export Chat…", systemImage: "square.and.arrow.up") { HelixChatExport.choose(thread, session: session) }
            .disabled(!presentation.connected)
        if let folder = HelixLocalFolder.chat(thread) {
            Button("Show Chat Files") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
        }
        Divider()
        Button(archiveLabel, systemImage: presentation.archived ? "arrow.up.to.line" : "archivebox", action: toggleArchive)
            .disabled(!canArchive)
        Button("Delete Chat…", role: .destructive) { session.dialog = .deleteThread(thread) }
            .disabled(thread.isActive)
    }

    /// Keep the menu mounted as keyboard focus moves off the title onto its actions.
    private var buttons: some View {
        HStack(spacing: 0) {
            Menu { actions } label: {
                HelixGlyph("ellipsis", size: 14).frame(width: 24, height: 24).contentShape(Rectangle())
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            .help("Pin, move, rename or delete")
            .focused($focus, equals: .menu)
            .accessibilityLabel("More for " + presentation.title)
            .accessibilityIdentifier("helix.sidebar.more." + rowID)
            .accessibilityHint("Opens actions for this chat.")
            if canArchive {
                HelixIconButton(presentation.archived ? "arrow.up.to.line" : "archivebox", archiveLabel, id: "sidebar.archive." + rowID,
                                hint: "Moves the chat into or out of Archived Chats.", size: 24, action: toggleArchive)
                    .focused($focus, equals: .archive)
            }
        }
        .foregroundStyle(presentation.selected ? Color.helixRowSelectionMark : .helixMuted)
        .padding(.trailing, 4)
    }

    private var rowLabel: some View {
        let selected = presentation.selected
        return HStack(spacing: 6) {
            // The column stays when there is nothing to report.
            ZStack { mark }.frame(width: 20).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: presentation.title)
                    .lineLimit(1)
                    .fontWeight(presentation.question || selected || presentation.unread ? .medium : .regular)
                if let prompt = presentation.prompt {
                    Text(verbatim: prompt).font(.system(size: 11))
                        .foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                        .lineLimit(presentation.compact ? 1 : 2).multilineTextAlignment(.leading)
                }
            }
            .padding(.vertical, presentation.prompt == nil ? 0 : presentation.compact ? 4 : 6)
            Spacer(minLength: 0)
            if let project = presentation.projectName, !showActions {
                Text(verbatim: project)
                    .font(.system(size: 11)).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                    .lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: 72).fixedSize(horizontal: true, vertical: false)
                    .accessibilityHidden(true)
            }
            // The buttons take the place of the details.
            if showActions { Color.clear.frame(width: canArchive ? 46 : 22, height: 1) }
            else { detail.fixedSize().layoutPriority(1).accessibilityHidden(true) }
        }
        .helixMotion(value: presentation.agents)
        .padding(.leading, presentation.nested ? 21 : 9).padding(.trailing, 9)
        .frame(maxWidth: .infinity, minHeight: presentation.compact ? 25 : 30, alignment: .leading)
        .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixConversation)
        .environment(\.helixOnSelection, selected && HelixStyle.current.inks ? .helixRowSelectionInk : nil)
        .background(selected ? Color.helixRowSelection : hover ? .helixHover : .clear,
                    in: HelixShape(7, .continuous))
        .helixSelectionMark(selected, color: .helixRowSelectionMark)
        .contentShape(Rectangle())
    }

    var body: some View {
        let title = presentation.title
        let selected = presentation.selected
        let question = presentation.question
        let unread = presentation.unread
        let active = presentation.status == "paused" ? "Paused" : HelixState(presentation.status).label
        let state = question ? "Question pending" : thread.isActive ? active : unread ? "New result" : nil
        let wake: String? = thread.isActive && !question ? wakeLabel.map { "Wakes at " + $0 } : nil
        let context = [presentation.projectName, state, presentation.prompt].compactMap { $0 }.joined(separator: " · ")
        let value = [context, pinned ? "Pinned" : "", wake ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
        Button {
            if let open = session.preferredQuestion(in: thread.recordID) { session.showQuestion(open) }
            else { session.show(.chat(thread.recordID)) }
        } label: {
            rowLabel
        }
        .buttonStyle(.plain)
        .help(context.isEmpty ? title : title + "\n" + context)
        .focused($focus, equals: .row)
        .accessibilityIdentifier("helix.sidebar." + rowID)
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(value)
        .accessibilityHint(question ? "Opens the pending question." : "Opens this chat.")
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityActions {
            if question { Button("Open Chat") { session.show(.chat(thread.recordID)) } }
            if !presentation.archived && canPin { Button(pinLabel, action: togglePin) }
            if canArchive { Button(archiveLabel, action: toggleArchive) }
        }
        .contextMenu { actions }
        .overlay(alignment: .trailing) { if showActions { buttons } }
        .onHover { hover = $0 }
        .preference(key: HelixKeepSidebarOpen.self, value: renaming)
        .alert("Rename Chat", isPresented: $renaming) {
            TextField("Chat name", text: $name).accessibilityIdentifier("helix.sidebar.rename")
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                session.request("thread.rename", ["thread": thread.recordID, "title": name], key: "rename-" + thread.recordID)
            }
            .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name.unicodeScalars.count > 120)
        }
    }
}

@MainActor struct HelixProjectRow: View {
    @ObservedObject var session: HelixSession
    let project: HelixObject
    let collapsed: Bool
    let compact: Bool
    let toggle: () -> Void
    let create: () -> Void
    @State private var hover = false
    @State private var confirmTrust = false
    @FocusState private var createFocused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        HStack(spacing: 2) {
            Button(action: toggle) {
                HStack(spacing: 6) {
                    HelixGlyph(.folder)
                        .frame(width: 20)
                        .foregroundStyle(Color.helixMuted)
                    Text(project.string("name")).lineLimit(1)
                    Spacer(minLength: 0)
                    if hover || collapsed {
                        HelixGlyph(collapsed ? .chevr : .chevd, size: 10)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.leading, 9)
                .frame(height: compact ? 25 : 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(project.folderHint)
            .accessibilityIdentifier("helix.sidebar.project." + project.recordID)
            .accessibilityLabel(project.string("name"))
            .accessibilityValue(collapsed ? "Collapsed" : "Expanded")
            .accessibilityHint(collapsed ? "Shows chats in this project." : "Hides chats in this project.")
            .accessibilityAction(named: "New Chat in Project") { if session.connected { create() } }
            HelixIconButton("plus", "New Chat in " + project.string("name"), id: "sidebar.newInProject.\(project.recordID)",
                            hint: "Opens a draft in this project.", size: 25, action: create)
                .foregroundStyle(Color.helixMuted)
                .focused($createFocused)
                .opacity(hover || createFocused || voiceOver ? 1 : 0)
                .disabled(!session.connected)
        }
        .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
        .onHover { hover = $0 }
        .contextMenu {
            Button("New Chat in Project", action: create).disabled(!session.connected)
            Button("Project Folders…") { session.dialog = .projectFolders(project) }.disabled(!session.connected)
            Button("Show in Finder") { project.revealFolders() }
            Divider()
            Button("Review Changes…") { session.inspector = .changes(project.recordID) }.disabled(!session.connected)
            if project.flag("trusted") {
                Button("Stop Trusting Project") {
                    session.request("project.trust", ["project": project.recordID, "trusted": false], key: "trust-" + project.recordID)
                }.disabled(!session.connected)
            } else {
                Button("Trust Project…") { confirmTrust = true }.disabled(!session.connected)
            }
            Divider()
            Button("Delete Project…", role: .destructive) { session.dialog = .deleteProject(project) }
        }
        .preference(key: HelixKeepSidebarOpen.self, value: confirmTrust)
        .confirmationDialog("Trust “\(project.string("name"))”?", isPresented: $confirmTrust, titleVisibility: .visible) {
            Button("Trust Project") {
                session.request("project.trust", ["project": project.recordID, "trusted": true], key: "trust-" + project.recordID)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Tasks will edit all current and future project folders directly. Project code, including build scripts, git hooks and .envrc, can run in the original folders.")
        }
    }
}
