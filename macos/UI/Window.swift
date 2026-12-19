import AppKit
import SwiftUI

@MainActor
struct HelixWindow: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var browser = HelixBrowserBroker.shared

    var body: some View {
        GeometryReader { proxy in
            let compact = proxy.size.width < 735
            let docked = !compact && session.sidebar
            let wide = proxy.size.width - (docked ? 234 : 0) >= 840
            HStack(spacing: 0) {
                if docked { sidebar }
                ZStack(alignment: .trailing) {
                    VStack(spacing: 0) {
                        titlebar(docked)
                        banners
                        content
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color.helixCanvas)
                    .padding(.trailing, wide && session.inspector != nil ? 352 : 0)
                    if let inspector = session.inspector {
                        if !wide { dim { session.inspector = nil } }
                        HelixSidePanel(session: session, inspector: inspector)
                            .frame(width: wide ? 352 : min(430, proxy.size.width - 40))
                            .background(Color(nsColor: .windowBackgroundColor))
                            .overlay(alignment: .leading) { Divider() }
                    }
                }
            }
            .overlay(alignment: .leading) {
                if compact && session.sidebar {
                    dim { session.sidebar = false }
                    sidebar
                }
            }
            .onChange(of: compact, initial: true) { _, value in
                if value { session.sidebar = false }
            }
            .onChange(of: session.page) {
                if compact { session.sidebar = false }
            }
        }
        .sheet(item: $session.dialog) { HelixProjectDialog(session: session, dialog: $0) }
        .environment(\.openURL, OpenURLAction { url in
            guard let checked = HelixFormat.webURL(url.absoluteString) else { return .discarded }
            browser.open(checked)
            return .handled
        })
    }

    private var sidebar: some View {
        HelixSidebar(session: session)
            .frame(width: 234)
            .background(Color.helixSidebar)
            .overlay(alignment: .trailing) { Divider() }
    }

    private func dim(_ close: @escaping () -> Void) -> some View {
        Color.black.opacity(0.12).onTapGesture(perform: close).accessibilityHidden(true)
    }

    private func titlebar(_ docked: Bool) -> some View {
        HStack(spacing: 9) {
            if !docked {
                Color.clear.frame(width: 61)
                HelixIconButton("sidebar.left", "Show Sidebar") { session.sidebar = true }
            }
            if let project = session.project, let thread = session.thread {
                Menu {
                    Button("New Chat") { session.newChat(in: project.recordID) }
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: project.string("path"))]) }
                } label: {
                    let name = project.string("name")
                    Text(name.count > 19 ? name.prefix(18) + "…" : name[...]).lineLimit(1)
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help(project.string("path"))
                Image(systemName: "chevron.right")
                    .font(.system(size: 9, weight: .medium)).foregroundStyle(.tertiary)
                Text(thread.string("title", "New chat")).fontWeight(.medium).lineLimit(1)
            } else {
                switch session.page {
                case .scheduled: Text("Scheduled Tasks").fontWeight(.semibold)
                case .questions: Text("Questions").fontWeight(.semibold)
                default: Text("Helix").fontWeight(.semibold)
                }
            }
            Spacer(minLength: 0)
            if browser.owner != nil {
                Button("Take Control") { browser.handoff() }
                    .buttonStyle(.borderedProminent)
                    .help("Stop automated input and take control of the window")
            }
            if !docked && session.update.string("status") == "ready" && session.connected {
                HelixIconButton("arrow.up.circle.fill", session.hasActiveWork ? "Update When Ready" : "Update & Restart") {
                    session.startUpdate()
                }
                .foregroundStyle(Color.accentColor)
            }
            if session.current {
                HelixIconButton("chart.bar", "Usage and activity") { session.inspector = .usage }
            }
            HelixIconButton("globe", "Open Browser") { browser.showBrowser() }
            if !docked {
                HelixIconButton("square.and.pencil", "New Chat") { session.newChat() }
                    .disabled(!session.connected)
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 52)
        .background(HelixDragRegion())
    }

    @ViewBuilder private var banners: some View {
        if session.provider.flag("usage_limited") && !session.stopped {
            HStack {
                Label("ChatGPT usage limit reached", systemImage: "gauge.with.dots.needle.100percent")
                Spacer()
                Button("Manage usage") { HelixFormat.manageUsage() }.buttonStyle(.borderedProminent)
            }
            .padding(.horizontal, 18).padding(.vertical, 9).background(Color.orange.opacity(0.09))
        }
        if let error = session.failure {
            HStack {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                Text(error).textSelection(.enabled).lineLimit(4)
                Spacer()
                HelixIconButton("xmark", "Dismiss") { session.failure = nil }
            }
            .padding(.horizontal, 18).padding(.vertical, 6).background(Color.orange.opacity(0.09))
        }
        if let message = session.offline, !session.stopped {
            HStack {
                Label(message, systemImage: "bolt.slash").lineLimit(3)
                Spacer()
                Button("Retry") { session.reload() }
            }
            .padding(.horizontal, 18).padding(.vertical, 9).background(Color.red.opacity(0.08))
        }
    }

    @ViewBuilder private var content: some View {
        if session.stopped {
            ContentUnavailableView {
                Label("Helix Service is stopped", systemImage: "pause.circle")
            } description: {
                Text("Start the service to reopen chats and check scheduled tasks.")
            } actions: {
                Button("Start Service") { session.start() }.buttonStyle(.borderedProminent)
            }
        } else if session.starting {
            ProgressView("Connecting to Helix…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if session.snapshot.isEmpty {
            ContentUnavailableView("Can’t reach Helix Service", systemImage: "bolt.slash")
        } else {
            switch session.page {
            case .home:
                HelixWelcome(session: session)
            case .chat(let id):
                if session.current {
                    HelixChat(session: session, threadID: id, draft: session.draft(id)).id(id)
                } else {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            case .questions:
                HelixInbox(session: session)
            case .scheduled:
                ScheduledTasksView(
                    transport: session.transport, snapshot: session.snapshot,
                    onChange: session.reload, onRun: session.showRun, onSettings: session.openSettings,
                    onNewProject: { session.dialog = .newProject }
                )
            }
        }
    }
}

/// The traffic lights retain AppKit's native hit targets. Only unused toolbar
/// space starts window dragging.
private struct HelixDragRegion: NSViewRepresentable {
    final class Region: NSView {
        override var mouseDownCanMoveWindow: Bool { true }
        override func mouseDown(with event: NSEvent) {
            if event.clickCount == 2 { window?.performZoom(nil) }
            else { window?.performDrag(with: event) }
        }
    }
    func makeNSView(context: Context) -> Region { Region() }
    func updateNSView(_ nsView: Region, context: Context) {}
}

@MainActor private struct HelixWelcome: View {
    @ObservedObject var session: HelixSession

    var body: some View {
        VStack(spacing: 16) {
            HelixMark(size: 76)
            Text("Welcome to Helix").font(.system(size: 27, weight: .semibold))
            Text("Start a project to keep its chats, files and schedules together.")
                .foregroundStyle(.secondary)
                .font(.system(size: 14))
                .multilineTextAlignment(.center)
            HStack(spacing: 10) {
                if !session.canStart {
                    Button(session.provider.flag("connected") ? "Review ChatGPT Plan" : "Sign in with ChatGPT…") {
                        session.openSettings("chatgpt")
                    }
                    .buttonStyle(.borderedProminent)
                }
                if session.projects.isEmpty {
                    Button("New Project…") { session.dialog = .newProject }
                } else {
                    Button("New Chat") { session.newChat() }
                }
            }
            .controlSize(.large)
            .padding(.top, 6)
            if session.fixture {
                Label("Isolated test session", systemImage: "testtube.2").foregroundStyle(.secondary)
            } else if !session.provider.flag("connected") {
                Text("Astra uses your ChatGPT plan. Chat history stays on this Mac.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 30).padding(.bottom, 52)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

@MainActor private struct HelixSidebar: View {
    @ObservedObject var session: HelixSession
    @State private var filter = ""
    @State private var searching = false
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                Spacer(minLength: 74)
                HelixIconButton("magnifyingglass", "Find chats") {
                    searching.toggle()
                    if searching { focused = true } else { filter = "" }
                }
                .keyboardShortcut("f", modifiers: .command)
                HelixIconButton("sidebar.left", "Hide Sidebar") { session.sidebar = false }
            }
            .frame(height: 52)
            .background(HelixDragRegion())
            if searching {
                TextField("Find chats", text: $filter)
                    .textFieldStyle(.roundedBorder)
                    .focused($focused)
                    .onExitCommand { searching = false; filter = "" }
                    .padding(.horizontal, 6).padding(.bottom, 9)
            }
            VStack(spacing: 2) {
                HelixNavRow("New Chat", "square.and.pencil", hint: "⌘N") { session.newChat() }
                HelixNavRow("Scheduled Tasks", "calendar", selected: session.page == .scheduled) {
                    session.show(.scheduled)
                }
                if !session.questions.isEmpty || session.page == .questions {
                    HelixNavRow("Questions", "questionmark.bubble", selected: session.page == .questions,
                                hint: String(session.questions.count)) {
                        session.show(.questions)
                    }
                }
            }
            .disabled(!session.connected)
            HStack {
                Text("Projects").font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.secondary)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                HelixIconButton("folder.badge.plus", "New Project…") { session.dialog = .newProject }
                    .disabled(!session.connected)
            }
            .padding(.leading, 10).padding(.top, 20).padding(.bottom, 4)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    if session.projects.isEmpty && !session.starting {
                        Button("Add a project") { session.dialog = .newProject }
                            .buttonStyle(.link)
                            .disabled(!session.connected)
                            .padding(.leading, 10)
                    }
                    ForEach(session.projects, id: \.recordID) { project in
                        HelixProject(session: session, project: project, filter: filter)
                    }
                }
            }
            .scrollIndicators(.automatic)
            .disabled(session.stopped)
            if !session.stopped { HelixUpdateButton(session: session) }
            Divider().padding(.vertical, 8)
            HelixNavRow(
                session.fixture ? "Test session" : session.provider.string("label", "Settings"),
                "gearshape"
            ) { session.openSettings("chatgpt") }
            .disabled(session.stopped)
            .padding(.bottom, 12)
            .help("Settings…")
        }
        .padding(.horizontal, 10)
    }
}

@MainActor private struct HelixProject: View {
    @ObservedObject var session: HelixSession
    let project: HelixObject
    let filter: String
    @State private var collapsed = false
    @State private var hover = false

    var body: some View {
        let matches = filter.isEmpty || project.string("name").localizedCaseInsensitiveContains(filter)
        let threads = session.threads.filter {
            $0.string("project") == project.recordID && (matches || $0.string("title").localizedCaseInsensitiveContains(filter))
        }
        if matches || !threads.isEmpty {
            VStack(spacing: 1) {
                HStack(spacing: 2) {
                    Button {
                        collapsed.toggle()
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: hover ? (collapsed ? "chevron.right" : "chevron.down") : "folder")
                                .frame(width: 17)
                                .foregroundStyle(.secondary)
                            Text(project.string("name")).fontWeight(.medium).lineLimit(1)
                            Spacer(minLength: 0)
                        }
                        .padding(.leading, 9)
                        .frame(height: 29)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(project.string("path"))
                    HelixIconButton("plus", "New Chat in " + project.string("name"), size: 25) {
                        session.newChat(in: project.recordID)
                    }
                    .foregroundStyle(.secondary)
                }
                .onHover { hover = $0 }
                .contextMenu {
                    Button("New Chat") { session.newChat(in: project.recordID) }
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: project.string("path"))]) }
                    Divider()
                    Button("Delete Project…", role: .destructive) { session.dialog = .deleteProject(project) }
                }
                if !collapsed || !filter.isEmpty {
                    ForEach(threads, id: \.recordID) { thread in
                        let pending = session.preferredQuestion(in: thread.recordID)
                        HelixNavRow(thread.string("title", "New chat"), nil, selected: thread.recordID == session.threadID,
                                    hint: pending != nil ? "?" : thread.isActive ? "●" : "") {
                            if let pending { session.showQuestion(pending) }
                            else { session.show(.chat(thread.recordID)) }
                        }
                        .contextMenu {
                            Button("Open Chat") { session.show(.chat(thread.recordID)) }
                            Divider()
                            Button("Delete Chat…", role: .destructive) { session.dialog = .deleteThread(thread) }
                                .disabled(thread.isActive)
                        }
                    }
                }
            }
            .onChange(of: session.threadID) { _, id in
                if threads.contains(where: { $0.recordID == id }) { collapsed = false }
            }
        }
    }
}

private struct HelixNavRow: View {
    let title: String
    let icon: String?
    let selected: Bool
    let hint: String
    let action: () -> Void
    @State private var hovering = false

    init(_ title: String, _ icon: String?, selected: Bool = false, hint: String = "", action: @escaping () -> Void) {
        self.title = title
        self.icon = icon
        self.selected = selected
        self.hint = hint
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let icon { Image(systemName: icon).frame(width: 17) }
                Text(title).lineLimit(1)
                Spacer(minLength: 2)
                if !hint.isEmpty {
                    Text(hint)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(icon == nil ? Color.accentColor : Color.secondary)
                }
            }
            .padding(.leading, icon == nil ? 34 : 9)
            .padding(.trailing, 10)
            .frame(height: icon == nil ? 29 : 33)
            .background(selected ? Color.primary.opacity(0.092) : hovering ? .helixTint : Color.clear,
                        in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityValue(hint == "?" ? "Question pending" : hint == "●" ? "Active" : hint)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hovering = $0 }
    }
}
