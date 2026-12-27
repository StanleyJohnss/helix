import SwiftUI
import UniformTypeIdentifiers

extension HelixSections { static let shared = HelixSections(root: Transport.root) }
extension HelixArchive { static let shared = HelixArchive(root: Transport.root) }

private extension UTType {
    static let helixChat = UTType(exportedAs: "org.helix.chat")
    static let helixHeading = UTType(exportedAs: "org.helix.heading")
}

extension HelixSidebarContent {
    @MainActor init(_ session: HelixSession, filter: String) {
        // Search and a hidden Needs You group must still show every chat in its usual place.
        let pending = HelixLayout.shared.isHidden("needs") ? [] : session.pendingThreadIDs
        self.init(projects: session.projects, threads: session.threads, sections: HelixSections.shared.all,
                  archived: HelixArchive.shared.chats(in: session.threads), filter: filter, pending: pending)
    }
}

private struct HelixListFrame: PreferenceKey {
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}

@MainActor struct HelixSidebarList: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var preferences = HelixSidebarPreferences.shared
    @ObservedObject private var sections = HelixSections.shared
    @ObservedObject private var layout = HelixLayout.shared
    @ObservedObject private var archive = HelixArchive.shared
    let filter: String
    let searchOpen: Bool
    let createChat: (_ project: String?, _ section: String?) -> Void
    @State private var foldedMatches = Set<String>()
    /// Projects that show all their chats, until Helix quits.
    @State private var whole = Set<String>()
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
    /// The section whose icon and color are open.
    @State private var styling: String?
    @Namespace private var chatPositions
    @Environment(\.helixWindowVisible) private var windowVisible
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var draggedHeading: String?
    @State private var dragged: String?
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
            session.failure = "Helix couldn’t save your sidebar layout. Nothing was changed."
        }
    }

    private func arranged(_ success: Bool) {
        if !success { session.failure = "Helix couldn’t save your sidebar layout. Nothing was changed." }
    }

    private func saved(_ success: Bool) {
        if !success { session.failure = "Helix couldn’t save your sections. Nothing was changed." }
    }

    /// The section whose name is typed in the row at the end of the sections.
    private var adding: Naming? { naming.flatMap { $0.section == nil ? $0 : nil } }

    private func addSection(for chat: String? = nil) { naming = Naming(chat: chat) }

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
            sections.afterPlacing(chat) { [weak session] in
                guard let session, session.connected, !session.restarting else { return }
                session.request("thread.pin", ["thread": chat, "pinned": false], key: "pin-" + chat)
            }
        }
        return success
    }

    var body: some View {
        let content = HelixSidebarContent(session, filter: filter)
        let order = layout.order(sections.all.map(\.id))
        // A search looks everywhere, and the shortcuts would only repeat it.
        let browsing = archive.browsing && !searching
        let shown = browsing ? [] : searching ? order.filter { !Self.shortcuts.contains($0) } : order.filter { !layout.isHidden($0) }
        let addAfter = shown.lastIndex { HelixLayout.Group(rawValue: $0) == nil }
        let hidden = order.filter { layout.isHidden($0) && !Self.shortcuts.contains($0) && !($0 == "pinned" && content.pinned.isEmpty) }
        GeometryReader { port in
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        // Sections come first, so the first one starts here.
                        if addAfter == nil, !browsing, !searching || adding != nil { add }
                        ForEach(Array(shown.enumerated()), id: \.element) { index, id in
                            group(id, content)
                            // A chat found by a search can ask for a new section too.
                            if index == addAfter, !searching || adding != nil { add }
                        }
                        if !searching && !browsing && !hidden.isEmpty {
                            HelixHiddenRow(count: hidden.count, news: news(hidden, content)) { layout.editing = true }
                                .padding(.top, 10)
                        }
                        if browsing || searching && !content.archived.isEmpty { archived(content) }
                        if searching && content.threads.isEmpty && content.archived.isEmpty && content.projects.isEmpty && content.sections.isEmpty {
                            empty("No matching chats, sections or projects.").padding(.top, 12)
                        }
                    }
                    .animation(windowVisible && !reduceMotion && !searching && !browsing ? HelixMotion.slide : nil,
                               value: session.pendingThreadIDs)
                    .padding(.bottom, 12)
                    .background(GeometryReader { list in
                        Color.clear.preference(key: HelixListFrame.self, value: list.frame(in: .named("sidebar")))
                    })
                }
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
        .overlay(alignment: .bottom) {
            HelixArchivedNote(session: session).padding(.bottom, 6)
        }
        .background(HelixEscapeKey(enabled: archive.browsing && !searchOpen && !session.settingsOpen
                                       && !HelixQuickOpenState.shared.presented) { archive.browsing = false })
        .disabled(session.stopped)
        .onChange(of: filter) { foldedMatches.removeAll() }
        .transformPreference(HelixKeepSidebarOpen.self) { $0 = $0 || naming != nil || styling != nil }
    }

    /// Search uses the underlying groups for both of these lists.
    private static let shortcuts: Set<String> = [HelixLayout.Group.needs.rawValue, HelixLayout.Group.running.rawValue]

    /// Hiding a group must not hide that something happened in it.
    private func news(_ hidden: [String], _ content: HelixSidebarContent) -> Bool {
        hidden.contains { id in
            let threads = switch HelixLayout.Group(rawValue: id) {
            case .pinned: content.pinned
            case .chats: content.chats
            case .projects: content.projects.flatMap(\.threads)
            default: content.sections.first { $0.id == id }?.threads ?? []
            }
            return threads.contains { waits($0) || session.hasUnreadResult($0) }
        }
    }

    /// The chat can't go on without the user.
    private func waits(_ thread: HelixObject) -> Bool {
        session.pendingThreadIDs.contains(thread.recordID)
    }

    private func runs(_ thread: HelixObject) -> Bool {
        ["running", "ready"].contains(thread.string("status")) && !waits(thread)
    }

    @ViewBuilder private func group(_ id: String, _ content: HelixSidebarContent) -> some View {
        switch HelixLayout.Group(rawValue: id) {
        case .needs:
            let threads = content.needs
            if !threads.isEmpty {
                header("Needs You", id, count: threads.count, counted: true)
                if !collapsed(id) {
                    ForEach(rows(threads, in: id)) { row($0.thread, content, request: true) }
                }
            }
        case .running:
            let threads = session.threads.filter(runs)
            if !threads.isEmpty {
                header("Running", id, count: threads.count, counted: true)
                if !collapsed(id) {
                    ForEach(rows(threads, in: id)) { row($0.thread, content, shortcut: true) }
                }
            }
        case .pinned:
            if !content.pinned.isEmpty {
                header("Pinned", id, count: content.pinned.count)
                if !collapsed(id) {
                    ForEach(rows(content.pinned, in: id)) { row($0.thread, content) }
                }
            }
        case .chats:
            // Nothing to show is worth saying only when there is nothing else.
            if !content.chats.isEmpty || (!searching && content.threads.isEmpty) {
                header("Chats", id, count: content.chats.count)
                if !collapsed(id) {
                    if content.chats.isEmpty { empty(content.archived.isEmpty ? "No chats yet" : "Your chats are in the archive") }
                    ForEach(rows(content.chats, in: id)) { row($0.thread, content).modifier(drop(id)) }
                }
            }
        case .projects:
            if !searching || !content.projects.isEmpty {
                header("Projects", id, count: content.projects.count)
                if !collapsed(id) {
                    ForEach(content.projects) { project in
                        HelixProjectRow(session: session, project: project.record, collapsed: collapsed(project.id), compact: layout.compact,
                                        toggle: { toggle(project.id) }, create: { createChat(project.id, nil) })
                            .modifier(drop(project.id))
                        if !collapsed(project.id) {
                            let brief = searching || whole.contains(project.id) ? project.threads
                                : HelixSidebarContent.brief(project.threads) { $0.isActive || waits($0) || $0.recordID == session.threadID }
                            ForEach(rows(brief, in: project.id)) { row($0.thread, content, project: false) }
                            more(project, shown: brief)
                        }
                    }
                }
            }
        case nil:
            if let section = content.sections.first(where: { $0.id == id }) {
                heading(section)
                if !collapsed(id) {
                    if section.threads.isEmpty {
                        empty(searching ? "No matching chats" : "Drag a chat here").modifier(drop(id))
                    }
                    ForEach(rows(section.threads, in: id)) { row($0.thread, content).modifier(drop(id)) }
                }
            }
        }
    }

    /// Opens the rest of a long project, so it can't push the others away.
    @ViewBuilder private func more(_ project: HelixSidebarContent.Project, shown: [HelixObject]) -> some View {
        let rest = project.threads.count - shown.count
        if rest > 0 {
            let ids = Set(shown.map(\.recordID))
            HelixMoreRow(project: project.id, title: "Show \(rest) More", compact: layout.compact,
                         news: project.threads.contains { !ids.contains($0.recordID) && session.hasUnreadResult($0) }) {
                whole.insert(project.id)
            }
        } else if !searching, whole.contains(project.id), project.threads.count > HelixSidebarContent.projectLimit + 1 {
            HelixMoreRow(project: project.id, title: "Show Less", compact: layout.compact, news: false) { whole.remove(project.id) }
        }
    }

    /// The archive in place of the list, or what a search found in it.
    @ViewBuilder private func archived(_ content: HelixSidebarContent) -> some View {
        let id = "archived", open = !searching || !foldedMatches.contains(id)
        if searching {
            HelixSectionHeader(id: id, title: "Archived", count: content.archived.count, counted: false, hidden: !open,
                               icon: .archive, color: .helixMuted, compact: layout.compact, toggle: { toggle(id) },
                               trailing: EmptyView())
                .padding(.top, layout.compact ? 7 : 10)
        } else {
            HStack {
                Text("Archived").font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.helixOutput)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                HelixIconButton("xmark", "Back to chats (Esc)", id: "archive.back",
                                hint: "Returns to the regular chat list.", size: 25) { archive.browsing = false }
                    .foregroundStyle(Color.helixMuted)
            }
            .padding(.leading, 9).padding(.trailing, 4).padding(.top, layout.compact ? 7 : 10)
            if content.archived.isEmpty {
                Text("Point at a chat and click the box to put it away here. A new message brings it back.")
                    .font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 9).padding(.top, 4)
            }
        }
        if open { ForEach(rows(content.archived, in: id)) { row($0.thread, content, away: true) } }
    }

    /// Groups with nothing in them, which the list leaves out.
    private var undrawn: Set<String> {
        let content = HelixSidebarContent(session, filter: "")
        var result = Set<String>()
        if content.needs.isEmpty { result.insert(HelixLayout.Group.needs.rawValue) }
        if !session.threads.contains(where: runs) { result.insert(HelixLayout.Group.running.rawValue) }
        if content.pinned.isEmpty { result.insert(HelixLayout.Group.pinned.rawValue) }
        if content.chats.isEmpty && !content.threads.isEmpty { result.insert(HelixLayout.Group.chats.rawValue) }
        return result
    }

    /// Moves, hides or arranges a group. Every group has these.
    @ViewBuilder private func arrange(_ id: String) -> some View {
        let ids = sections.all.map(\.id)
        let up = layout.neighbor(of: id, by: -1, sections: ids, empty: undrawn)
        let down = layout.neighbor(of: id, by: 1, sections: ids, empty: undrawn)
        Button("Move Up") { if let up { arranged(layout.move(id, to: up, sections: ids)) } }.disabled(up == nil)
        Button("Move Down") { if let down { arranged(layout.move(id, to: down, sections: ids)) } }.disabled(down == nil)
        Button("Hide Group") { arranged(layout.setHidden(id, true)) }
        Divider()
        Button("Customize Sidebar…") { layout.editing = true }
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
    private func row(_ thread: HelixObject, _ content: HelixSidebarContent, project: Bool = true,
                     shortcut: Bool = false, away: Bool = false, request: Bool = false) -> some View {
        let id = thread.recordID
        // A shortcut says where the chat lives.
        let home = shortcut || request ? sections.all.first { $0.chats.contains(id) }?.name : nil
        let element = HelixThreadRow(session: session, thread: thread,
                              projectName: home ?? (project ? content.projectNames[thread.string("project")] : nil), nested: !project,
                              shortcut: shortcut, archived: away, request: request, compact: layout.compact,
                              sections: sections.all.map { .init(id: $0.id, name: $0.name, current: $0.chats.contains(id)) },
                              assign: { section in place(id, unpin: section != nil) { sections.assign(id, to: section) } },
                              addSection: { addSection(for: id) })
            .equatable()
        // A move would cost an archived chat the place it returns to.
        return Group {
            if away { element } else {
                element
                    .matchedGeometryEffect(id: (shortcut ? "running/" : "chat/") + id, in: chatPositions,
                                           properties: .position, anchor: .topLeading)
                    .onDrag {
                        draggedHeading = nil
                        dragged = id
                        return provider(.helixChat, id)
                    }
            }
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

    /// Accepts a chat dragged from this list. Outside the sections it leaves its section.
    private func drop(_ id: String, heading: Bool = false) -> HelixSidebarDrop {
        HelixSidebarDrop(heading: heading, targeted: Binding { target == id } set: { over in
            if over { target = draggedHeading != nil || takes(id, dragged) ? id : nil } else if target == id { target = nil }
        }) {
            if let source = draggedHeading {
                draggedHeading = nil
                target = nil
                let ids = sections.all.map(\.id)
                guard heading, let index = layout.order(ids).firstIndex(of: id) else { return false }
                let success = layout.move(source, to: index, sections: ids)
                arranged(success)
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
                HStack(spacing: 2) {
                    HelixAddRow(id: "addSection", title: "Add Section") { addSection() }
                    HelixIconButton("slider.horizontal.3", "Customize Sidebar", id: "sidebar.customize",
                                    hint: "Choose, reorder or hide groups in the sidebar.",
                                    size: 26) { layout.editing = true }
                        .foregroundStyle(Color.helixMuted)
                }
                .padding(.trailing, 3)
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

    @ViewBuilder private func heading(_ section: HelixSidebarContent.Section) -> some View {
        if let naming, naming.section == section.id {
            field(naming, name: section.name) { saved(sections.rename(section.id, to: $0)) }
                .padding(.top, 10)
        } else {
            header(section.name, section.id, count: section.threads.count,
                   icon: HelixSectionLook.icon(section.icon), color: HelixSectionLook.color(section.color), edit: { styling = section.id }) {
                HelixIconButton("plus", "New Chat in " + section.name, id: "sidebar.newInSection.\(section.id)",
                                hint: "Opens a draft in this section.", size: 25) { createChat(nil, section.id) }
                    .disabled(!session.connected)
            }
            .contextMenu {
                Button("New Chat in Section") { createChat(nil, section.id) }.disabled(!session.connected)
                Button("Rename Section", systemImage: "pencil") { naming = Naming(section: section.id) }
                Button("Icon and Color…") { styling = section.id }
                Divider()
                arrange(section.id)
                Divider()
                Button("Remove Section") { saved(sections.remove(section.id)) }
            }
            .popover(isPresented: Binding { styling == section.id } set: { if !$0, styling == section.id { styling = nil } },
                     arrowEdge: .trailing) { HelixSectionStyle(id: section.id) }
        }
    }

    private func header(_ title: String, _ id: String, count: Int, counted: Bool = false) -> some View {
        let marker = layout.marker(id)
        return header(title, id, count: count, counted: counted,
                      color: HelixSectionLook.color(marker), marked: marker != nil) {
            if id == "projects" {
                HelixIconButton("plus", "New Project…", id: "sidebar.newProject",
                                hint: "Opens the project form.", size: 25) { session.dialog = .newProject }
                    .disabled(!session.connected)
            }
        }
        .contextMenu {
            Menu("Section Color") {
                Button("No Color") { arranged(layout.mark(id, color: nil)) }
                ForEach(HelixSectionLook.hues, id: \.self) { hue in
                    Button(HelixSectionLook.colorName(hue)) { arranged(layout.mark(id, color: hue)) }
                }
            }
            arrange(id)
        }
    }

    private func header<Trailing: View>(_ title: String, _ id: String, count: Int, counted: Bool = false,
                                        icon: HelixIcon? = nil, color: Color = .helixMuted,
                                        marked: Bool = false, edit: (() -> Void)? = nil, @ViewBuilder trailing: () -> Trailing) -> some View {
        HelixSectionHeader(id: id, title: title, count: count, counted: counted, hidden: collapsed(id), icon: icon, color: color, marked: marked, edit: edit,
                           compact: layout.compact, toggle: { toggle(id) }, trailing: trailing())
            .padding(.top, layout.compact ? 7 : 10)
            .onDrag {
                dragged = nil
                draggedHeading = id
                return provider(.helixHeading, id)
            }
            .modifier(drop(id, heading: true))
    }
}

/// Only headings accept a group reorder. Rows accept chats as before.
private struct HelixSidebarDrop: ViewModifier {
    let heading: Bool
    @Binding var targeted: Bool
    let accept: () -> Bool

    func body(content: Content) -> some View {
        content
            .background(targeted ? Color.helixSidebarMint.opacity(0.14) : .clear)
            .onDrop(of: heading ? [.helixChat, .helixHeading] : [.helixChat], isTargeted: $targeted) { _ in accept() }
    }
}
