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
    @ObservedObject private var workspace = HelixBrowserBroker.shared.workspace
    @ObservedObject private var quickOpen = HelixQuickOpenState.shared
    @ObservedObject private var layout = HelixLayout.shared
    @State private var preferredBrowserWidth: CGFloat?
    @State private var panelDrag: CGFloat?
    @AppStorage("HelixSidebarWidth") private var savedSidebarWidth = 264.0
    @AppStorage("HelixPanelWidth") private var savedPanelWidth = 376.0
    @State private var sidebarDrag: (start: CGFloat, width: CGFloat)?
    @State private var peeking = false
    @State private var overSidebarButton = false
    @State private var coveredBrowser = false
    @State private var searchReturn: HelixFocusTarget?
    @FocusState private var searchFocused: Bool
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
    private static let minimumPanelWidth: CGFloat = 320
    /// What the chat keeps beside the panel, its margin included.
    private static let chatWidth: CGFloat = 424
    private static let minimumBrowserWidth: CGFloat = 336
    static let compactWidth: CGFloat = 760

    var body: some View {
        GeometryReader { proxy in
            let compact = proxy.size.width < Self.compactWidth
            // The list of settings has no other place, so a wide window keeps it.
            let sidebarShown = session.sidebar || !compact && session.settingsOpen
            let docked = !compact && sidebarShown
            let limit = min(Self.sidebarRange.upperBound, max(Self.sidebarRange.lowerBound, proxy.size.width - 520))
            let sidebarWidth = min(limit, max(Self.sidebarRange.lowerBound, sidebarDrag?.width ?? CGFloat(savedSidebarWidth)))
            let column = docked ? sidebarWidth : 0
            let available = proxy.size.width - column
            let wide = available >= 800
            let panel = session.shownPanel
            let panelLimit = wide ? max(560, available - Self.chatWidth) : available - 48
            let panelWidth = min(panelLimit, max(Self.minimumPanelWidth, panelDrag ?? CGFloat(savedPanelWidth)))
            // At intermediate widths a large panel can cover the chat instead of squeezing its controls.
            let splitPanel = wide && available - panelWidth >= Self.chatWidth
            let expanded = browser.isPresented && session.browserExpanded
            let canPeek = !sidebarShown && !expanded && !quickOpen.presented
            let preview = canPeek && peeking
            let sidebarVisible = sidebarShown || preview
            let sidebarOverlay = compact && sidebarShown && !expanded
            // Open with 488 points for chat. A drag can give it the same minimum as the other panels.
            let initialLimit = available - 488
            let splitBrowser = initialLimit >= Self.minimumBrowserWidth
            let covered = expanded || sidebarOverlay || (browser.isPresented ? !splitBrowser : panel != nil && !splitPanel)
            let maxBrowser = splitBrowser ? available - Self.chatWidth : available - (docked ? 30 : 88)
            let automatic = splitBrowser ? min(initialLimit, 560, max(380, (available * 0.42).rounded())) : 560
            let browserWidth = min(maxBrowser, max(Self.minimumBrowserWidth, preferredBrowserWidth ?? automatic))
            ZStack(alignment: .trailing) {
                VStack(spacing: 0) {
                    titlebar(docked)
                    banners
                    content
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(HelixBackdrop(color: .helixCanvas))
                .allowsHitTesting(!expanded)
                // An overlay may leave the underlying AppKit text views mounted.
                .accessibilityElement(children: covered ? .ignore : .contain)
                .accessibilityHidden(covered)
                .padding(.leading, expanded ? column : 0)
                .padding(.trailing, browser.isPresented ? (splitBrowser ? browserWidth : 0)
                         : (splitPanel && panel != nil ? panelWidth : 0))
                if browser.isPresented {
                    if !expanded && !splitBrowser { dim { browser.hideBrowser() } }
                    VStack(spacing: 0) {
                        HelixBrowserPanel(broker: browser, expanded: $session.browserExpanded, controlsInset: session.controlsInset,
                                          roots: session.workspaceRoots, changes: session.threadID == nil ? nil : {
                                              browser.openChanges(session: session)
                                          })
                        if !expanded, let panel, panel.isActivity {
                            Divider()
                            HelixSidePanel(session: session, inspector: panel, compact: true)
                                .frame(height: max(0, min(proxy.size.height - 241, proxy.size.height * 0.40)))
                                .background(Color.helixSidebar)
                                .helixLocalAccent(HelixStyle.current.colors.sidebarAccent)
                        }
                    }
                    .frame(width: expanded ? proxy.size.width : browserWidth)
                    .accessibilityHidden(sidebarOverlay)
                    .overlay(alignment: .leading) {
                        if !expanded {
                            HelixPaneDivider(id: "browser", label: "Workspace width", width: browserWidth,
                                             minimum: Self.minimumBrowserWidth, limit: maxBrowser,
                                             resize: { preferredBrowserWidth = $0 }, reset: { preferredBrowserWidth = nil })
                        }
                    }
                } else if let inspector = panel {
                    if !splitPanel {
                        dim { session.closePanel() }
                    }
                    HelixSidePanel(session: session, inspector: inspector)
                        .frame(width: panelWidth)
                        .accessibilityHidden(sidebarOverlay)
                        .accessibilityAction(.escape) { session.closePanel() }
                        .padding(.vertical, Self.margin)
                        .modifier(HelixPane(line: .leading))
                        .overlay(alignment: .leading) {
                            HelixPaneDivider(id: "inspector", label: "Panel width", width: panelWidth,
                                             minimum: Self.minimumPanelWidth, limit: panelLimit,
                                             resize: { panelDrag = $0 }, reset: { savedPanelWidth = 376 }) {
                                if let panelDrag { savedPanelWidth = Double(panelDrag) }
                                panelDrag = nil
                            }
                            .onDisappear { panelDrag = nil }
                        }
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .padding(.leading, expanded ? 0 : column)
            .overlay(alignment: .leading) {
                ZStack(alignment: .leading) {
                    if compact && sidebarShown { dim { session.sidebar = false } }
                    if sidebarVisible {
                        sidebar(width: sidebarWidth, compact: compact, preview: preview)
                            .overlay(alignment: .trailing) {
                                if docked {
                                    sidebarResizer(width: sidebarWidth, limit: limit)
                                    .offset(x: 3)
                                }
                            }
                            .transition(.move(edge: .leading))
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                .helixMotion(HelixMotion.slide, value: sidebarVisible)
                .opacity(expanded ? 0 : 1)
                .allowsHitTesting(sidebarVisible && !expanded)
                .accessibilityHidden(!sidebarVisible || expanded)
            }
            .overlay(alignment: .top) {
                // The list has its own place for this, when it is on screen.
                if !expanded, !session.settingsOpen, !sidebarVisible || layout.editing {
                    HelixArchivedNote(session: session).frame(width: 300).padding(.top, 58)
                }
            }
            .accessibilityHidden(quickOpen.presented)
            .helixMotion(HelixMotion.slide, value: panel != nil)
            .helixMotion(HelixMotion.slide, value: sidebarShown)
            .overlay {
                if quickOpen.presented { HelixQuickOpen(session: session, size: proxy.size) }
            }
            .modifier(HelixSidebarHover(enabled: canPeek, width: sidebarWidth, overButton: overSidebarButton,
                                        editing: searchFocused || layout.editing, peeking: $peeking))
            .onChange(of: compact, initial: true) { _, value in
                if value && session.sidebar {
                    // A window resize already moves the sidebar. Do not run a
                    // second removal transition over the newly compact layout.
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) { session.sidebar = false }
                }
            }
            .onChange(of: splitPanel, initial: true) { _, splitPanel in
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) {
                    session.narrow = !splitPanel
                }
            }
            .onChange(of: session.page) {
                quickOpen.close()
                if compact { session.sidebar = false }
            }
            // Choosing the chat that is already open also uncovers it.
            .onChange(of: session.visits) {
                session.browserExpanded = false
                if compact { session.sidebar = false }
            }
            .onChange(of: session.settingsOpen) { _, open in
                quickOpen.close()
                session.browserExpanded = false
                if open {
                    if compact { session.sidebar = false }
                    // Only the user's panel can cover Settings. Astra's task
                    // window stays mounted independently while we hide it.
                    coveredBrowser = browser.isPresented && !splitBrowser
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
                sidebarDrag = nil
                session.browserExpanded = false
                if open {
                    session.coverPanel()
                    if compact { session.sidebar = false }
                } else {
                    session.uncoverPanel(wide: splitPanel)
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
                if !compact || open { session.browserExpanded = false }
                if compact && open { browser.hideBrowser() }
            }
            .onChange(of: sidebarVisible) { _, visible in
                if !visible {
                    HelixLayout.shared.editing = false
                    // The sidebar can still be mounted during its exit animation.
                    if searchFocused { searchReturn?.restore() }
                    searchReturn = nil
                }
            }
            .onChange(of: session.sidebarRequest) { if session.sidebarRequest != nil { session.browserExpanded = false } }
            .onChange(of: expanded) { if !expanded { session.markViewed() } }
        }
        .font(typography.regular(13))
        .environment(\.helixType, typography)
        .environment(\.helixWindowVisible, visibility.visible)
        .background(Color.helixCanvas)
        .helixStandardSurface()
        .modifier(HelixInks())
        // A new theme redraws everything, AppKit text and layers included.
        .id(HelixStyle.current.renderID)
        .onAppear { browser.observeAppearance(session.appearance) }
        .onPreferenceChange(HelixUnsavedForm.self) { session.appearance.unsavedForm = $0 }
        .onChange(of: quickOpen.presented) { _, open in
            if !open { session.appearance.resumeIfNeeded() }
        }
        .sheet(item: $session.dialog) { HelixProjectDialog(session: session, dialog: $0) }
        .environment(\.helixImages, MarkdownImage.Context(roots: session.workspaceRoots) { images, index in
            HelixImageGallery.show(images.map { HelixGalleryImage(url: $0.url, title: $0.title) }, at: index)
        })
        .environment(\.openURL, OpenURLAction { url in
            if let address = HelixDocumentAddress(url: url, roots: session.workspaceRoots) {
                browser.openDocument(address)
                return .handled
            }
            guard let checked = HelixFormat.webURL(url.absoluteString) else { return .discarded }
            return .systemAction(checked)
        })
    }

    private func sidebarResizer(width: CGFloat, limit: CGFloat) -> some View {
        func clamped(_ value: CGFloat) -> CGFloat { min(limit, max(Self.sidebarRange.lowerBound, value.rounded())) }
        return Color.clear
            .frame(width: 7)
            .contentShape(Rectangle())
            .background(HelixResizeCursor())
            .onTapGesture(count: 2) { savedSidebarWidth = 264 }
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                .onChanged { value in
                    let start = sidebarDrag?.start ?? width
                    sidebarDrag = (start, clamped(start + value.translation.width))
                }
                .onEnded { value in
                    guard let current = sidebarDrag else { return }
                    sidebarDrag = nil
                    savedSidebarWidth = Double(clamped(current.start + value.translation.width))
                })
            .onDisappear { sidebarDrag = nil }
            .accessibilityIdentifier("helix.sidebar.width")
            .accessibilityLabel("Sidebar width")
            .accessibilityHint("Adjusts the width in 32-point steps.")
            .accessibilityAction(named: "Reset sidebar width") { savedSidebarWidth = 264 }
            .accessibilityValue("\(Int(width)) points")
            .accessibilityAdjustableAction { direction in
                savedSidebarWidth = Double(clamped(width + (direction == .increment ? 32 : -32)))
            }
    }

    private func sidebar(width: CGFloat, compact: Bool, preview: Bool) -> some View {
        HelixSidebar(session: session, compact: compact, preview: preview, searchReturn: $searchReturn, focused: $searchFocused)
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
        let thread = session.thread
        let started = !session.composingNewChat && thread?.flag("empty") == false
        return HStack(spacing: 9) {
            if !docked {
                HelixShowSidebar(session: session)
                    .accessibilityHidden(peeking)
                    .onHover { overSidebarButton = $0 }
                    .onDisappear { overSidebarButton = false }
                    .padding(.leading, max(0, session.controlsInset - 14))
            }
            if session.settingsOpen {
                if !docked {
                    HelixIconButton("chevron.left", "Back (Esc)", id: "settings.back",
                                    hint: "Closes Settings and returns to the previous page.") { session.closeSettings() }
                    Text("Settings").fontWeight(.semibold)
                }
            } else if let thread {
                if !started {
                    Text("New chat").fontWeight(.semibold).helixTitle(14)
                } else {
                    HelixProjectBar(session: session, draft: session.draft(thread.recordID),
                                    threadID: thread.recordID, chatTitle: thread.string("title", "New Chat"))
                }
            }
            Spacer(minLength: 0)
            if browser.agentTab != nil {
                HelixIconButton("eye", "Watch Browser", id: "browser.watch",
                                hint: "Shows Astra’s current browser tab.", action: browser.watchBrowser)
            }
            if browser.paused {
                Button("Resume Control", action: browser.resume).buttonStyle(.helixSoft)
            } else if browser.hasControl {
                Button("Take Control") { browser.handoff() }
                    .buttonStyle(.helixPrimary)
                    .help("Stop automated input and take control of the window")
            }
            if !docked { HelixUpdateButton(session: session) }
            if started && !session.settingsOpen {
                if !docked {
                    HelixIconButton("square.and.pencil", "New Chat", id: "chat.new",
                                    hint: "Opens a standalone draft.") { session.newChat() }
                        .disabled(!session.connected)
                }
                if !browser.isPresented {
                    HelixIconButton("rectangle.3.group", workspace.fresh.isEmpty ? "Show Workspace (⇧⌘B)" : "Show Workspace, new item (⇧⌘B)", id: "browser.show",
                                    hint: "Opens Workspace beside the chat.",
                                    value: workspace.fresh.isEmpty ? "" : "New item") {
                        browser.showBrowser()
                    }
                    .overlay(alignment: .topTrailing) {
                        if !workspace.fresh.isEmpty {
                            Circle().fill(Color.helixMint).frame(width: 6, height: 6).padding(3).accessibilityHidden(true)
                        }
                    }
                }
                if session.current { HelixActivityButton(session: session) }
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 52)
        .font(typography.regular(13))
        .foregroundStyle(Color.helixConversation)
        .background(HelixDragRegion())
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Window toolbar")
        .accessibilityIdentifier("helix.window.toolbar")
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
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Color.helixAmber).accessibilityHidden(true)
                Text(error).textSelection(.enabled).lineLimit(4)
                Spacer()
                HelixIconButton("xmark", "Dismiss", id: "error.dismiss",
                                hint: "Closes this message.") { session.failure = nil }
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
                HelixSettings(model: session.settings, provider: session.provider, projects: session.projects)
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
                // One view for every chat. Building the page and the composer again
                // costs more than showing another chat in them.
                HelixChat(session: session, threadID: id, draft: session.draft(id))
            case .scheduled:
                ScheduledTasksView(
                    state: session.scheduleState, transport: session.transport, service: session.settings.service,
                    snapshot: session.snapshot,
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
                  window.attachedSheet == nil, (window.firstResponder as? NSTextView)?.isEditable != true,
                  !HelixBrowserBroker.shared.hasBrowserFocus(in: window),
                  !HelixBrowserBroker.shared.workspace.hasFocus(in: window),
                  // Escape closes an open popover first.
                  !window.helixHasPopover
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
            .helixLocalAccent(HelixStyle.current.colors.sidebarAccent)
            .clipped()
            // Panes touch the chat, so a theme without frames still needs the line.
            .overlay(alignment: line) {
                Color.helixFrame.frame(width: max(1, HelixStyle.current.frame)).allowsHitTesting(false)
            }
    }
}

private struct HelixPaneDivider: View {
    let id: String
    let label: String
    let width: CGFloat
    let minimum: CGFloat
    let limit: CGFloat
    let resize: (CGFloat) -> Void
    let reset: () -> Void
    var finish: () -> Void = {}
    @State private var hovered = false

    private func adjust(_ value: CGFloat) {
        resize(min(limit, max(minimum, value.rounded())))
    }

    var body: some View {
        HelixPaneHandle(width: width, resize: adjust, reset: reset, finish: finish)
            .frame(width: 13)
            .background {
                (hovered ? Color.helixMint : Color.helixFrame).frame(width: hovered ? 2 : 1)
            }
            .onHover { hovered = $0 }
            .offset(x: -6)
            .accessibilityElement()
            .accessibilityLabel(label)
            .accessibilityIdentifier("helix." + id + ".width")
            .accessibilityValue("\(Int(width)) points")
            .accessibilityHint("Adjusts the width in 32-point steps.")
            .accessibilityAction(named: "Reset width", reset)
            .accessibilityAdjustableAction {
                adjust(width + ($0 == .increment ? 32 : -32))
                finish()
            }
    }
}

/// Keep the drag in AppKit as the pointer crosses between the chat and WebKit.
struct HelixPaneHandle: NSViewRepresentable {
    let width: CGFloat
    let resize: (CGFloat) -> Void
    let reset: () -> Void
    let finish: () -> Void

    final class Handle: NSView {
        var divider: HelixPaneHandle?
        private var rightEdge: CGFloat?

        override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
        override var mouseDownCanMoveWindow: Bool { false }
        override func mouseDown(with event: NSEvent) {
            guard let divider else { return }
            if event.clickCount == 2 {
                rightEdge = nil
                divider.reset()
            } else {
                rightEdge = event.locationInWindow.x + divider.width
            }
        }
        override func mouseDragged(with event: NSEvent) {
            if let rightEdge { divider?.resize(rightEdge - event.locationInWindow.x) }
        }
        override func mouseUp(with event: NSEvent) {
            rightEdge = nil
            divider?.finish()
        }
    }

    func makeNSView(context: Context) -> Handle { Handle() }
    func updateNSView(_ view: Handle, context: Context) { view.divider = self }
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

/// A temporary sidebar must stay mounted while a row owns a dialog or an edit.
struct HelixKeepSidebarOpen: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

/// Tracking the stationary window keeps the slide from triggering a mouse exit
/// and leaves the edge available for clicks in the chat.
private struct HelixSidebarHover: ViewModifier {
    let enabled: Bool
    let width: CGFloat
    let overButton: Bool
    let editing: Bool
    @Binding var peeking: Bool
    private enum Zone { case edge, sidebar, outside }
    @State private var zone = Zone.outside
    @State private var inUse = false

    private var target: Zone? {
        guard enabled else { return nil }
        if peeking && (editing || inUse) { return .sidebar }
        return overButton && zone == .sidebar ? .edge : zone
    }

    func body(content: Content) -> some View {
        content
            .onPreferenceChange(HelixKeepSidebarOpen.self) { inUse = $0 }
            .onContinuousHover { phase in
                guard enabled else { return }
                let next: Zone
                switch phase {
                case .active(let point):
                    next = point.x < 8 ? .edge : point.x < width ? .sidebar : .outside
                case .ended: next = .outside
                }
                if zone != next { zone = next }
            }
            .task(id: target) {
                guard let target else {
                    peeking = false
                    zone = .outside
                    return
                }
                // Brief passes over the edge and small excursions outside are harmless.
                guard target != .sidebar, peeking != (target == .edge) else { return }
                try? await Task.sleep(for: .milliseconds(target == .edge ? 140 : 180))
                if !Task.isCancelled { peeking = target == .edge }
            }
    }
}

@MainActor private struct HelixShowSidebar: View {
    let session: HelixSession

    var body: some View {
        HelixIconButton("sidebar.left", "Show Sidebar (⌘B)", id: "sidebar.show",
                        hint: "Shows the chat list and project navigation.") { session.sidebar = true }
    }
}

@MainActor private struct HelixSidebar: View {
    @ObservedObject var session: HelixSession
    let compact: Bool
    let preview: Bool
    @State private var filter = ""
    private var searching: Bool { searchReturn != nil }
    @ObservedObject private var layout = HelixLayout.shared
    @ObservedObject private var archive = HelixArchive.shared
    @Binding var searchReturn: HelixFocusTarget?
    @FocusState.Binding var focused: Bool

    private var showingArchive: Bool { archive.browsing && !searching && !layout.editing }

    private func showArchive(_ open: Bool) {
        search(false)
        layout.editing = false
        archive.browsing = open
    }

    private func search(_ open: Bool) {
        if open {
            if !searching {
                filter = ""
                searchReturn = HelixFocusTarget(in: session.mainWindow)
            }
            layout.editing = false
            focused = true
        } else {
            let previous = searchReturn
            searchReturn = nil
            filter = ""
            focused = false
            DispatchQueue.main.async {
                if !searching && !HelixQuickOpenState.shared.presented { previous?.restore() }
            }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: preview ? 2 : 3) {
                if preview {
                    // Keep the toggle under the pointer so a click still pins the list.
                    HelixShowSidebar(session: session)
                } else if session.controlsInset == 0 {
                    HelixCoil().fill(Color.helixConversation)
                        .frame(width: 18, height: 18).accessibilityHidden(true)
                    Text("Helix").font(.system(size: 14, weight: .semibold)).padding(.leading, 5).accessibilityAddTraits(.isHeader)
                }
                Spacer(minLength: 0)
                if !session.settingsOpen {
                    HelixIconButton("magnifyingglass", "Search (⌘K)", id: "sidebar.search",
                                    hint: "Opens or closes chat search. Command-F also opens it.",
                                    value: searching ? "Open" : "Closed",
                                    selected: searching) { search(!searching) }
                    HelixIconButton("clock", "Schedules (⌘2)", id: "sidebar.schedules",
                                    hint: "Shows scheduled tasks and their history.",
                                    selected: session.page == .scheduled) {
                        session.show(.scheduled)
                    }
                    .disabled(!session.connected)
                    HelixIconButton("archivebox", "Archived Chats (⌘4)", id: "sidebar.archivedChats",
                                    hint: "Switches between active and archived chats.", selected: showingArchive) {
                        showArchive(!showingArchive)
                    }
                }
                if !preview && (compact || !session.settingsOpen) {
                    HelixIconButton("sidebar.left", "Hide Sidebar (⌘B)", id: "sidebar.hide",
                                    hint: "Gives the chat more space.") { session.sidebar = false }
                }
            }
            .foregroundStyle(Color.helixControl)
            .imageScale(.small)
            .padding(.leading, preview ? max(14, session.controlsInset) - 8 : 10)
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
        .accessibilityElement(children: .contain)
        .accessibilityLabel(session.settingsOpen ? "Settings sidebar" : "Chat sidebar")
        .accessibilityIdentifier("helix.sidebar")
        .accessibilityAddTraits(compact && !preview ? .isModal : [])
        .task(id: session.sidebarRequest) {
            guard let request = session.sidebarRequest else { return }
            switch request {
            case .search:
                search(true)
                await Task.yield()
                guard session.sidebarRequest == request, !Task.isCancelled else { return }
                focused = true
            case .archive: showArchive(true)
            case .toggleArchive: showArchive(!showingArchive)
            }
            session.sidebarRequest = nil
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
                            .accessibilityIdentifier("helix.sidebar.searchField")
                            .accessibilityLabel("Find chats")
                            .accessibilityHint("Filters the sidebar. Escape clears the filter and returns to the previous field.")
                            .textFieldStyle(.plain)
                            .focused($focused)
                            .onExitCommand { if session.mainWindow?.helixComposing != true { search(false) } }
                        HelixIconButton("xmark", "Close search", id: "sidebar.closeSearch",
                                        hint: "Clears the filter and returns to the previous field.",
                                        size: 22) { search(false) }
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
                HelixSidebarList(session: session, filter: searching ? filter : "", searchOpen: searching) { project, section in
                    search(false)
                    session.newChat(in: project, section: section)
                }
            }
            if !session.stopped { HelixUpdateStatus(session: session) }
            Color.helixLine.frame(height: 1).padding(.horizontal, -8).accessibilityHidden(true)
            HelixAccountButton(session: session)
                .padding(.vertical, 7)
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
        .accessibilityHint("Opens a standalone draft. Command-N.")
        .accessibilityIdentifier("helix.sidebar.newChat")
        .onHover { hover = $0 }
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
        .onHover { hover = $0 }
    }
}
