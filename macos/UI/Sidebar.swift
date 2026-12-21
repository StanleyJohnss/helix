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
        }
        .helixCleanScroll()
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
                    Text(title).font(.system(size: 13, weight: .medium))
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

@MainActor private struct HelixThreadRow: View, Equatable {
    // The list observes the session. A stream delta in one chat shouldn't
    // invalidate every other button, context menu and running indicator.
    private struct Presentation: Equatable {
        let id, title, status: String
        let projectName: String?
        let nested, pinned, selected, question, unread, connected, pinning: Bool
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
            pinning: session.working.contains("pin-" + id)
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
                Text(verbatim: title)
                    .lineLimit(1)
                    .fontWeight(question ? .medium : .regular)
                Spacer(minLength: 0)
                if pinned, let project = presentation.projectName {
                    Text(verbatim: project)
                        .font(.system(size: 10.5, weight: .medium)).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 56).fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, 5).padding(.vertical, 2)
                        .background(.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5))
                        .layoutPriority(1).accessibilityHidden(true)
                }
                if question || thread.isActive || unread {
                    HelixThreadIndicator(question: question, status: presentation.status)
                        .frame(width: 12, height: 15)
                        .accessibilityHidden(true)
                }
            }
                .padding(.leading, presentation.nested ? 34 : 10)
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

private struct HelixThreadIndicator: View {
    let question: Bool
    let status: String
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var revolving = false

    var body: some View {
        if question {
            Text("?").font(.system(size: 14, weight: .medium))
                .foregroundStyle(Color.helixConversation)
        } else if status == "completed" {
            Circle().fill(Color.helixControl.opacity(0.6)).frame(width: 8, height: 8)
        } else if status == "paused" {
            Image(systemName: "pause.circle").font(.system(size: 11)).foregroundStyle(Color.helixOutput)
        } else {
            Circle()
                .stroke(Color.helixControl.opacity(0.25), lineWidth: 1.5)
                .overlay {
                    Circle().trim(from: 0, to: 0.62)
                        .stroke(Color.helixOutput, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
                        .rotationEffect(.degrees(revolving && !reduceMotion ? 360 : 0))
                        .animation(reduceMotion ? nil : .linear(duration: 1.15).repeatForever(autoreverses: false),
                                   value: revolving)
                }
                .frame(width: 9, height: 9)
                .onAppear { revolving = true }
                .onDisappear {
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) { revolving = false }
                }
        }
    }
}
