import SwiftUI

/// Each chat has a single place in the sidebar. Project membership remains
/// available to search and to the tooltip after a chat is pinned.
struct HelixSidebarContent {
    struct Project: Identifiable {
        let record: HelixObject
        let threads: [HelixObject]
        var id: String { record.recordID }
    }

    let pinned: [HelixObject]
    let projects: [Project]
    let chats: [HelixObject]
    let projectNames: [String: String]

    init(projects: [HelixObject], threads: [HelixObject], filter: String) {
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        let names = Dictionary(uniqueKeysWithValues: projects.map { ($0.recordID, $0.string("name")) })
        let matches = Set(names.compactMap { id, name in
            query.isEmpty || name.localizedCaseInsensitiveContains(query) ? id : nil
        })
        var groups: [String: [HelixObject]] = [:]
        var pins: [HelixObject] = [], loose: [HelixObject] = []
        for thread in threads {
            // Older versions persisted an empty New Chat before its first send.
            if thread.flag("empty"), !thread.flag("pinned"), ["New Chat", "New chat"].contains(thread.string("title")) { continue }
            let project = thread.string("project")
            guard query.isEmpty || matches.contains(project) ||
                    thread.string("title").localizedCaseInsensitiveContains(query) else { continue }
            if thread.flag("pinned") {
                pins.append(thread)
            } else if project.isEmpty {
                loose.append(thread)
            } else {
                groups[project, default: []].append(thread)
            }
        }
        projectNames = names
        pinned = pins.sorted { $0.number("pinned_at") > $1.number("pinned_at") }
        chats = loose
        self.projects = projects.compactMap { record in
            guard matches.contains(record.recordID) || groups[record.recordID] != nil else { return nil }
            return Project(record: record, threads: groups[record.recordID] ?? [])
        }
    }
}

/// Keep only disclosure IDs in local UI storage. Transport.root is private
/// to the test instance in the fixture build, including across relaunches.
@MainActor final class HelixSidebarPreferences: ObservableObject {
    static let shared = HelixSidebarPreferences()

    @Published private var collapsed: Set<String>
    private let file: URL

    init() {
        file = Transport.root.appendingPathComponent("sidebar.json")
        let saved = try? JSONDecoder().decode([String].self, from: Data(contentsOf: file))
        collapsed = Set((saved ?? []).filter(Self.valid))
    }

    private static func valid(_ id: String) -> Bool {
        ["pinned", "projects", "chats"].contains(id) || UUID(uuidString: id) != nil
    }

    func isCollapsed(_ id: String) -> Bool { collapsed.contains(id) }

    @discardableResult
    func toggle(_ id: String) -> Bool {
        guard Self.valid(id) else { return false }
        collapsed.formSymmetricDifference([id])
        do {
            try JSONEncoder().encode(collapsed.sorted()).write(to: file, options: .atomic)
            return true
        } catch {
            return false
        }
    }
}

private struct HelixListFrame: PreferenceKey {
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}

@MainActor struct HelixSidebarList: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var preferences = HelixSidebarPreferences.shared
    let filter: String
    let createChat: (String) -> Void
    @State private var foldedMatches = Set<String>()
    @State private var moreAbove = false
    @State private var moreBelow = false

    private var searching: Bool { !filter.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func collapsed(_ id: String) -> Bool {
        searching ? foldedMatches.contains(id) : preferences.isCollapsed(id)
    }

    private func toggle(_ id: String) {
        // A search temporarily reveals matches. Never overwrite a user's
        // usual layout just because they drilled into filtered results.
        if searching {
            foldedMatches.formSymmetricDifference([id])
        } else if !preferences.toggle(id) {
            session.failure = "Helix couldn’t save your sidebar layout. This change will last until you quit."
        }
    }

    var body: some View {
        let content = HelixSidebarContent(projects: session.projects, threads: session.threads, filter: filter)
        GeometryReader { port in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) {
                    if !content.pinned.isEmpty {
                        header("Pinned", "pinned", count: content.pinned.count)
                        if !collapsed("pinned") {
                            ForEach(content.pinned, id: \.recordID) { item in
                                HelixThreadRow(session: session, thread: item, projectName: content.projectNames[item.string("project")])
                                    .equatable()
                            }
                        }
                    }
                    if !searching || !content.projects.isEmpty {
                        header("Projects", "projects", count: content.projects.count)
                        if !collapsed("projects") {
                            if content.projects.isEmpty { empty("No projects yet") }
                            ForEach(content.projects) { project in
                                HelixProjectRow(session: session, project: project.record, collapsed: collapsed(project.id),
                                                toggle: { toggle(project.id) }, create: { createChat(project.id) })
                                if !collapsed(project.id) {
                                    ForEach(project.threads, id: \.recordID) { item in
                                        HelixThreadRow(session: session, thread: item, nested: true).equatable()
                                    }
                                }
                            }
                        }
                    }
                    if !content.chats.isEmpty || (!searching && content.projects.isEmpty && content.pinned.isEmpty) {
                        header("Chats", "chats", count: content.chats.count)
                        if !collapsed("chats") {
                            if content.chats.isEmpty { empty("No chats yet") }
                            ForEach(content.chats, id: \.recordID) { item in
                                HelixThreadRow(session: session, thread: item).equatable()
                            }
                        }
                    }
                    if searching && content.pinned.isEmpty && content.projects.isEmpty && content.chats.isEmpty {
                        empty("No matching chats or projects.").padding(.top, 12)
                    }
                }
                .padding(.bottom, 12)
                .background(GeometryReader { list in
                    Color.clear.preference(key: HelixListFrame.self, value: list.frame(in: .named("sidebar")))
                })
            }
            .coordinateSpace(name: "sidebar")
            .onPreferenceChange(HelixListFrame.self) { frame in
                moreAbove = frame.minY < -2
                moreBelow = frame.maxY > port.size.height + 2
            }
            .helixCleanScroll()
            .scrollIndicators(.automatic)
            // A list that continues past an edge fades out there.
            .mask {
                VStack(spacing: 0) {
                    LinearGradient(colors: [.black.opacity(moreAbove ? 0 : 1), .black], startPoint: .top, endPoint: .bottom)
                        .frame(height: 20)
                    Color.black
                    LinearGradient(colors: [.black, .black.opacity(moreBelow ? 0 : 1)], startPoint: .top, endPoint: .bottom)
                        .frame(height: 44)
                }
            }
        }
        .disabled(session.stopped)
        .onChange(of: filter) { foldedMatches.removeAll() }
    }

    private func empty(_ label: String) -> some View {
        Text(label).font(.callout).foregroundStyle(.secondary)
            .padding(.leading, 10).padding(.vertical, 4)
    }

    private func header(_ title: String, _ id: String, count: Int) -> some View {
        let hidden = collapsed(id)
        return HStack(spacing: 2) {
            Button { toggle(id) } label: {
                HStack(spacing: 5) {
                    Text(title).font(.system(size: 11, weight: .medium))
                        .textCase(HelixStyle.current.capitals ? .uppercase : nil)
                        .tracking(HelixStyle.current.capitals ? 0.8 : 0)
                    HelixGlyph(.chevd, size: 10)
                        .rotationEffect(.degrees(hidden ? -90 : 0))
                        .helixMotion(HelixMotion.quick, value: hidden)
                    Spacer(minLength: 0)
                    if hidden && count > 0 {
                        Text(count.formatted()).font(.system(size: 11)).monospacedDigit()
                    }
                }
                .padding(.horizontal, 9)
                .frame(height: 26)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityValue(hidden ? "Collapsed" : "Expanded")
            .accessibilityAddTraits(.isHeader)
            .help((hidden ? "Show " : "Hide ") + title)
            if id == "projects" {
                HelixIconButton("folder.badge.plus", "New Project…") { session.dialog = .newProject }
                    .disabled(!session.connected)
            }
        }
        .foregroundStyle(Color.helixMuted)
        .padding(.top, 12)
    }
}

@MainActor private struct HelixThreadRow: View, Equatable {
    // The list observes the session. A stream delta in one chat shouldn't
    // invalidate every other button, context menu and running indicator.
    private struct Presentation: Equatable {
        let id, title, status: String
        let projectName: String?
        let nested, pinned, selected, question, unread, connected, pinning: Bool
        let agents: [Int]
        let wake: Int64
    }
    let session: HelixSession
    let thread: HelixObject
    private let presentation: Presentation
    @State private var hover = false
    @State private var renaming = false
    @State private var name = ""

    init(session: HelixSession, thread: HelixObject, projectName: String? = nil, nested: Bool = false) {
        self.session = session
        self.thread = thread
        let id = thread.recordID
        presentation = Presentation(
            id: id, title: thread.string("title", "New Chat"), status: thread.string("status"),
            projectName: projectName, nested: nested, pinned: thread.flag("pinned"),
            selected: id == session.threadID,
            question: session.preferredQuestion(in: id) != nil || session.hasApproval(in: id),
            unread: session.hasUnreadResult(thread), connected: session.connected,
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
    private var canPin: Bool { presentation.connected && !presentation.pinning }

    private func togglePin() {
        guard canPin else { return }
        session.request("thread.pin", ["thread": thread.recordID, "pinned": !pinned], key: pinKey)
    }

    /// Agents keep their colors here, so a chat shows who is at work without
    /// being opened. Never color a waiting chat as if it were busy.
    @ViewBuilder private var indicator: some View {
        if presentation.question || thread.isActive {
            HStack(spacing: 6) {
                if ["running", "ready"].contains(presentation.status) || !presentation.agents.isEmpty {
                    HelixPips(hues: presentation.agents.map(HelixHue.agent)).transition(.opacity)
                } else if !presentation.question, let time = wakeLabel {
                    Text(time).font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(presentation.selected ? Color.helixRowSelectionMark : .helixMuted).lineLimit(1)
                }
                HelixStrand(state: presentation.question ? .ask : HelixState(presentation.status))
            }
            .helixMotion(value: presentation.agents)
        } else {
            Circle().fill(presentation.selected && HelixStyle.current.inks ? Color.helixRowSelectionMark : .helixMint)
                .frame(width: 7, height: 7).padding(.trailing, 5)
        }
    }

    /// Short enough to sit beside a title: the time today, the date later.
    private var wakeLabel: String? {
        guard let wake = HelixWait(thread).wake else { return nil }
        return wake.timeIntervalSinceNow < 86_400 ? wake.formatted(date: .omitted, time: .shortened)
            : wake.formatted(.dateTime.month(.abbreviated).day())
    }

    var body: some View {
        let title = presentation.title
        let selected = presentation.selected
        let question = presentation.question
        let unread = presentation.unread
        let state = session.hasApproval(in: thread.recordID) ? "Approval pending" : question ? "Question pending" : thread.isActive ? "Active" : unread ? "New result" : nil
        let context = [presentation.projectName, state].compactMap { $0 }.joined(separator: " · ")
        Button {
            if let open = session.preferredQuestion(in: thread.recordID) { session.showQuestion(open) }
            else { session.show(.chat(thread.recordID)) }
        } label: {
            HStack(spacing: 6) {
                if !presentation.nested && !pinned {
                    HelixGlyph(.chat).frame(width: 18).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                        .padding(.trailing, 3)
                }
                Text(verbatim: title)
                    .lineLimit(1)
                    .fontWeight(question || selected ? .medium : .regular)
                Spacer(minLength: 0)
                if pinned, let project = presentation.projectName {
                    Text(verbatim: project)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(selected && HelixStyle.current.inks ? AnyShapeStyle(Color.helixRowSelectionMark) : AnyShapeStyle(.secondary))
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 56).fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, 5).padding(.vertical, 2)
                        .background(Color.helixTint, in: Capsule())
                        .layoutPriority(1).accessibilityHidden(true)
                }
                if question || thread.isActive || unread {
                    indicator.fixedSize().padding(.leading, 6).layoutPriority(1).accessibilityHidden(true)
                }
            }
                .padding(.leading, presentation.nested ? 32 : 9)
                .padding(.trailing, 9)
                .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixConversation)
                .environment(\.helixOnSelection, selected && HelixStyle.current.inks ? .helixRowSelectionInk : nil)
                .background(selected ? Color.helixRowSelection : hover ? .helixHover : .clear,
                            in: HelixShape(10, .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(context.isEmpty ? title : title + "\n" + context)
        .accessibilityLabel(title)
        .accessibilityValue(context)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(pinLabel)) { togglePin() }
        .contextMenu {
            Button("Open Chat") { session.show(.chat(thread.recordID)) }
            Button(pinLabel, systemImage: pinned ? "pin.slash" : "pin", action: togglePin)
                .disabled(!canPin)
            Button("Rename Chat…", systemImage: "pencil") {
                name = title
                renaming = true
            }
            .disabled(!presentation.connected)
            if let folder = HelixLocalFolder.chat(thread) {
                Button("Show Chat Files") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
            }
            Divider()
            Button("Delete Chat…", role: .destructive) { session.dialog = .deleteThread(thread) }
                .disabled(thread.isActive)
        }
        .alert("Rename Chat", isPresented: $renaming) {
            TextField("Chat name", text: $name)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                session.request("thread.rename", ["thread": thread.recordID, "title": name], key: "rename-" + thread.recordID)
            }
            .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name.unicodeScalars.count > 120)
        }
    }
}

@MainActor private struct HelixProjectRow: View {
    @ObservedObject var session: HelixSession
    let project: HelixObject
    let collapsed: Bool
    let toggle: () -> Void
    let create: () -> Void
    @State private var hover = false
    @State private var confirmTrust = false

    var body: some View {
        HStack(spacing: 2) {
            Button(action: toggle) {
                HStack(spacing: 9) {
                    HelixGlyph(.folder)
                        .frame(width: 18)
                        .foregroundStyle(Color.helixMuted)
                    Text(project.string("name")).lineLimit(1)
                    Spacer(minLength: 0)
                    if hover || collapsed {
                        HelixGlyph(collapsed ? .chevr : .chevd, size: 10)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.leading, 9)
                .frame(height: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(collapsed ? "Collapsed" : "Expanded")
            .help(project.string("path"))
            .accessibilityAction(named: "New Chat in Project") { if session.connected { create() } }
            HelixIconButton("plus", "New Chat in " + project.string("name"), size: 25, action: create)
                .foregroundStyle(Color.helixMuted)
                .opacity(hover ? 1 : 0)
                .disabled(!session.connected)
        }
        .background(hover ? Color.helixHover : .clear, in: HelixShape(10, .continuous))
        .onHover { hover = $0 }
        .contextMenu {
            Button("New Chat in Project", action: create).disabled(!session.connected)
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: project.string("path"))]) }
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
        .confirmationDialog("Trust “\(project.string("name"))”?", isPresented: $confirmTrust, titleVisibility: .visible) {
            Button("Trust Project") {
                session.request("project.trust", ["project": project.recordID, "trusted": true], key: "trust-" + project.recordID)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Tasks will edit the original folder directly, without a working copy to review first, and project code (build scripts, git hooks, .envrc) runs against it.")
        }
    }
}
