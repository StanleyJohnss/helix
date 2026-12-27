import AppKit
import SwiftUI

/// Whether Quick Open is up, and where the keyboard was before it.
@MainActor final class HelixQuickOpenState: ObservableObject {
    static let shared = HelixQuickOpenState()

    @Published private(set) var presented = false
    private weak var window: NSWindow?
    private var target: HelixFocusTarget?
    private weak var unfocusedDraft: HelixDraft?
    private var monitor: Any?

    func toggle(in window: NSWindow, session: HelixSession) {
        guard !presented else { close(); return }
        guard window.attachedSheet == nil else { return }
        self.window = window
        target = HelixFocusTarget(in: window)
        // A shortcut can arrive before the new editor is mounted. Remember
        // which draft was open and resolve its view only when closing.
        if window.firstResponder === window, !session.settingsOpen, let id = session.threadID {
            unfocusedDraft = session.draft(id)
        }
        presented = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            MainActor.assumeIsolated { self?.swallows(event) == true } ? nil : event
        }
    }

    /// The field is the only keyboard stop while this is up. SwiftUI never
    /// sees Shift-Tab, which would move on to the editor behind.
    func swallows(_ event: NSEvent) -> Bool {
        guard presented, let window, event.window === window, event.keyCode == 48,
              !window.helixComposing, window.attachedSheet == nil else { return false }
        return event.modifierFlags.isDisjoint(with: [.command, .option, .control])
    }

    /// Focus goes back first, so an action that moves it elsewhere still wins.
    func close(then action: (() -> Void)? = nil) {
        guard presented else { return }
        presented = false
        monitor.map(NSEvent.removeMonitor)
        monitor = nil
        let previous = target, draft = unfocusedDraft
        target = nil
        unfocusedDraft = nil
        window = nil
        DispatchQueue.main.async { [self] in
            if !presented { previous?.restore(or: draft?.messageEditor) }
            action?()
        }
    }
}

private struct HelixQuickItem: Identifiable {
    let id: String
    var section: String
    let title: String
    var detail = ""
    var hint = ""
    var icon = HelixIcon.chat
    var activity: HelixActivityItem?
    /// The words around a match, on a line of their own.
    var excerpt: AttributedString?
    let action: () -> Void

    /// Prefix, then the start of a word, then anywhere.
    func rank(_ query: String) -> Int? {
        guard !query.isEmpty else { return 0 }
        let options: String.CompareOptions = [.caseInsensitive, .diacriticInsensitive]
        var range = title.startIndex..<title.endIndex
        var found = false
        while let hit = title.range(of: query, options: options, range: range) {
            if hit.lowerBound == title.startIndex { return 0 }
            let before = title[title.index(before: hit.lowerBound)]
            if !before.isLetter && !before.isNumber { return 1 }
            found = true
            range = title.index(after: hit.lowerBound)..<title.endIndex
        }
        return found ? 2 : nil
    }
}

@MainActor struct HelixQuickOpen: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let size: CGSize
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool
    @State private var found: [HelixFoundMessage] = []
    /// The text `found` answers. Until it matches the field, the messages on
    /// screen belong to an earlier query and cannot be opened.
    @State private var answered = ""
    @State private var note = ""
    @StateObject private var prompts = HelixPrompts()
    @Environment(\.colorScheme) private var scheme

    private var state: HelixQuickOpenState { .shared }

    private struct Search: Equatable { let text: String, connected: Bool }

    private var text: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var commands: [HelixQuickItem] {
        var items: [HelixQuickItem] = []
        func add(_ id: String, _ title: String, _ hint: String, _ icon: HelixIcon, _ action: @escaping () -> Void) {
            items.append(HelixQuickItem(id: "command." + id, section: "Commands", title: title, hint: hint, icon: icon, action: action))
        }
        if session.connected {
            add("newChat", "New Chat", "⌘N", .compose) { session.newChat() }
            add("prompts", "Manage Prompts", "", .edit) { session.openSettings("prompts") }
            add("schedules", "Schedules", "⌘2", .clock) { session.show(.scheduled) }
        }
        add("settings", "Settings", "⌘,", .gear) { session.openSettings() }
        if session.current {
            let shown = session.activityPresented
            add("activity", shown ? "Hide Activity" : "Show Activity", "⌥⌘I", .panel) {
                if shown { session.closeActivity() } else { session.showActivity() }
            }
            if session.panelTabs.contains(.changes) { add("changes", "Review Changes", "", .merge) { session.openTab(.changes) } }
            add("memory", "Working Memory", "", .memory) { session.openTab(.memory) }
            add("usage", "Usage Details", "⇧⌘U", .gauge) { session.showUsage() }
        }
        if let thread = session.thread, !session.composingNewChat, !thread.isActive {
            if HelixArchive.shared.contains(thread) {
                add("archive", "Unarchive Chat", "", .resume) { session.unarchive([thread.recordID]) }
            } else {
                add("archive", "Archive Chat", "", .archive) { session.archive(thread) }
            }
        }
        add("archived", "Archived Chats", "⌘4", .archive) { session.showSidebar(.archive) }
        add("customize", "Customize Sidebar", "", .tune) { session.customizeSidebar() }
        if !session.settingsOpen { add("sidebar", "Toggle Sidebar", "⌘B", .sidebar) { session.sidebar.toggle() } }
        add("browser", "Toggle Workspace", "⇧⌘B", .workspace) { HelixBrowserBroker.shared.toggle() }
        add("file", "Open File…", "⌘O", .file) { HelixBrowserBroker.shared.chooseFile() }
        add("find", "Find Chats", "⌘K", .search) { session.showSidebar(.search) }
        if !text.isEmpty {
            for style in HelixStyle.all {
                items.append(HelixQuickItem(id: "theme-" + style.id, section: "Commands",
                                           title: "Theme: \(style.name)", detail: style.modeNote, icon: .contrast) {
                    session.appearance.style = style
                })
            }
        }
        return items
    }

    private var work: [HelixQuickItem] {
        [HelixActivityItem.Kind.subagent, .command].flatMap { HelixActivityItem.items($0, in: session) }.map { item in
            HelixQuickItem(id: "work-" + item.id, section: "Agents and commands", title: item.label, detail: item.state,
                           activity: item) {
                if let current = item.latest(in: session) { session.showActivity(current) }
            }
        }
    }

    private var chats: [HelixQuickItem] {
        let content = HelixSidebarContent(projects: session.projects, threads: session.threads,
                                          sections: HelixSections.shared.all,
                                          archived: HelixArchive.shared.chats(in: session.threads), filter: "")
        let away = Set(content.archived.map(\.recordID))
        return (content.threads + content.archived).map { thread in
            HelixQuickItem(id: "chat-" + thread.recordID, section: "Chats", title: thread.string("title", "New Chat"),
                           detail: away.contains(thread.recordID) ? "Archived" : content.projectNames[thread.string("project")] ?? "") {
                session.show(.chat(thread.recordID))
            }
        }
    }

    private var saved: [HelixQuickItem] {
        guard session.connected else { return [] }
        return prompts.effective.map { prompt in
            HelixQuickItem(id: "prompt-" + prompt.id, section: "Saved prompts", title: prompt.name,
                           detail: prompt.description, hint: "⌘↩ edit", icon: .edit) {
                if session.threadID == nil { session.newChat() }
                if session.settingsOpen { session.closeSettings() }
                if let id = session.threadID { session.draft(id).prompt = prompt }
            }
        }
    }

    /// Messages of every chat, newest first. Titles come from the lists above.
    private var messages: [HelixQuickItem] {
        let away = Set(HelixArchive.shared.chats(in: session.threads).map(\.recordID))
        return found.map { message in
            HelixQuickItem(id: "message-\(message.id)", section: "Messages", title: message.title,
                           detail: (away.contains(message.thread) ? "Archived · " : "") + message.date,
                           excerpt: message.excerpt) {
                Task { await session.openMessage(message.id, in: message.thread) }
            }
        }
    }

    private func search(_ text: String) async {
        // One letter matches nearly everything.
        guard text.count > 1, session.connected else {
            found = []
            answered = text
            note = text.count > 1 ? "Connecting to Helix to search messages…" : ""
            return
        }
        note = "Searching messages…"
        do {
            try await Task.sleep(for: .milliseconds(150))
            guard let reply = try await session.transport.send("chat.search", ["query": text]) as? HelixObject else {
                throw CocoaError(.coderReadCorrupt)
            }
            try Task.checkCancellation()
            found = reply.rows("results").map(HelixFoundMessage.init)
            answered = text
            note = reply.flag("more") ? "Only the newest \(found.count) messages are listed" : ""
        } catch {
            guard !Task.isCancelled else { return }
            found = []
            answered = text
            note = "Couldn’t search messages. " + error.localizedDescription
        }
    }

    /// The field keeps its key actions when only the results change, so they
    /// must look up the chosen row themselves.
    private var chosen: HelixQuickItem? {
        let items = results
        return items.isEmpty ? nil : items[min(index, items.count - 1)]
    }

    private func edit() -> KeyPress.Result {
        guard let item = chosen, item.id.hasPrefix("prompt-") else { return .ignored }
        session.settings.prompts.requested = String(item.id.dropFirst("prompt-".count))
        state.close { session.openSettings("prompts") }
        return .handled
    }

    private var results: [HelixQuickItem] {
        let text = text
        // Before anything is typed, the likeliest step is back to a recent chat.
        if text.isEmpty {
            // The service lists chats by their last change; the sidebar does not.
            let order = Dictionary(session.threads.enumerated().map { ("chat-" + $1.recordID, $0) }) { first, _ in first }
            let recent = chats.filter { $0.id != "chat-" + (session.threadID ?? "") && $0.detail != "Archived" }
                .sorted { order[$0.id, default: .max] < order[$1.id, default: .max] }
            let first = recent.prefix(5).map { item in
                var item = item
                item.section = "Recent"
                return item
            }
            return first + work + commands + Array(recent.dropFirst(5))
        }
        return [commands, saved, work, chats].flatMap { section in
            section.enumerated().compactMap { offset, item in item.rank(text).map { (rank: $0, offset: offset, item: item) } }
                .sorted { ($0.rank, $0.offset) < ($1.rank, $1.offset) }
                .map(\.item)
        } + (answered == text ? messages : [])
    }

    var body: some View {
        let items = results
        let selected = min(index, max(0, items.count - 1))
        let top = (size.height * 0.14).rounded()
        ZStack(alignment: .top) {
            Color.black.opacity(scheme == .dark ? 0.3 : 0.08)
                .onTapGesture { state.close() }
                .accessibilityHidden(true)
            VStack(spacing: 0) {
                field
                Color.helixLine.frame(height: 1)
                list(items, selected, height: max(96, min(340, size.height - top - 72)))
            }
            .frame(width: min(560, size.width * 0.9))
            .background(Color.helixPopover)
            .clipShape(HelixShape(14, .continuous))
            .overlay(HelixShape(14, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 0.5))
            .shadow(color: .black.opacity(0.3), radius: 30, y: 16)
            .padding(.top, top)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Quick open")
            .accessibilityIdentifier("helix.quickOpen")
            .accessibilityAddTraits(.isModal)
            .accessibilityAction(.escape) { state.close() }
        }
        .foregroundStyle(Color.helixConversation)
        .task {
            await Task.yield()
            focused = true
            if session.connected { await prompts.load(session.transport, project: session.project?.recordID) }
        }
        .onChange(of: query) { index = 0 }
        .task(id: Search(text: text, connected: session.connected)) { await search(text) }
    }

    private var field: some View {
        HStack(spacing: 10) {
            HelixGlyph(.search, size: 17).foregroundStyle(Color.helixMuted)
            TextField("Search chats, messages and commands…", text: $query)
                .textFieldStyle(.plain)
                .font(.system(size: 16))
                .focused($focused)
                .accessibilityLabel("Search chats, messages and commands")
                .accessibilityIdentifier("helix.quickOpen.search")
                .accessibilityHint("Use the arrow keys to choose a result. Return opens it. Escape goes back.")
                .onSubmit { if let chosen { run(chosen) } }
                .onKeyPress(keys: [.return]) { press in
                    press.modifiers.contains(.command) && session.mainWindow?.helixComposing != true ? edit() : .ignored
                }
                .onExitCommand { if session.mainWindow?.helixComposing != true { state.close() } }
                .onKeyPress(.downArrow) { move(1) }
                .onKeyPress(.upArrow) { move(-1) }
        }
        .padding(.horizontal, 16)
        .frame(height: 48)
    }

    private func list(_ items: [HelixQuickItem], _ selected: Int, height: CGFloat) -> some View {
        // Keep the earlier messages in place, dimmed, while a search runs.
        let shown = items + (answered != text && text.count > 1 ? messages : [])
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if shown.isEmpty && note.isEmpty && answered == text { heading("No matches") }
                    ForEach(Array(shown.enumerated()), id: \.element.id) { offset, item in
                        if offset == 0 || shown[offset - 1].section != item.section { heading(item.section) }
                        row(item, selected: offset == selected && offset < items.count)
                            .disabled(offset >= items.count)
                            .opacity(offset < items.count ? 1 : 0.5)
                    }
                    if !note.isEmpty { heading(note) }
                }
                .padding(6)
            }
            .frame(height: height)
            .onChange(of: index) {
                if items.indices.contains(selected) { proxy.scrollTo(items[selected].id) }
            }
        }
    }

    private func heading(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
            .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 4)
            .accessibilityAddTraits(.isHeader)
    }

    private func row(_ item: HelixQuickItem, selected: Bool) -> some View {
        let secondary = selected ? Color.helixOutput : Color.helixMuted
        return Button { run(item) } label: {
            HStack(spacing: 10) {
                Group {
                    if let agent = item.activity?.identity { HelixAgentEmblem(agent: agent) }
                    else if let work = item.activity { HelixStrand(state: work.glyph, hue: work.hue) }
                    else { HelixGlyph(item.icon, size: 15).foregroundStyle(secondary) }
                }
                .frame(width: 18)
                VStack(alignment: .leading, spacing: 2) {
                    (item.activity?.heading ?? Text(verbatim: item.title)).lineLimit(1)
                    if let excerpt = item.excerpt {
                        Text(excerpt).font(.system(size: 11.5)).foregroundStyle(secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if let work = item.activity, work.kind == .subagent {
                    HelixStrand(state: work.glyph, hue: work.hue)
                }
                if !item.detail.isEmpty {
                    Text(verbatim: item.detail).font(.system(size: 11.5)).foregroundStyle(secondary).lineLimit(1)
                }
                if !item.hint.isEmpty {
                    Text(item.hint).font(.system(size: 11)).foregroundStyle(secondary)
                }
            }
            .padding(.horizontal, 10)
            .frame(height: item.excerpt == nil ? 32 : 46)
            .background(selected ? Color.helixSelection : .clear, in: HelixShape(8, .continuous))
            .helixSelectionMark(selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusable(false)
        .id(item.id)
        .accessibilityIdentifier("helix.quickOpen.result." + item.id)
        .accessibilityLabel(item.title)
        .accessibilityHint(item.hint.isEmpty ? "Return opens the selected result." : item.hint)
        .accessibilityValue([item.detail, item.excerpt.map { String($0.characters) } ?? ""].filter { !$0.isEmpty }.joined(separator: ", "))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func move(_ step: Int) -> KeyPress.Result {
        guard session.mainWindow?.helixComposing != true else { return .ignored }
        let items = results
        guard !items.isEmpty else { return .handled }
        index = (min(index, items.count - 1) + step + items.count) % items.count
        // Focus stays in the field, so say which row is chosen.
        if let window = session.mainWindow {
            let item = items[index]
            let message = [item.title, item.detail, item.excerpt.map { String($0.characters) } ?? "", item.hint]
                .filter { !$0.isEmpty }.joined(separator: ", ")
            NSAccessibility.post(element: window, notification: .announcementRequested, userInfo: [
                .announcement: message, .priority: NSAccessibilityPriorityLevel.high.rawValue
            ])
        }
        return .handled
    }

    private func run(_ item: HelixQuickItem) {
        state.close(then: item.action)
    }
}
