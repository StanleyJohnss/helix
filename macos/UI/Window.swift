import AppKit
import SwiftUI

// Occlusion is independent of focus. Background work continues even when
// another window completely covers the chat.
@MainActor @Observable final class HelixWindowVisibility {
    var visible = false
}

@MainActor
struct HelixWindow: View {
    @ObservedObject var session: HelixSession
    let visibility: HelixWindowVisibility
    @ObservedObject private var browser = HelixBrowserBroker.shared
    @ObservedObject private var quickOpen = HelixQuickOpenState.shared
    @ObservedObject private var layout = HelixLayout.shared
    @State private var preferredBrowserWidth: CGFloat?
    @AppStorage("HelixSidebarWidth") private var savedSidebarWidth = 264.0
    @AppStorage("HelixPanelWidth") private var savedPanelWidth = 376.0
    @State private var dragStart: CGFloat?
    @State private var coveredBrowser = false
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.displayScale) private var scale

    private var typography: HelixTypography {
        var type = session.typography.themed(.current)
        type.soften = scheme == .dark && contrast == .standard && scale >= 2
        return type
    }

    /// The room around the content of a side pane. Panes run edge to edge.
    private static let margin: CGFloat = 8
    private static let sidebarRange: ClosedRange<CGFloat> = 220...380
    private static let panelRange: ClosedRange<CGFloat> = 320...560
    /// What the chat keeps beside the panel, its margin included.
    private static let chatWidth: CGFloat = 424
    static let compactWidth: CGFloat = 760

    var body: some View {
        GeometryReader { proxy in
            let compact = proxy.size.width < Self.compactWidth
            // The list of settings has no other place, so a wide window keeps it.
            let sidebarShown = session.sidebar || !compact && session.settingsOpen
            let docked = !compact && sidebarShown
            let limit = min(Self.sidebarRange.upperBound, max(Self.sidebarRange.lowerBound, proxy.size.width - 520))
            let sidebarWidth = min(limit, max(Self.sidebarRange.lowerBound, CGFloat(savedSidebarWidth)))
            let column = docked ? sidebarWidth : 0
            let available = proxy.size.width - column
            let wide = available >= 800
            let panel = session.shownPanel
            let panelLimit = wide ? min(Self.panelRange.upperBound, available - Self.chatWidth) : available - 2 * Self.margin
            let panelWidth = min(panelLimit, max(Self.panelRange.lowerBound, CGFloat(savedPanelWidth)))
            let maxBrowser = available - 488
            let splitBrowser = maxBrowser >= 336
            let preferred = preferredBrowserWidth ?? min(560, max(380, (available * 0.42).rounded()))
            let browserWidth = splitBrowser ? min(maxBrowser, max(336, preferred)) : min(560, available - (docked ? 30 : 88))
            ZStack(alignment: .trailing) {
                VStack(spacing: 0) {
                    titlebar(docked)
                    banners
                    content
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(HelixBackdrop(color: .helixCanvas))
                .padding(.trailing, browser.isPresented ? (splitBrowser ? browserWidth : 0)
                         : (wide && panel != nil ? panelWidth + Self.margin : 0))
                if browser.isPresented {
                    if !splitBrowser { dim { browser.hideBrowser() } }
                    VStack(spacing: 0) {
                        HelixBrowserPanel(broker: browser)
                        if let panel, panel.isActivity {
                            Divider()
                            HelixSidePanel(session: session, inspector: panel, compact: true)
                                .frame(height: max(0, min(proxy.size.height - 241, proxy.size.height * 0.40)))
                                .background(Color.helixSidebar)
                        }
                    }
                        .frame(width: browserWidth)
                        .overlay(alignment: .leading) {
                            Color.helixLine.frame(width: 1)
                            if splitBrowser {
                                resizer("Browser width", width: browserWidth, range: 336...maxBrowser, grows: -1) {
                                    preferredBrowserWidth = $0
                                }
                                .offset(x: -3)
                            }
                        }
                } else if let inspector = panel {
                    if !wide {
                        dim { session.closePanel() }
                    }
                    HelixSidePanel(session: session, inspector: inspector)
                        .frame(width: panelWidth)
                        .padding(.vertical, Self.margin).padding(.trailing, Self.margin)
                        .modifier(HelixPane(line: .leading))
                        .overlay(alignment: .leading) {
                            if wide {
                                resizer("Panel width", width: panelWidth, range: Self.panelRange.lowerBound...panelLimit, grows: -1,
                                        reset: { savedPanelWidth = 376 }) {
                                    savedPanelWidth = Double($0)
                                }
                                .offset(x: -3)
                            }
                        }
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .padding(.leading, column)
            .overlay(alignment: .leading) {
                ZStack(alignment: .leading) {
                    if compact && sidebarShown { dim { session.sidebar = false } }
                    if sidebarShown {
                        sidebar(width: sidebarWidth, compact: compact)
                            .overlay(alignment: .trailing) {
                                if !compact {
                                    resizer("Sidebar width", width: sidebarWidth,
                                            range: Self.sidebarRange.lowerBound...limit, grows: 1,
                                            reset: { savedSidebarWidth = 264 }) {
                                        savedSidebarWidth = Double($0)
                                    }
                                    .offset(x: 3)
                                }
                            }
                            .transition(.move(edge: .leading))
                    }
                }
            }
            .overlay(alignment: .top) {
                // The list has its own place for this, when it is on screen.
                if !session.settingsOpen, !sidebarShown || layout.editing {
                    HelixArchivedNote(session: session).frame(width: 300).padding(.top, 58)
                }
            }
            .accessibilityHidden(quickOpen.presented)
            .helixMotion(HelixMotion.slide, value: panel != nil)
            .helixMotion(HelixMotion.slide, value: sidebarShown)
            .overlay {
                if quickOpen.presented { HelixQuickOpen(session: session, size: proxy.size) }
            }
            .onChange(of: compact, initial: true) { _, value in
                if value && session.sidebar {
                    // A window resize already moves the sidebar. Do not run a
                    // second removal transition over the newly compact layout.
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) { session.sidebar = false }
                }
            }
            .onChange(of: wide, initial: true) { _, wide in
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) {
                    session.activityRequested = false
                    session.narrow = !wide
                }
            }
            .onChange(of: session.page) {
                quickOpen.close()
                if compact { session.sidebar = false }
            }
            .onChange(of: session.settingsOpen) { _, open in
                quickOpen.close()
                if open {
                    if compact { session.sidebar = false }
                    // A browser over the page would hide it. Beside it, it can
                    // stay, and hiding one in use would interrupt the task.
                    coveredBrowser = browser.isPresented && !splitBrowser && !browser.hasControl
                    if coveredBrowser { browser.hideBrowser() }
                } else {
                    if coveredBrowser, session.inspector == nil, !session.sidebar || !compact { browser.showBrowser() }
                    coveredBrowser = false
                }
            }
            .onChange(of: session.inspector != nil) { _, open in
                if open {
                    browser.hideBrowser()
                }
            }
            .onChange(of: browser.isPresented) { _, open in
                dragStart = nil
                if open {
                    session.coverPanel()
                    if compact { session.sidebar = false }
                } else {
                    session.uncoverPanel(wide: wide)
                }
            }
            .onChange(of: session.activityPanel != nil) { _, open in
                // Closed by hand under the browser, it stays closed.
                if !open, browser.isPresented { session.coveredPanel = nil }
            }
            .onChange(of: [session.threadID ?? "", session.thread?.string("project") ?? ""]) { old, new in
                if old[0] == new[0] { session.leftProject(old[1]) }
            }
            .onChange(of: session.sidebar) { _, open in
                if !open { HelixLayout.shared.editing = false }
                if compact && open { browser.hideBrowser() }
            }
        }
        .font(typography.regular(13))
        .environment(\.helixType, typography)
        .environment(\.helixWindowVisible, visibility.visible)
        .background(Color.helixCanvas)
        .helixStandardSurface()
        .modifier(HelixInks())
        // A new theme redraws everything, AppKit text and layers included.
        .id(HelixStyle.current.id)
        .sheet(item: $session.dialog) { HelixProjectDialog(session: session, dialog: $0) }
        .environment(\.openURL, OpenURLAction { url in
            guard let checked = HelixFormat.webURL(url.absoluteString) else { return .discarded }
            return .systemAction(checked)
        })
    }

    private func resizer(_ label: String, width: CGFloat, range: ClosedRange<CGFloat>, grows: CGFloat,
                         reset: (() -> Void)? = nil, set: @escaping (CGFloat) -> Void) -> some View {
        func clamped(_ value: CGFloat) -> CGFloat { min(range.upperBound, max(range.lowerBound, value.rounded())) }
        return Color.clear
            .frame(width: 7)
            .contentShape(Rectangle())
            .background(HelixResizeCursor())
            .onTapGesture(count: 2) { reset?() }
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                .onChanged { value in
                    if dragStart == nil { dragStart = width }
                    set(clamped((dragStart ?? width) + value.translation.width * grows))
                }
                .onEnded { _ in dragStart = nil })
            .accessibilityLabel(label)
            .accessibilityValue("\(Int(width)) points")
            .accessibilityAdjustableAction { direction in
                set(clamped(width + (direction == .increment ? 32 : -32)))
            }
    }

    private func sidebar(width: CGFloat, compact: Bool) -> some View {
        HelixSidebar(session: session, compact: compact)
            .font(typography.regular(13))
            .foregroundStyle(Color.helixConversation)
            .padding(.top, Self.margin)
            .frame(width: width)
            .modifier(HelixPane(line: .trailing))
    }

    private func dim(_ close: @escaping () -> Void) -> some View {
        Color.black.opacity(0.18).onTapGesture(perform: close).accessibilityHidden(true)
    }

    private func titlebar(_ docked: Bool) -> some View {
        HStack(spacing: 9) {
            if !docked {
                if session.controlsInset > 0 { Color.clear.frame(width: max(0, session.controlsInset - 23)) }
                HelixIconButton("sidebar.left", "Show Sidebar (⌘B)") { session.sidebar = true }
            }
            if session.settingsOpen {
                if !docked {
                    HelixIconButton("chevron.left", "Back (Esc)") { session.closeSettings() }
                    Text("Settings").fontWeight(.semibold)
                }
            } else if let thread = session.thread {
                if session.composingNewChat || thread.flag("empty") {
                    Text("New chat").fontWeight(.semibold).helixTitle(14)
                } else {
                    HelixProjectBar(session: session, draft: session.draft(thread.recordID),
                                    threadID: thread.recordID, inHeader: true)
                        .frame(maxWidth: 144, alignment: .leading)
                        .fixedSize(horizontal: true, vertical: false)
                    if !thread.string("project").isEmpty {
                        Text(verbatim: "/").foregroundStyle(Color.helixFaint).accessibilityHidden(true)
                    }
                    Text(thread.string("title", "New Chat")).fontWeight(.medium).lineLimit(1).helixTitle(14)
                }
            } else {
                switch session.page {
                case .questions: Text("Questions").fontWeight(.semibold).helixTitle(14)
                default: EmptyView()
                }
            }
            Spacer(minLength: 0)
            if browser.hasControl {
                Button("Take Control") { browser.handoff() }
                    .buttonStyle(.helixPrimary)
                    .help("Stop automated input and take control of the window")
            }
            if !docked && session.update.string("status") == "ready" && session.connected {
                HelixIconButton("arrow.up.circle.fill", session.hasActiveWork ? "Update When Ready" : "Update & Restart") {
                    session.startUpdate()
                }
                .foregroundStyle(Color.helixMint)
            }
            if !docked && !session.settingsOpen {
                HelixIconButton("square.and.pencil", "New Chat") { session.newChat() }
                    .disabled(!session.connected)
            }
            if !browser.isPresented && !session.settingsOpen {
                HelixIconButton("globe", "Show Browser (⇧⌘B)") { browser.showBrowser() }
            }
            if session.current && !session.settingsOpen {
                HelixActivityButton(session: session)
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 52)
        .font(typography.regular(13))
        .foregroundStyle(Color.helixConversation)
        .background(HelixDragRegion())
    }

    @ViewBuilder private var banners: some View {
        if session.provider.flag("usage_limited") && !session.stopped {
            HStack {
                Label("ChatGPT usage limit reached", systemImage: "gauge.with.dots.needle.100percent")
                Spacer()
                Button("Manage usage") { HelixFormat.manageUsage() }.buttonStyle(.helixPrimary)
            }
            .padding(.horizontal, 18).padding(.vertical, 9).background(Color.helixAmber.opacity(0.09))
        }
        if let error = session.failure {
            HStack {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Color.helixAmber)
                Text(error).textSelection(.enabled).lineLimit(4)
                Spacer()
                HelixIconButton("xmark", "Dismiss") { session.failure = nil }
            }
            .padding(.horizontal, 18).padding(.vertical, 6).background(Color.helixAmber.opacity(0.09))
        }
        if let message = session.offline, !session.stopped {
            HStack {
                Label(message, systemImage: "bolt.slash").lineLimit(3)
                Spacer()
                Button("Retry") { session.reload() }
            }
            .padding(.horizontal, 18).padding(.vertical, 9).background(Color.helixBad.opacity(0.08))
        }
    }

    @ViewBuilder private var content: some View {
        ZStack {
            // A chat keeps its drafts in the session. Schedules keep the open
            // task and the search in the view, so they stay underneath.
            if !session.settingsOpen || session.page == .scheduled {
                page
                    .opacity(session.settingsOpen ? 0 : 1)
                    .disabled(session.settingsOpen)
                    .accessibilityHidden(session.settingsOpen)
            }
            if session.settingsOpen {
                HelixSettings(model: session.settings, provider: session.provider)
                    .background(HelixEscapeKey(enabled: !quickOpen.presented) { session.closeSettings() })
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    @ViewBuilder private var page: some View {
        if session.stopped {
            ContentUnavailableView {
                Label("Helix Service is stopped", systemImage: "pause.circle")
            } description: {
                Text("Start the service to reopen chats and check scheduled tasks.")
            } actions: {
                Button("Start Service") { session.start() }.buttonStyle(.helixPrimary)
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
                    state: session.scheduleState, transport: session.transport, snapshot: session.snapshot,
                    onChange: session.reload, onRun: session.showRun, onSettings: session.openSettings
                )
            }
        }
    }
}

/// Esc leaves Settings or the sidebar's editor, unless it belongs to text that is being edited or to
/// a page in the browser.
struct HelixEscapeKey: NSViewRepresentable {
    final class Handle: NSView {
        var action: (() -> Void)?
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            #if HELIX_UI_TESTING
            let front = true // The test window never takes the keyboard from the user.
            #else
            let front = window?.isKeyWindow == true
            #endif
            guard event.type == .keyDown, event.keyCode == 53, let action, let window, front,
                  window.attachedSheet == nil, !(window.firstResponder is NSTextView),
                  !HelixBrowserBroker.shared.hasBrowserFocus(in: window),
                  // Escape closes an open popover first.
                  window.childWindows?.contains(where: { $0.isVisible && $0.className.contains("Popover") }) != true
            else { return false }
            action()
            return true
        }
    }
    let enabled: Bool
    let action: () -> Void
    func makeNSView(context: Context) -> Handle { Handle() }
    func updateNSView(_ view: Handle, context: Context) { view.action = enabled ? action : nil }
}

/// The sidebar and the panel share one surface, set off from the chat by a line.
private struct HelixPane: ViewModifier {
    let line: Alignment

    func body(content: Content) -> some View {
        content
            .background(HelixBackdrop(color: .helixSidebar))
            .clipped()
            // Panes touch the chat, so a theme without frames still needs the line.
            .overlay(alignment: line) {
                Color.helixFrame.frame(width: max(1, HelixStyle.current.frame)).allowsHitTesting(false)
            }
    }
}

/// Custom themes color system secondary text too. The default leaves it to AppKit.
private struct HelixInks: ViewModifier {
    func body(content: Content) -> some View {
        if HelixStyle.current.inks {
            content.foregroundStyle(Color.helixConversation, Color.helixOutput, Color.helixMuted).tint(.helixMint)
        } else {
            content
        }
    }
}

/// AppKit invalidates cursor rectangles when a pane goes away during a drag.
private struct HelixResizeCursor: NSViewRepresentable {
    final class Handle: NSView {
        override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
    func makeNSView(context: Context) -> Handle { Handle() }
    func updateNSView(_ view: Handle, context: Context) {}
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
            Text("Start a conversation. You can choose a project later.")
                .foregroundStyle(.secondary)
                .font(.system(size: 14))
                .multilineTextAlignment(.center)
            HStack(spacing: 10) {
                Button("New Chat") { session.newChat() }
                    .buttonStyle(.helixPrimary)
                    .disabled(!session.connected || session.working.contains("newChat"))
                if !session.canStart && !session.needsModelSelection {
                    Button(session.provider.flag("connected") ? "Review ChatGPT Plan" : "Sign in with ChatGPT…") {
                        session.openSettings("chatgpt")
                    }
                }
            }
            .controlSize(.large)
            .padding(.top, 6)
            if session.fixture {
                Label("Isolated test session", systemImage: "testtube.2").foregroundStyle(.secondary)
            } else if !session.provider.flag("connected") {
                Text("Helix uses your ChatGPT plan. Chat history stays on this Mac.")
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
    let compact: Bool
    @State private var filter = ""
    @State private var searching = false
    @ObservedObject private var layout = HelixLayout.shared
    @ObservedObject private var archive = HelixArchive.shared
    @FocusState private var focused: Bool

    private func search(_ open: Bool) {
        searching = open
        if open { layout.editing = false }
        if open { focused = true } else { filter = "" }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 3) {
                if session.controlsInset == 0 {
                    HelixCoil().fill(Color.helixConversation)
                        .frame(width: 18, height: 18).accessibilityHidden(true)
                    Text("Helix").font(.system(size: 14, weight: .semibold)).padding(.leading, 5).accessibilityAddTraits(.isHeader)
                }
                Spacer(minLength: 0)
                if !session.settingsOpen {
                    HelixIconButton("magnifyingglass", "Search (⌘F)", selected: searching) { search(!searching) }
                    HelixIconButton("clock", "Schedules (⌘2)", selected: session.page == .scheduled) {
                        session.show(.scheduled)
                    }
                    .disabled(!session.connected)
                    HelixIconButton("archivebox", "Archived Chats", selected: archive.browsing && !searching && !layout.editing) {
                        let open = !archive.browsing || searching || layout.editing
                        search(false)
                        layout.editing = false
                        archive.browsing = open
                    }
                }
                if compact || !session.settingsOpen {
                    HelixIconButton("sidebar.left", "Hide Sidebar (⌘B)") { session.sidebar = false }
                }
            }
            .foregroundStyle(Color.helixControl)
            .imageScale(.small)
            .padding(.leading, 10)
            // The strip shares its center line with the native window controls.
            .frame(height: 36)
            .padding(.bottom, 10)
            .background(HelixDragRegion())
            ZStack {
                // Kept underneath, so the list returns at the same place.
                chats
                    .opacity(session.settingsOpen ? 0 : 1)
                    .disabled(session.settingsOpen)
                    // Hiding alone leaves the rows of the list readable.
                    .accessibilityElement(children: session.settingsOpen ? .ignore : .contain)
                    .accessibilityHidden(session.settingsOpen)
                if session.settingsOpen {
                    HelixSettingsSidebar(model: session.settings) {
                        if compact { session.sidebar = false }
                    } onBack: {
                        if compact { session.sidebar = false }
                        session.closeSettings()
                    }
                    .transition(.offset(x: 12).combined(with: .opacity))
                }
            }
            .helixMotion(HelixMotion.quick, value: session.settingsOpen)
        }
        .padding(.horizontal, 8)
        .task(id: session.searchRequest) {
            guard let request = session.searchRequest else { return }
            search(true)
            await Task.yield()
            guard session.searchRequest == request, !Task.isCancelled else { return }
            focused = true
            session.searchRequest = nil
        }
    }

    private var chats: some View {
        VStack(spacing: 0) {
            if layout.editing {
                HelixSidebarEditor(session: session)
            } else {
                // Search takes the place of the button, so the list stays still.
                if searching {
                    HStack(spacing: 6) {
                        HelixGlyph(.search).frame(width: 20).foregroundStyle(Color.helixMuted)
                        TextField("Find chats", text: $filter)
                            .textFieldStyle(.plain)
                            .focused($focused)
                            .onExitCommand { search(false) }
                        HelixIconButton("xmark", "Close search", size: 22) { search(false) }
                            .foregroundStyle(Color.helixMuted)
                    }
                    .padding(.leading, 9).padding(.trailing, 5)
                    .frame(height: 32)
                    .background(Color.helixCanvas, in: HelixShape(7, .continuous))
                    .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
                } else {
                    HelixNewChatButton { session.newChat() }
                        .disabled(!session.connected)
                }
                HelixSidebarList(session: session, filter: filter) { project, section in
                    search(false)
                    session.newChat(in: project, section: section)
                }
            }
            if !session.stopped { HelixUpdateButton(session: session) }
            Color.helixLine.frame(height: 1).padding(.horizontal, -8)
            VStack(spacing: 1) {
                HelixBackgroundButton(session: session)
                HelixAccountButton(session: session)
            }
            .padding(.vertical, 6)
        }
    }
}

/// The one filled row, so the way to start is never mistaken for a chat.
private struct HelixNewChatButton: View {
    let action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                HelixGlyph(.plus).frame(width: 20)
                Text("New Chat").fontWeight(.medium)
                Spacer(minLength: 0)
                Text("⌘N").font(.system(size: 11)).foregroundStyle(Color.helixMuted).opacity(hover && isEnabled ? 1 : 0)
            }
            .padding(.horizontal, 9)
            .frame(height: 32)
            .background(hover && isEnabled ? Color.helixPress : .helixTint, in: HelixShape(7, .continuous))
            .opacity(isEnabled ? 1 : 0.45)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("New Chat")
        .onHover { hover = $0 }
    }
}

/// What the service is doing across every chat, and the controls that affect
/// it. The menu bar offers the same actions when the window is closed.
@MainActor private struct HelixBackgroundButton: View {
    @ObservedObject var session: HelixSession
    @State private var presented = false
    @State private var hover = false

    private var working: [HelixObject] {
        session.threads.filter { ["running", "ready"].contains($0.string("status")) || Self.hasAgents($0) }
    }
    private var waiting: [HelixObject] {
        session.threads.filter { ["waiting", "paused"].contains($0.string("status")) && !Self.hasAgents($0) }
    }
    /// A chat that waits for its own agents is still working.
    private static func hasAgents(_ thread: HelixObject) -> Bool {
        !((thread["agents"] as? [NSNumber]) ?? []).isEmpty
    }
    private var schedules: [HelixObject] {
        session.snapshot.rows("schedules").filter { !["finished", "cancelled"].contains($0.string("status")) }
    }

    private static func count(_ number: Int, _ one: String, _ many: String) -> String {
        number == 1 ? "1 " + one : "\(number) " + many
    }

    private var title: String {
        if session.stopped { return "Service stopped" }
        if !session.connected { return "Reconnecting" }
        if !working.isEmpty { return Self.count(working.count, "chat working", "chats working") }
        return waiting.isEmpty ? "All quiet" : "Nothing running"
    }

    private var detail: String {
        var parts: [String] = []
        if !waiting.isEmpty { parts.append("\(waiting.count) waiting") }
        if !schedules.isEmpty { parts.append(Self.count(schedules.count, "schedule", "schedules")) }
        return parts.joined(separator: ", ")
    }

    private var liveSchedules: Int { schedules.filter { $0.string("status") != "paused" }.count }

    private var stopEffect: String {
        var parts: [String] = []
        let runs = working.count + waiting.count
        if runs > 0 { parts.append("Interrupts " + Self.count(runs, "chat", "chats")) }
        if liveSchedules > 0 { parts.append((parts.isEmpty ? "Pauses " : "pauses ") + Self.count(liveSchedules, "schedule", "schedules")) }
        return parts.joined(separator: ", ")
    }

    private var state: HelixState {
        session.stopped || !session.connected ? .stop : !working.isEmpty ? .run : waiting.isEmpty ? .done : .wait
    }

    var body: some View {
        Button { presented.toggle() } label: {
            HStack(spacing: 10) {
                HelixStrand(state: state, hue: state == .run ? .mint : .machine)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).font(.system(size: 12, weight: .medium)).lineLimit(1)
                    if !detail.isEmpty {
                        Text(detail).font(.system(size: 11)).foregroundStyle(Color.helixMuted).lineLimit(1)
                    }
                }
                Spacer(minLength: 4)
                HelixGlyph(.chevu, size: 12).foregroundStyle(Color.helixFaint)
            }
            .padding(.horizontal, 9)
            .frame(minHeight: detail.isEmpty ? 32 : 42)
            .background(presented ? Color.helixSelection : hover ? .helixHover : .clear,
                        in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .accessibilityLabel("Background work")
        .accessibilityValue([title, detail].filter { !$0.isEmpty }.joined(separator: ", "))
        .help("What Helix is doing in every chat")
        .popover(isPresented: $presented, arrowEdge: .top) { details }
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 2) {
            let chats = working + waiting
            VStack(alignment: .leading, spacing: 1) {
                Text("In the background").fontWeight(.semibold).accessibilityAddTraits(.isHeader)
                Text(session.stopped ? "The service is stopped. Schedules won’t run." : "Keeps going with the window closed")
                    .font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, 9).padding(.vertical, 5)
            if chats.isEmpty && !session.stopped {
                Text("Nothing is running.")
                    .foregroundStyle(Color.helixOutput).padding(.horizontal, 9).padding(.vertical, 6)
            }
            ForEach(chats.prefix(8), id: \.recordID) { chat in
                let agents = (chat["agents"] as? [NSNumber])?.map(\.intValue) ?? []
                HelixPopoverRow(action: { close { session.show(.chat(chat.recordID)) } }) {
                    HelixStrand(state: HelixState(chat.string("status")))
                    explained(chat.string("title", "New Chat"), note(chat, agents: agents.count))
                    Spacer(minLength: 6)
                    HelixPips(hues: agents.map(HelixHue.agent))
                }
            }
            if let next = schedules.filter({ $0.number("next_due") > 0 && $0.string("status") != "paused" })
                .min(by: { $0.number("next_due") < $1.number("next_due") }) {
                HelixPopoverRow(action: { close { session.show(.scheduled) } }) {
                    HelixGlyph(.clock).frame(width: 18).foregroundStyle(Color.helixMuted)
                    explained(next.string("title"), "Next run " + stamp(next.number("next_due")))
                }
            }
            let wake = session.snapshot.object("wake")
            if wake.string("status") == "scheduled", wake.number("at") > 0 {
                let at = wake.number("at")
                let task = schedules.first { $0.flag("wake") && [at, at + 60].contains($0.number("next_due")) }
                HelixPopoverRow(action: { close { session.show(.scheduled) } }) {
                    HelixGlyph(.power).frame(width: 18).foregroundStyle(Color.helixMuted)
                    explained(session.fixture ? "Simulated wake" : "Mac wake requested",
                              stamp(at) + (task.map { " for “" + $0.string("title") + "”" } ?? "") + ", not guaranteed")
                }
            }
            Color.helixLine.frame(height: 1).padding(.vertical, 5)
            action("Close Window", hint: "⌘W") { NSApp.mainWindow?.performClose(nil) }
            action("Quit Interface", note: "The service keeps running", hint: "⌘Q") { NSApp.terminate(nil) }
            if session.stopped {
                action("Start Helix Service") { session.start() }
            } else {
                action("Stop Helix Service…", note: stopEffect, ink: .helixBad) { session.confirmStop() }
            }
        }
        .font(.system(size: 13))
        .foregroundStyle(Color.helixConversation)
        .padding(7)
        .frame(width: 304)
        .helixPopoverSurface()
    }

    private func note(_ chat: HelixObject, agents: Int) -> String {
        switch chat.string("status") {
        case "waiting": HelixWait(chat).title
        case "paused": "Paused"
        default: agents > 0 ? "Working with " + Self.count(agents, "agent", "agents") : "Working"
        }
    }

    private func stamp(_ time: Int64) -> String {
        plannerStamp(time, zone: TimeZone.current.identifier)
    }

    private func explained(_ title: String, _ note: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(verbatim: title).lineLimit(1)
            if !note.isEmpty {
                Text(verbatim: note).font(.system(size: 11)).foregroundStyle(Color.helixMuted).lineLimit(2)
            }
        }
        .padding(.vertical, note.isEmpty ? 0 : 4)
    }

    private func action(_ title: String, note: String = "", hint: String = "", ink: Color = .helixConversation,
                        perform: @escaping () -> Void) -> some View {
        HelixPopoverRow(action: { close(perform) }) {
            explained(title, note).foregroundStyle(ink)
            Spacer(minLength: 6)
            Text(hint).font(.system(size: 11)).foregroundStyle(Color.helixMuted)
        }
    }

    /// Let the popover go first, so a window or an alert never opens under it.
    private func close(_ then: @escaping () -> Void) {
        presented = false
        DispatchQueue.main.async(execute: then)
    }
}

struct HelixPopoverRow<Content: View>: View {
    let action: () -> Void
    @ViewBuilder let content: Content
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 9) { content }
                .padding(.horizontal, 9)
                .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                .background(hover ? Color.helixHover : .clear, in: HelixShape(8, .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .onHover { hover = $0 }
    }
}
