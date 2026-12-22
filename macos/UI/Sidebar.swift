import SwiftUI
import UniformTypeIdentifiers

extension HelixSections { static let shared = HelixSections(root: Transport.root) }

private extension UTType {
    static let helixChat = UTType(exportedAs: "org.helix.chat")
    static let helixHeading = UTType(exportedAs: "org.helix.heading")
}

extension HelixSidebarContent {
    @MainActor init(_ session: HelixSession, filter: String) {
        let store = HelixSections.shared
        let pending = Set((session.questions + session.approvals).map { $0.string("thread") })
        self.init(projects: session.projects, threads: session.threads, sections: store.all,
                  filter: filter, layout: store.layout, pending: pending)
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
        ["needs", "pinned", "projects", "chats"].contains(id) || UUID(uuidString: id) != nil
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

/// The text field for a section's name, in the place where the name will be.
private struct HelixSectionField: View {
    @State var name: String
    let commit: (String) -> Void
    let cancel: () -> Void
    @State private var done = false
    @FocusState private var focused: Bool

    var body: some View {
        TextField("Section name", text: $name)
            .textFieldStyle(.plain)
            .font(.system(size: 12, weight: .semibold))
            .focused($focused)
            .onSubmit { finish(true) }
            .onExitCommand { finish(false) }
            // Clicking elsewhere keeps what was typed, as in Finder.
            .onChange(of: focused) { _, now in if !now { finish(true) } }
            .onAppear { DispatchQueue.main.async { focused = true } }
            // So does anything that takes the field away.
            .onDisappear { finish(true) }
            .padding(.horizontal, 8)
            .frame(height: 28)
            .background(Color.helixCanvas, in: HelixShape(7, .continuous))
            .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixMint, lineWidth: 1))
    }

    private func finish(_ keep: Bool) {
        guard !done else { return }
        done = true
        if keep { commit(name) } else { cancel() }
    }
}

@MainActor struct HelixSidebarList: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var preferences = HelixSidebarPreferences.shared
    @ObservedObject private var sections = HelixSections.shared
    let filter: String
    @Binding var archive: Bool
    let createChat: (_ project: String?, _ section: String?) -> Void
    @State private var foldedMatches = Set<String>()
    @State private var moreAbove = false
    @State private var moreBelow = false
    /// The name being typed. Each request has its own identity, so a field that
    /// closes late can't close the one that replaced it.
    private struct Naming: Equatable {
        let id = UUID()
        /// Nil for a new section.
        var section: String?
        /// The chat that asked for a new section and moves into it.
        var chat: String?
    }
    @State private var naming: Naming?
    @State private var coloring: String?
    @State private var dragged: String?
    @State private var draggedHeading: String?
    @State private var target: String?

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

    private func saved(_ success: Bool) {
        if !success { session.failure = "Helix couldn’t save your sections. Nothing was changed." }
    }

    /// The section whose name is typed in the row at the end of the sections.
    private var adding: Naming? { naming.flatMap { $0.section == nil ? $0 : nil } }

    private func addSection(for chat: String? = nil) {
        archive = false
        naming = Naming(chat: chat)
    }

    private func field(_ request: Naming, name: String, save: @escaping (String) -> Void) -> some View {
        func close() { if naming == request { naming = nil } }
        return HelixSectionField(name: name) { name in
            save(name)
            close()
        } cancel: { close() }
        .id(request.id)
    }

    /// Changes the section of a chat. A pin would keep the chat in Pinned and
    /// the move would seem lost, so it goes too.
    @discardableResult
    private func place(_ chat: String?, unpin: Bool = true, _ save: () -> Bool) -> Bool {
        let pinned = unpin && session.threads.contains { $0.recordID == chat && $0.flag("pinned") }
        if pinned, !session.connected {
            session.failure = "Helix is disconnected, so a pinned chat can’t be moved. Nothing was changed."
            return false
        }
        let success = save()
        saved(success)
        if success, pinned, let chat {
            session.request("thread.pin", ["thread": chat, "pinned": false], key: "pin-" + chat)
        }
        return success
    }

    var body: some View {
        let content = HelixSidebarContent(session, filter: filter)
        GeometryReader { port in
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        if !archive {
                            ForEach(items(content), id: \.self) { id in
                                if id == "add" {
                                    add
                                } else {
                                    group(id, content)
                                }
                            }
                            if searching && content.visible.isEmpty && content.archived.isEmpty {
                                empty("No matching chats, sections or projects.").padding(.top, 12)
                            }
                        }
                        if archive || (searching && !content.archived.isEmpty) {
                            archiveRows(content)
                        }
                    }
                    .padding(.bottom, 12)
                    .background(GeometryReader { list in
                        Color.clear.preference(key: HelixListFrame.self, value: list.frame(in: .named("sidebar")))
                    })
                }
                .id(archive)
                .onChange(of: adding) { _, open in
                    // The request can come from a chat far below the field.
                    if open != nil { scroll.scrollTo("add-section", anchor: .center) }
                }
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

    private func items(_ content: HelixSidebarContent) -> [String] {
        var ids = content.visible
        if !searching || adding != nil {
            let after = content.sections.last?.id ?? "pinned"
            let index = ids.firstIndex(of: after).map { $0 + 1 } ?? (ids.first == "needs" ? 1 : 0)
            ids.insert("add", at: index)
        }
        return ids
    }

    @ViewBuilder private func archiveRows(_ content: HelixSidebarContent) -> some View {
        HStack(spacing: 5) {
            if archive {
                HelixIconButton("chevron.left", "Back to Chats", size: 24) { archive = false }
            }
            Text("Archived Chats").font(.system(size: 12, weight: .semibold)).accessibilityAddTraits(.isHeader)
            Spacer()
            Text(content.archived.count.formatted()).font(.system(size: 11)).monospacedDigit()
        }
        .foregroundStyle(Color.helixOutput).padding(.horizontal, archive ? 4 : 9).frame(height: 28).padding(.top, 10)
        if content.archived.isEmpty { empty(searching ? "No matching chats" : "No archived chats") }
        ForEach(rows(content.archived, in: "archive")) { row($0.thread, content) }
    }

    @ViewBuilder private func group(_ id: String, _ content: HelixSidebarContent) -> some View {
        let visible = content.visible
        switch id {
        case "needs", "pinned":
            let chats = id == "needs" ? content.needs : content.pinned
            header(id == "needs" ? "Needs you" : "Pinned", id, count: chats.count, visible: visible)
            if !collapsed(id) {
                ForEach(rows(chats, in: id)) { row($0.thread, content) }
            }
        case "projects":
            header("Projects", id, count: content.projects.count, visible: visible)
            if !collapsed(id) {
                if content.projects.isEmpty { empty("No projects yet") }
                ForEach(content.projects) { project in
                    HelixProjectRow(session: session, project: project.record, collapsed: collapsed(project.id),
                                    toggle: { toggle(project.id) }, create: { createChat(project.id, nil) })
                        .modifier(drop(project.id))
                    if !collapsed(project.id) {
                        ForEach(rows(project.threads, in: project.id)) { row($0.thread, content, project: false) }
                    }
                }
            }
        case "chats":
            header("Chats", id, count: content.chats.count, visible: visible)
            if !collapsed(id) {
                if content.chats.isEmpty { empty("No chats yet").modifier(drop(id)) }
                ForEach(rows(content.chats, in: id)) { row($0.thread, content).modifier(drop(id)) }
            }
        default:
            if let section = content.sections.first(where: { $0.id == id }) {
                if let naming, naming.section == id {
                    field(naming, name: section.name) { saved(sections.rename(id, to: $0)) }.padding(.top, 10)
                } else {
                    header(section.name, id, count: section.threads.count, visible: visible, custom: true)
                }
                if !collapsed(id) {
                    if section.threads.isEmpty {
                        empty(searching ? "No matching chats" : "Drag a chat here").modifier(drop(id))
                    }
                    ForEach(rows(section.threads, in: id)) { row($0.thread, content).modifier(drop(id)) }
                }
            }
        }
    }

    /// A row is identified by its place too. A lazy stack that sees the same
    /// chat leave one group and enter another keeps the old row and stops
    /// updating it.
    private struct Row: Identifiable {
        let id: String
        let thread: HelixObject
    }

    private func rows(_ threads: [HelixObject], in place: String) -> [Row] {
        threads.map { Row(id: place + "/" + $0.recordID, thread: $0) }
    }

    /// `project` is false where the row already sits under its project.
    private func row(_ thread: HelixObject, _ content: HelixSidebarContent, project: Bool = true) -> some View {
        let id = thread.recordID
        return HelixThreadRow(session: session, thread: thread,
                              projectName: project ? content.projectNames[thread.string("project")] : nil, nested: !project,
                              archived: sections.layout.archived.contains(id),
                              sections: sections.all.map { .init(id: $0.id, name: $0.name, current: $0.chats.contains(id)) },
                              assign: { section in place(id, unpin: section != nil) { sections.assign(id, to: section) } },
                              addSection: { addSection(for: id) })
            .equatable()
            .onDrag {
                dragged = id
                draggedHeading = nil
                return provider(.helixChat, id)
            }
    }

    private func provider(_ type: UTType, _ id: String) -> NSItemProvider {
        let provider = NSItemProvider()
        provider.registerDataRepresentation(forTypeIdentifier: type.identifier, visibility: .ownProcess) { done in
            done(Data(id.utf8), nil)
            return nil
        }
        return provider
    }

    /// Outside a section a chat has one place, so only that place takes it.
    private func takes(_ id: String, _ chat: String?) -> Bool {
        guard let chat, let thread = session.threads.first(where: { $0.recordID == chat }) else { return false }
        if sections.all.contains(where: { $0.id == id }) { return true }
        let project = thread.string("project")
        return id == "chats" ? project.isEmpty : !project.isEmpty && (id == "projects" || id == project)
    }

    /// Headers accept reordering too. Chat drops keep the existing rules for
    /// project and section membership.
    private func drop(_ id: String, visible: [String] = []) -> HelixSidebarDrop {
        HelixSidebarDrop(heading: !visible.isEmpty, targeted: Binding { target == id } set: { over in
            if over {
                target = draggedHeading != nil || takes(id, dragged) ? id : nil
            } else if target == id { target = nil }
        }) {
            if let source = draggedHeading {
                draggedHeading = nil
                target = nil
                let success = sections.move(source, onto: id, visible: visible)
                saved(success)
                return success
            }
            let chat = dragged
            dragged = nil
            // The row under the pointer can be gone before it reports the exit.
            target = nil
            guard let chat, takes(id, chat) else { return false }
            let section = sections.all.first { $0.id == id }?.id
            return place(chat) { sections.assign(chat, to: section) }
        }
    }

    @ViewBuilder private var add: some View {
        Group {
            if let adding {
                field(adding, name: "") { name in
                    // An empty name makes no section, so the chat stays too.
                    guard HelixSections.clean(name) != nil else { return }
                    place(adding.chat) { sections.add(name, chat: adding.chat) }
                }
            } else {
                HelixAddRow(title: "Add Section") { addSection() }
            }
        }
        .padding(.top, 10)
        .id("add-section")
    }

    private func empty(_ label: String) -> some View {
        Text(label).font(.system(size: 12)).foregroundStyle(Color.helixMuted)
            .padding(.leading, HelixThreadRow.inset)
            .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
            .contentShape(Rectangle())
    }

    private func header(_ title: String, _ id: String, count: Int, visible: [String], custom: Bool = false) -> some View {
        let marker = sections.marker(id)
        return HelixSectionHeader(title: title, count: count, hidden: collapsed(id), marker: marker,
                                  editColor: { coloring = id }, toggle: { toggle(id) }) {
            if id == "projects" {
                HelixIconButton("plus", "New Project…", size: 25) { session.dialog = .newProject }
                    .disabled(!session.connected)
            } else if custom {
                HelixIconButton("plus", "New Chat in " + title, size: 25) { createChat(nil, id) }
                    .disabled(!session.connected)
            }
        }
        .onDrag {
            dragged = nil
            draggedHeading = id
            return provider(.helixHeading, id)
        }
        .contextMenu {
            if custom {
                Button("New Chat in Section") { createChat(nil, id) }.disabled(!session.connected)
                Button("Rename Section", systemImage: "pencil") { naming = Naming(section: id) }
                Divider()
            }
            Button("Section Color…") { coloring = id }
            if let index = visible.firstIndex(of: id) {
                Button("Move Up") { saved(sections.move(id, onto: visible[index - 1], visible: visible)) }
                    .disabled(index == 0)
                Button("Move Down") { saved(sections.move(id, onto: visible[index + 1], visible: visible)) }
                    .disabled(index == visible.count - 1)
            }
            if custom {
                Divider()
                Button("Remove Section") { saved(sections.remove(id)) }
            }
        }
        .popover(isPresented: Binding(get: { coloring == id }, set: { if !$0 && coloring == id { coloring = nil } }),
                 arrowEdge: .trailing) {
            HStack(spacing: 3) {
                ForEach(HelixSectionColor.allCases, id: \.self) { choice in
                    Button {
                        coloring = nil
                        saved(sections.mark(id, with: choice))
                    } label: {
                        ZStack {
                            if choice == .unmarked {
                                Image(systemName: "nosign").font(.system(size: 15)).foregroundStyle(Color.helixMuted)
                            } else {
                                Circle().fill(choice.color).frame(width: 16, height: 16)
                            }
                            if marker == choice {
                                Circle().strokeBorder(Color.helixConversation, lineWidth: 1.5).frame(width: 22, height: 22)
                            }
                        }
                        .frame(width: 26, height: 26).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).help(choice.label).accessibilityLabel(choice.label)
                    .accessibilityAddTraits(marker == choice ? .isSelected : [])
                }
            }
            .padding(10).background(Color.helixPopover)
        }
        .modifier(drop(id, visible: visible))
        .padding(.top, 10)
    }
}

/// Only headings can take a dragged heading.
private struct HelixSidebarDrop: ViewModifier {
    let heading: Bool
    @Binding var targeted: Bool
    let accept: () -> Bool

    func body(content: Content) -> some View {
        content
            .background(targeted ? Color.helixMint.opacity(0.14) : .clear)
            .onDrop(of: heading ? [.helixChat, .helixHeading] : [.helixChat], isTargeted: $targeted) { _ in accept() }
    }
}

private struct HelixSectionHeader<Trailing: View>: View {
    let title: String
    let count: Int
    let hidden: Bool
    let marker: HelixSectionColor
    let editColor: () -> Void
    let toggle: () -> Void
    @ViewBuilder let trailing: () -> Trailing
    @State private var hover = false

    var body: some View {
        HStack(spacing: 2) {
            if marker != .unmarked {
                Button(action: editColor) {
                    Circle().fill(marker.color).frame(width: 7, height: 7)
                        .frame(width: 22, height: 26).contentShape(Rectangle())
                }
                .buttonStyle(.plain).help("Section Color…")
                .accessibilityLabel("Section Color").accessibilityValue(marker.label)
            }
            Button(action: toggle) {
                HStack(spacing: 5) {
                    Text(verbatim: title).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        .textCase(HelixStyle.current.capitals ? .uppercase : nil)
                        .tracking(HelixStyle.current.capitals ? 0.8 : 0)
                    HelixGlyph(.chevd, size: 10)
                        .rotationEffect(.degrees(hidden ? -90 : 0))
                        .helixMotion(HelixMotion.quick, value: hidden)
                        .foregroundStyle(Color.helixMuted)
                        .opacity(hover || hidden ? 1 : 0)
                    Spacer(minLength: 0)
                    if hidden && count > 0 {
                        Text(count.formatted()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
                    }
                }
                .padding(.leading, marker == .unmarked ? 9 : 0)
                .frame(height: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityValue(hidden ? "Collapsed" : "Expanded")
            .accessibilityAddTraits(.isHeader)
            .help((hidden ? "Show " : "Hide ") + title + " · Drag to reorder")
            trailing().foregroundStyle(Color.helixMuted)
        }
        .padding(.trailing, 4)
        .foregroundStyle(Color.helixOutput)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
    }
}

/// A quiet row that makes something new in the list.
private struct HelixAddRow: View {
    let title: String
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                HelixGlyph(.plus, size: 14).frame(width: 20)
                Text(title).font(.system(size: 12))
                Spacer(minLength: 0)
            }
            .foregroundStyle(hover ? Color.helixConversation : .helixMuted)
            .padding(.horizontal, 9)
            .frame(height: 28)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help("Group chats by what they are about")
    }
}

@MainActor private struct HelixThreadRow: View, Equatable {
    // The list observes the session. A stream delta in one chat shouldn't
    // invalidate every other button, context menu and running indicator.
    struct Destination: Equatable, Identifiable {
        let id, name: String
        let current: Bool
    }
    private struct Presentation: Equatable {
        let id, title, status: String
        let projectName, prompt: String?
        let sections: [Destination]
        let nested, archived, pinned, selected, unread, connected, pinning: Bool
        var question: Bool { prompt != nil }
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
    @State private var name = ""

    init(session: HelixSession, thread: HelixObject, projectName: String?, nested: Bool, archived: Bool, sections: [Destination],
         assign: @escaping (String?) -> Void, addSection: @escaping () -> Void) {
        self.session = session
        self.thread = thread
        self.assign = assign
        self.addSection = addSection
        let id = thread.recordID
        let prompt = session.preferredQuestion(in: id).map { $0.rows("items").first?.string("title") ?? "Question pending" }
        presentation = Presentation(
            id: id, title: thread.string("title", "New Chat"), status: thread.string("status"),
            projectName: projectName, prompt: prompt ?? (session.hasApproval(in: id) ? "Approval pending" : nil),
            sections: sections, nested: nested, archived: archived, pinned: thread.flag("pinned"),
            selected: id == session.threadID,
            unread: session.hasUnreadResult(thread), connected: session.connected,
            pinning: session.working.contains("pin-" + id),
            agents: (thread["agents"] as? [NSNumber])?.map(\.intValue) ?? [], wake: thread.number("wake_at")
        )
    }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.session === rhs.session && lhs.presentation == rhs.presentation
    }

    private var archiveLabel: String { presentation.archived ? "Restore Chat" : "Archive Chat" }
    private var archiveIcon: String { presentation.archived ? "arrow.uturn.backward" : "archivebox" }

    private func toggleArchive() {
        if !HelixSections.shared.archive(thread.recordID, archived: !presentation.archived) {
            session.failure = "Helix couldn’t save the archive. Nothing was changed."
        }
    }

    private var pinned: Bool { presentation.pinned }
    private var pinLabel: String { pinned ? "Unpin Chat" : "Pin Chat" }
    private var pinKey: String { "pin-" + thread.recordID }
    private var canPin: Bool { presentation.connected && !presentation.pinning }

    private func togglePin() {
        guard canPin else { return }
        session.request("thread.pin", ["thread": thread.recordID, "pinned": !pinned], key: pinKey)
    }

    /// The state has its own column in front of the title, so the list can be
    /// scanned for work. Never color a waiting chat as if it were busy.
    @ViewBuilder private var mark: some View {
        if presentation.question || thread.isActive {
            HelixStrand(state: presentation.question ? .ask : HelixState(presentation.status))
        } else if presentation.unread {
            Circle().fill(presentation.selected && HelixStyle.current.inks ? Color.helixRowSelectionMark : .helixMint)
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

    var body: some View {
        let title = presentation.title
        let selected = presentation.selected
        let question = presentation.question
        let unread = presentation.unread
        let state = presentation.prompt ?? (thread.isActive ? "Active" : unread ? "New result" : nil)
        let context = [presentation.projectName, state].compactMap { $0 }.joined(separator: " · ")
        Button {
            if let open = session.preferredQuestion(in: thread.recordID) { session.showQuestion(open) }
            else { session.show(.chat(thread.recordID)) }
        } label: {
            HStack(spacing: 6) {
                // The column stays when there is nothing to report.
                ZStack { mark }.frame(width: 20)
                Text(verbatim: title)
                    .lineLimit(1)
                    .fontWeight(question || selected || unread ? .medium : .regular)
                Spacer(minLength: 0)
                if !hover, let prompt = presentation.prompt {
                    Text(verbatim: prompt).lineLimit(1).font(.system(size: 11))
                        .foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                        .frame(maxWidth: 100, alignment: .trailing).accessibilityHidden(true)
                } else if !hover, let project = presentation.projectName {
                    Text(verbatim: project)
                        .font(.system(size: 11)).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 72).fixedSize(horizontal: true, vertical: false)
                        .accessibilityHidden(true)
                }
                if !hover && !question { detail.fixedSize().layoutPriority(1).accessibilityHidden(true) }
            }
                .helixMotion(value: presentation.agents)
                .padding(.leading, presentation.nested ? 21 : 9).padding(.trailing, hover ? 58 : 9)
                .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixConversation)
                .environment(\.helixOnSelection, selected && HelixStyle.current.inks ? .helixRowSelectionInk : nil)
                .background(selected ? Color.helixRowSelection : hover ? .helixHover : .clear,
                            in: HelixShape(7, .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(context.isEmpty ? title : title + "\n" + context)
        .accessibilityLabel(title)
        .accessibilityValue(context)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(pinLabel)) { togglePin() }
        .accessibilityAction(named: Text(archiveLabel)) { toggleArchive() }
        .overlay(alignment: .trailing) {
            if hover {
                HStack(spacing: 1) {
                    Menu { actions } label: {
                        Image(systemName: "ellipsis").font(.system(size: 13, weight: .semibold))
                            .frame(width: 25, height: 25).contentShape(Rectangle())
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .help("More Actions").accessibilityLabel("More Actions")
                    HelixIconButton(archiveIcon, archiveLabel, size: 25, action: toggleArchive)
                }
                .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixControl)
                .padding(.trailing, 3)
            }
        }
        .onHover { hover = $0 }
        .contextMenu { actions }
        .alert("Rename Chat", isPresented: $renaming) {
            TextField("Chat name", text: $name)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                session.request("thread.rename", ["thread": thread.recordID, "title": name], key: "rename-" + thread.recordID)
            }
            .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name.unicodeScalars.count > 120)
        }
    }

    @ViewBuilder private var actions: some View {
        Button("Open Chat") { session.show(.chat(thread.recordID)) }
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
        Button("Rename Chat…", systemImage: "pencil") {
            name = presentation.title
            renaming = true
        }
        .disabled(!presentation.connected)
        if let folder = HelixLocalFolder.chat(thread) {
            Button("Show Chat Files") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
        }
        Divider()
        Button(archiveLabel, systemImage: archiveIcon, action: toggleArchive)
        Button("Delete Chat…", role: .destructive) { session.dialog = .deleteThread(thread) }
            .disabled(thread.isActive)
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
        .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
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
