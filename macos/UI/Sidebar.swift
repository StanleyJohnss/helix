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
            if thread.flag("empty"), !thread.flag("pinned"), thread.string("title") == "New chat" { continue }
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

@MainActor struct HelixSidebarList: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var preferences = HelixSidebarPreferences.shared
    let filter: String
    let createChat: (String) -> Void
    @State private var foldedMatches = Set<String>()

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
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                if !content.pinned.isEmpty {
                    header("Pinned", "pinned", count: content.pinned.count)
                    if !collapsed("pinned") {
                        ForEach(content.pinned, id: \.recordID) { item in
                            HelixThreadRow(session: session, thread: item, projectName: content.projectNames[item.string("project")])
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
                                    HelixThreadRow(session: session, thread: item, nested: true)
                                }
                            }
                        }
                    }
                }
                if !searching || !content.chats.isEmpty {
                    header("Chats", "chats", count: content.chats.count)
                    if !collapsed("chats") {
                        if content.chats.isEmpty { empty("No chats yet") }
                        ForEach(content.chats, id: \.recordID) { item in
                            HelixThreadRow(session: session, thread: item)
                        }
                    }
                }
                if searching && content.pinned.isEmpty && content.projects.isEmpty && content.chats.isEmpty {
                    empty("No matching chats or projects.").padding(.top, 12)
                }
            }
            .padding(.bottom, 12)
        }
        .scrollIndicators(.automatic)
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
                HStack(spacing: 6) {
                    Text(title).font(.system(size: 12, weight: .medium))
                    Image(systemName: hidden ? "chevron.right" : "chevron.down")
                        .font(.system(size: 9, weight: .semibold))
                    Spacer(minLength: 0)
                    if hidden && count > 0 {
                        Text(count.formatted()).font(.caption).monospacedDigit()
                    }
                }
                .padding(.horizontal, 10)
                .frame(height: 29)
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
        .foregroundStyle(.secondary)
        .padding(.top, 12)
    }
}

@MainActor private struct HelixThreadRow: View {
    @ObservedObject var session: HelixSession
    let thread: HelixObject
    var projectName: String?
    var nested = false
    @State private var hover = false
    @State private var renaming = false
    @State private var name = ""

    private var pinned: Bool { thread.flag("pinned") }
    private var pinLabel: String { pinned ? "Unpin Chat" : "Pin Chat" }
    private var pinKey: String { "pin-" + thread.recordID }
    private var canPin: Bool { session.connected && !session.working.contains(pinKey) }

    private func togglePin() {
        guard canPin else { return }
        session.request("thread.pin", ["thread": thread.recordID, "pinned": !pinned], key: pinKey)
    }

    var body: some View {
        let title = thread.string("title", "New chat")
        let selected = thread.recordID == session.threadID
        let question = session.preferredQuestion(in: thread.recordID)
        let state = question != nil ? "Question pending" : thread.isActive ? "Active" : nil
        let context = [projectName, state].compactMap { $0 }.joined(separator: " · ")
        Button {
            if let question { session.showQuestion(question) }
            else { session.show(.chat(thread.recordID)) }
        } label: {
            Text(verbatim: title)
                .lineLimit(1)
                .fontWeight(question != nil ? .semibold : .regular)
                .padding(.leading, nested ? 34 : 10)
                .padding(.trailing, 10)
                .frame(maxWidth: .infinity, minHeight: 29, alignment: .leading)
                .background(selected ? Color.primary.opacity(0.092) : hover ? .helixTint : .clear,
                            in: RoundedRectangle(cornerRadius: 7))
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
            .disabled(!session.connected)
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

    var body: some View {
        HStack(spacing: 2) {
            Button(action: toggle) {
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .frame(width: 17)
                        .foregroundStyle(.secondary)
                    Text(project.string("name")).fontWeight(.medium).lineLimit(1)
                    Spacer(minLength: 0)
                    if hover || collapsed {
                        Image(systemName: collapsed ? "chevron.right" : "chevron.down")
                            .font(.system(size: 9, weight: .medium)).foregroundStyle(.secondary)
                    }
                }
                .padding(.leading, 9)
                .frame(height: 29)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(collapsed ? "Collapsed" : "Expanded")
            .help(project.string("path"))
            HelixIconButton("plus", "New Chat in " + project.string("name"), size: 25, action: create)
                .foregroundStyle(.secondary)
                .disabled(!session.connected)
        }
        .onHover { hover = $0 }
        .contextMenu {
            Button("New Chat in Project", action: create).disabled(!session.connected)
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: project.string("path"))]) }
            Divider()
            Button("Delete Project…", role: .destructive) { session.dialog = .deleteProject(project) }
        }
    }
}
