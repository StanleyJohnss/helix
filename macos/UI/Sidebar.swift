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

/// Keep only disclosure IDs in local UI storage. Transport.root is private
/// to the test instance in the fixture build, including across relaunches.
@MainActor final class HelixSidebarPreferences: ObservableObject {
    static let shared = HelixSidebarPreferences()

    @Published private var collapsed: Set<String>
    private lazy var persistence = HelixPreference(collapsed.sorted())
    private let file: URL

    init() {
        file = Transport.root.appendingPathComponent("sidebar.json")
        let saved = try? JSONDecoder().decode([String].self, from: Data(contentsOf: file))
        collapsed = Set((saved ?? []).filter(Self.valid))
    }

    private static func valid(_ id: String) -> Bool {
        HelixLayout.Group(rawValue: id) != nil || UUID(uuidString: id) != nil
    }

    func isCollapsed(_ id: String) -> Bool { collapsed.contains(id) }

    @discardableResult
    func toggle(_ id: String) -> Bool {
        guard Self.valid(id) else { return false }
        let next = collapsed.symmetricDifference([id])
        persistence.save(next.sorted(), to: file) { [weak self] previous in self?.collapsed = Set(previous) }
        collapsed = next
        return true
    }
}

private struct HelixListFrame: PreferenceKey {
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}

/// The text field for a section's name, in the place where the name will be.
struct HelixSectionField: View {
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
    @ObservedObject private var layout = HelixLayout.shared
    @ObservedObject private var archive = HelixArchive.shared
    let filter: String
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
        .background(HelixEscapeKey(enabled: archive.browsing && !searching && !session.settingsOpen
                                       && !HelixQuickOpenState.shared.presented) { archive.browsing = false })
        .disabled(session.stopped)
        .onChange(of: filter) { foldedMatches.removeAll() }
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
            HelixMoreRow(title: "Show \(rest) More", compact: layout.compact,
                         news: project.threads.contains { !ids.contains($0.recordID) && session.hasUnreadResult($0) }) {
                whole.insert(project.id)
            }
        } else if !searching, whole.contains(project.id), project.threads.count > HelixSidebarContent.projectLimit + 1 {
            HelixMoreRow(title: "Show Less", compact: layout.compact, news: false) { whole.remove(project.id) }
        }
    }

    /// The archive in place of the list, or what a search found in it.
    @ViewBuilder private func archived(_ content: HelixSidebarContent) -> some View {
        let id = "archived", open = !searching || !foldedMatches.contains(id)
        if searching {
            HelixSectionHeader(title: "Archived", count: content.archived.count, counted: false, hidden: !open,
                               icon: .archive, color: .helixMuted, compact: layout.compact, toggle: { toggle(id) },
                               trailing: EmptyView())
                .padding(.top, layout.compact ? 7 : 10)
        } else {
            HStack {
                Text("Archived").font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.helixOutput)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                HelixIconButton("xmark", "Back to chats (Esc)", size: 25) { archive.browsing = false }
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
                    HelixAddRow(title: "Add Section") { addSection() }
                    HelixIconButton("slider.horizontal.3", "Customize Sidebar", size: 26) { layout.editing = true }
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
                HelixIconButton("plus", "New Chat in " + section.name, size: 25) { createChat(nil, section.id) }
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
                HelixIconButton("plus", "New Project…", size: 25) { session.dialog = .newProject }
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
        HelixSectionHeader(title: title, count: count, counted: counted, hidden: collapsed(id), icon: icon, color: color, marked: marked, edit: edit,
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
            .background(targeted ? Color.helixMint.opacity(0.14) : .clear)
            .onDrop(of: heading ? [.helixChat, .helixHeading] : [.helixChat], isTargeted: $targeted) { _ in accept() }
    }
}

private struct HelixSectionHeader<Trailing: View>: View {
    let title: String
    let count: Int
    /// The number matters even while the rows are shown.
    let counted: Bool
    let hidden: Bool
    let icon: HelixIcon?
    let color: Color
    var marked = false
    var edit: (() -> Void)? = nil
    let compact: Bool
    let toggle: () -> Void
    let trailing: Trailing
    @State private var hover = false

    var body: some View {
        HStack(spacing: 2) {
            if let edit {
                Button(action: edit) {
                    HelixSectionMark(icon: icon, color: color).frame(width: 20, height: 22).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Name, icon and color of " + title)
                .padding(.leading, 9)
            }
            Button(action: toggle) {
                HStack(spacing: 5) {
                    if edit == nil && (marked || icon != nil) {
                        HelixSectionMark(icon: icon, color: color).frame(width: 20).padding(.trailing, 1)
                    }
                    Text(verbatim: title).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        .textCase(HelixStyle.current.capitals ? .uppercase : nil)
                        .tracking(HelixStyle.current.capitals ? 0.8 : 0)
                    if counted && !hidden {
                        Text(count.formatted()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
                    }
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
                .padding(.leading, edit == nil ? 9 : 4)
                .frame(height: compact ? 24 : 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(counted ? "\(title), \(count)" : title)
            .accessibilityValue(hidden ? "Collapsed" : "Expanded")
            .accessibilityAddTraits(.isHeader)
            .help((hidden ? "Show " : "Hide ") + title)
            trailing.foregroundStyle(Color.helixMuted)
        }
        .padding(.trailing, 4)
        .foregroundStyle(Color.helixOutput)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
    }
}

/// Says that some groups are out of sight, and whether to look.
private struct HelixHiddenRow: View {
    let count: Int
    let news: Bool
    let action: () -> Void

    var body: some View {
        HelixAddRow(title: "\(count) hidden \(count == 1 ? "group" : "groups")", icon: .lid, help: "Show or hide groups", action: action)
            .overlay(alignment: .trailing) {
                if news { Circle().fill(Color.helixMint).frame(width: 7, height: 7).padding(.trailing, 13).allowsHitTesting(false) }
            }
            .accessibilityValue(news ? "Something new" : "")
    }
}

/// A quiet row that makes something new in the list.
struct HelixAddRow: View {
    let title: String
    var icon = HelixIcon.plus
    var help = "Group chats by what they are about"
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                HelixGlyph(icon, size: 14).frame(width: 20)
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
        .help(help)
    }
}

/// Shows or folds the rest of a project's chats.
private struct HelixMoreRow: View {
    let title: String
    let compact: Bool
    let news: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Text(title).font(.system(size: 12))
                Spacer(minLength: 0)
                if news { Circle().fill(Color.helixMint).frame(width: 7, height: 7) }
            }
            .foregroundStyle(hover ? Color.helixConversation : .helixMuted)
            // Lines up with the titles above.
            .padding(.leading, 47).padding(.trailing, 13)
            .frame(height: compact ? 25 : 30)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityValue(news ? "New result" : "")
    }
}

/// Says what was just put away and brings it back.
@MainActor struct HelixArchivedNote: View {
    let session: HelixSession
    @ObservedObject private var archive = HelixArchive.shared

    var body: some View {
        ZStack { if let recent = archive.recent { note(recent) } }
            .helixMotion(HelixMotion.quick, value: archive.recent)
    }

    private func title(_ recent: HelixArchive.Recent) -> String {
        if session.threads.contains(where: { recent.chats.contains($0.recordID) && $0["worktree"] is HelixObject }) {
            return recent.chats.count == 1 ? "Archived. Worktree kept." : "Archived \(recent.chats.count). Worktrees kept."
        }
        return recent.chats.count == 1 ? "Archived “\(recent.title)”" : "Archived \(recent.chats.count) chats"
    }

    private func note(_ recent: HelixArchive.Recent) -> some View {
        let title = title(recent)
        return HStack(spacing: 8) {
            Text(verbatim: title).lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            Button("Undo") { session.unarchive(recent.chats, open: recent.open) }
                .buttonStyle(.plain).fontWeight(.semibold).foregroundStyle(Color.helixMint)
                .padding(.vertical, 6).contentShape(Rectangle())
        }
        .font(.system(size: 12)).foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 12)
        .frame(height: 36)
        .background(Color.helixSurface, in: HelixShape(8, .continuous))
        .overlay(HelixShape(8, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
        .transition(.opacity)
        .onHover { archive.held = $0 }
        .onDisappear { archive.held = false }
        .onChange(of: title, initial: true) { AccessibilityNotification.Announcement(title).post() }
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
        } else if request {
            prompt = session.approvals.first { $0.string("thread") == id }?.string("title") ?? "Approval needed"
        } else {
            prompt = nil
        }
        presentation = Presentation(
            id: id, title: thread.string("title", "New Chat"), status: thread.string("status"),
            projectName: projectName, prompt: prompt, sections: sections, nested: nested, compact: compact, pinned: thread.flag("pinned"),
            archived: archived,
            // Only the chat's own place is marked as open.
            selected: !shortcut && id == session.threadID,
            question: question != nil || session.hasApproval(in: id),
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

    /// Shown under the pointer. The keyboard and VoiceOver have the menu and
    /// the named actions instead.
    private var buttons: some View {
        HStack(spacing: 0) {
            Menu { actions } label: {
                HelixGlyph("ellipsis", size: 14).frame(width: 24, height: 24).contentShape(Rectangle())
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            .help("Pin, move, rename or delete")
            .accessibilityLabel("More for " + presentation.title)
            if canArchive {
                HelixIconButton(presentation.archived ? "arrow.up.to.line" : "archivebox", archiveLabel, size: 24, action: toggleArchive)
            }
        }
        .foregroundStyle(presentation.selected ? Color.helixRowSelectionMark : .helixMuted)
        .padding(.trailing, 4)
    }

    var body: some View {
        let title = presentation.title
        let selected = presentation.selected
        let question = presentation.question
        let unread = presentation.unread
        let state = session.hasApproval(in: thread.recordID) ? "Approval pending" : question ? "Question pending" : thread.isActive ? "Active" : unread ? "New result" : nil
        let context = [presentation.projectName, state, presentation.prompt].compactMap { $0 }.joined(separator: " · ")
        Button {
            if let open = session.preferredQuestion(in: thread.recordID) { session.showQuestion(open) }
            else { session.show(.chat(thread.recordID)) }
        } label: {
            HStack(spacing: 6) {
                // The column stays when there is nothing to report.
                ZStack { mark }.frame(width: 20)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: title)
                        .lineLimit(1)
                        .fontWeight(question || selected || unread ? .medium : .regular)
                    if let prompt = presentation.prompt {
                        Text(verbatim: prompt).font(.system(size: 11))
                            .foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                            .lineLimit(presentation.compact ? 1 : 2).multilineTextAlignment(.leading)
                    }
                }
                .padding(.vertical, presentation.prompt == nil ? 0 : presentation.compact ? 4 : 6)
                Spacer(minLength: 0)
                if let project = presentation.projectName, !hover {
                    Text(verbatim: project)
                        .font(.system(size: 11)).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 72).fixedSize(horizontal: true, vertical: false)
                        .accessibilityHidden(true)
                }
                // The buttons take the place of the details.
                if hover { Color.clear.frame(width: canArchive ? 46 : 22, height: 1) }
                else { detail.fixedSize().layoutPriority(1).accessibilityHidden(true) }
            }
                .helixMotion(value: presentation.agents)
                .padding(.leading, presentation.nested ? 21 : 9).padding(.trailing, 9)
                .frame(maxWidth: .infinity, minHeight: presentation.compact ? 25 : 30, alignment: .leading)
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
        .accessibilityActions {
            if !presentation.archived { Button(pinLabel, action: togglePin) }
            if canArchive { Button(archiveLabel, action: toggleArchive) }
        }
        .contextMenu { actions }
        .overlay(alignment: .trailing) { if hover { buttons } }
        .onHover { hover = $0 }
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
    let compact: Bool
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
                .frame(height: compact ? 25 : 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(collapsed ? "Collapsed" : "Expanded")
            .help(project.folderHint)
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
