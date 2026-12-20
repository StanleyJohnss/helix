import AppKit
import SwiftUI

@MainActor
struct HelixWindow: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var browser = HelixBrowserBroker.shared
    @State private var preferredBrowserWidth: CGFloat?
    @State private var dragStart: CGFloat?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.displayScale) private var scale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var typography: HelixTypography {
        var type = session.typography
        type.soften = scheme == .dark && contrast == .standard && scale >= 2
        return type
    }

    var body: some View {
        GeometryReader { proxy in
            let compact = proxy.size.width < 735
            let docked = !compact && session.sidebar
            // Let the sidebar narrow before a pinned inspector has to overlay the chat.
            let sidebarWidth = min(257, max(234, proxy.size.width - 840))
            let available = proxy.size.width - (docked ? sidebarWidth : 0)
            let wide = available >= 840
            let panel = session.shownPanel
            let inChat = !wide && panel?.isActivity == true && !browser.isPresented
            let maxBrowser = available - 488
            let splitBrowser = maxBrowser >= 336
            let preferred = preferredBrowserWidth ?? min(560, max(380, (available * 0.42).rounded()))
            let browserWidth = splitBrowser ? min(maxBrowser, max(336, preferred)) : min(560, available - (docked ? 30 : 88))
            ZStack(alignment: .trailing) {
                VStack(spacing: 0) {
                    titlebar(docked)
                    banners
                    content(inline: inChat ? panel : nil)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.helixCanvas)
                .padding(.trailing, browser.isPresented ? (splitBrowser ? browserWidth : 0)
                         : (wide && panel != nil ? 352 : 0))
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
                            if splitBrowser { browserDivider(width: browserWidth, maximum: maxBrowser) }
                        }
                } else if let inspector = panel, !inChat {
                    if !wide { dim { session.inspector = nil } }
                    HelixSidePanel(session: session, inspector: inspector)
                        .frame(width: wide ? 352 : min(430, available - (docked ? 30 : 88)))
                        .background(Color.helixSidebar)
                        .overlay(alignment: .leading) { Color.helixLine.frame(width: 1) }
                }
            }
            .padding(.leading, docked ? sidebarWidth : 0)
            .overlay(alignment: .leading) {
                if compact && session.sidebar { dim { session.sidebar = false } }
                if session.sidebar { sidebar(width: sidebarWidth).transition(.move(edge: .leading)) }
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: session.sidebar)
            .onChange(of: compact, initial: true) { _, value in
                if value && session.sidebar {
                    // A window resize already moves the sidebar. Do not run a
                    // second removal transition over the newly compact layout.
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) { session.sidebar = false }
                }
            }
            .onChange(of: session.page) {
                if compact { session.sidebar = false }
            }
            .onChange(of: session.inspector != nil) { _, open in
                if open {
                    if !session.activityPinned { session.closeActivity() }
                    browser.hideBrowser()
                }
            }
            .onChange(of: browser.isPresented) { _, open in
                dragStart = nil
                if open {
                    session.inspector = nil
                    if compact { session.sidebar = false }
                }
            }
            .onChange(of: session.sidebar) { _, open in
                if compact && open { browser.hideBrowser() }
            }
        }
        .font(typography.regular(13))
        .environment(\.helixType, typography)
        .background(Color.helixCanvas)
        .helixStandardSurface()
        .sheet(item: $session.dialog) { HelixProjectDialog(session: session, dialog: $0) }
        .environment(\.openURL, OpenURLAction { url in
            guard let checked = HelixFormat.webURL(url.absoluteString) else { return .discarded }
            return .systemAction(checked)
        })
    }

    private func browserDivider(width: CGFloat, maximum: CGFloat) -> some View {
        Color.clear
            .frame(width: 7)
            .contentShape(Rectangle())
            .background(HelixResizeCursor())
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                .onChanged { value in
                    if dragStart == nil { dragStart = width }
                    preferredBrowserWidth = min(maximum, max(336, (dragStart ?? width) - value.translation.width))
                }
                .onEnded { _ in dragStart = nil })
            .accessibilityLabel("Browser width")
            .accessibilityValue("\(Int(width)) points")
            .accessibilityAdjustableAction { direction in
                preferredBrowserWidth = min(maximum, max(336, width + (direction == .increment ? 32 : -32)))
            }
            .offset(x: -3)
    }

    private func sidebar(width: CGFloat) -> some View {
        HelixSidebar(session: session)
            .font(typography.regular(13))
            .foregroundStyle(Color.helixConversation)
            .frame(width: width)
            .background(Color.helixSidebar)
            .overlay(alignment: .trailing) { Color.helixLine.frame(width: 1) }
    }

    private func dim(_ close: @escaping () -> Void) -> some View {
        Color.black.opacity(0.12).onTapGesture(perform: close).accessibilityHidden(true)
    }

    private func titlebar(_ docked: Bool) -> some View {
        HStack(spacing: 9) {
            if !docked {
                if session.controlsInset > 0 { Color.clear.frame(width: max(0, session.controlsInset - 23)) }
                HelixIconButton("sidebar.left", "Show Sidebar (⌘B)") { session.sidebar = true }
            }
            if let thread = session.thread {
                if !session.composingNewChat && !thread.flag("empty") {
                    HelixProjectBar(session: session, draft: session.draft(thread.recordID),
                                    threadID: thread.recordID, inHeader: true)
                        .frame(maxWidth: 144, alignment: .leading)
                        .fixedSize(horizontal: true, vertical: false)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .medium)).foregroundStyle(.tertiary)
                }
                Text(thread.string("title", "New Chat")).fontWeight(.medium).lineLimit(1)
            } else {
                switch session.page {
                case .scheduled: EmptyView()
                case .questions: Text("Questions").fontWeight(.semibold)
                default: Text("Helix").fontWeight(.semibold)
                }
            }
            Spacer(minLength: 0)
            if browser.hasControl {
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
                HelixActivityButton(session: session)
            }
            if !docked {
                HelixIconButton("square.and.pencil", "New Chat") { session.newChat() }
                    .disabled(!session.connected)
            }
            if !browser.isPresented {
                HelixIconButton("sidebar.right", "Show Browser") { browser.showBrowser() }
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

    @ViewBuilder private func content(inline: HelixInspector?) -> some View {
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
                    HelixChat(session: session, threadID: id, draft: session.draft(id), inlinePanel: inline).id(id)
                } else {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            case .questions:
                HelixInbox(session: session)
            case .scheduled:
                ScheduledTasksView(
                    transport: session.transport, snapshot: session.snapshot,
                    onChange: session.reload, onRun: session.showRun, onSettings: session.openSettings
                )
            }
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
                    .buttonStyle(.borderedProminent)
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

/// The mascot from helixTemplate@2x, drawn on the same 36-unit grid.
/// The sidebar is larger than the menu-bar bitmap, including on Retina.
private struct HelixMascot: Shape {
    func path(in rect: CGRect) -> Path {
        var mark = Path()
        mark.move(to: CGPoint(x: 7.5, y: 8.2))
        mark.addCurve(to: CGPoint(x: 22, y: 4.5), control1: CGPoint(x: 8.3, y: 0.9), control2: CGPoint(x: 17.8, y: -1.5))
        mark.addCurve(to: CGPoint(x: 31.8, y: 14.5), control1: CGPoint(x: 28.4, y: 2.4), control2: CGPoint(x: 33.3, y: 8.2))
        mark.addCurve(to: CGPoint(x: 28, y: 28.6), control1: CGPoint(x: 37.4, y: 18.8), control2: CGPoint(x: 35, y: 27.7))
        mark.addCurve(to: CGPoint(x: 14, y: 32.1), control1: CGPoint(x: 26.4, y: 35), control2: CGPoint(x: 18.4, y: 37))
        mark.addCurve(to: CGPoint(x: 3.8, y: 22), control1: CGPoint(x: 7.8, y: 34.1), control2: CGPoint(x: 1.9, y: 28.2))
        mark.addCurve(to: CGPoint(x: 7.5, y: 8.2), control1: CGPoint(x: -1.2, y: 17.7), control2: CGPoint(x: 1, y: 9.5))
        mark.closeSubpath()
        for x: CGFloat in [13.1, 20.6] {
            mark.addRoundedRect(in: CGRect(x: x, y: 12.6, width: 4.25, height: 6.7), cornerSize: CGSize(width: 2.1, height: 2.1))
        }
        return mark.applying(CGAffineTransform(translationX: rect.minX, y: rect.minY)
            .scaledBy(x: rect.width / 36, y: rect.height / 36))
    }
}

@MainActor private struct HelixSidebar: View {
    @ObservedObject var session: HelixSession
    @State private var filter = ""
    @State private var searching = false
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 7) {
                HStack(spacing: 7) {
                    HelixMascot()
                        .fill(style: FillStyle(eoFill: true))
                        .frame(width: 26, height: 26)
                        .accessibilityHidden(true)
                    Text("Helix")
                        .font(.system(size: 19, weight: .bold, design: .rounded))
                        .tracking(0.15)
                        .offset(y: 1)
                        .accessibilityAddTraits(.isHeader)
                }
                .foregroundStyle(Color.helixConversation)
                .frame(height: 32)
                .allowsHitTesting(false)
                Spacer(minLength: 0)
                HelixIconButton("sidebar.left", "Hide Sidebar (⌘B)") { session.sidebar = false }
                HelixIconButton("magnifyingglass", "Find chats") {
                    searching.toggle()
                    if searching { focused = true } else { filter = "" }
                }
            }
            .foregroundStyle(Color.helixControl)
            .imageScale(.small)
            .padding(.leading, 1.5)
            .padding(.trailing, -2)
            // Leave the native window controls and their drag strip clear.
            .padding(.top, session.controlsInset > 0 ? 40 : 16)
            .padding(.bottom, 14)
            .background(HelixDragRegion())
            if searching {
                TextField("Find chats", text: $filter)
                    .textFieldStyle(.roundedBorder)
                    .focused($focused)
                    .onExitCommand { searching = false; filter = "" }
                    .padding(.horizontal, 6).padding(.bottom, 9)
            }
            VStack(spacing: 2) {
                HelixNavRow("New Chat", "square.and.pencil", hint: "⌘N") {
                    filter = ""
                    searching = false
                    session.newChat()
                }
                HelixNavRow("Scheduled Tasks", "calendar", selected: session.page == .scheduled) {
                    session.show(.scheduled)
                }
            }
            .disabled(!session.connected)
            HelixSidebarList(session: session, filter: filter) { project in
                filter = ""
                searching = false
                session.newChat(in: project)
            }
            if !session.stopped { HelixUpdateButton(session: session) }
            Divider().padding(.vertical, 8)
            HelixAccountButton(session: session)
                .padding(.bottom, 12)
                .help("Settings…")
        }
        .padding(.horizontal, 10)
        .task(id: session.searchRequest) {
            guard let request = session.searchRequest else { return }
            searching = true
            await Task.yield()
            guard session.searchRequest == request, !Task.isCancelled else { return }
            focused = true
            session.searchRequest = nil
        }
    }
}

private struct HelixNavRow: View {
    let title: String
    let icon: String
    let selected: Bool
    let hint: String
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ title: String, _ icon: String, selected: Bool = false, hint: String = "", action: @escaping () -> Void) {
        self.title = title
        self.icon = icon
        self.selected = selected
        self.hint = hint
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon).frame(width: 16)
                Text(title).font(.system(size: 14)).lineLimit(1)
                Spacer(minLength: 2)
                if !hint.isEmpty {
                    Text(hint)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.leading, 2.5)
            .padding(.trailing, 10)
            .frame(height: 33)
            .background(selected ? Color.primary.opacity(0.092) : (hovering && isEnabled) ? .helixTint : Color.clear,
                        in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityValue(hint)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hovering = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hovering = false } }
        .onDisappear { hovering = false }
    }
}

@MainActor private struct HelixAccountButton: View {
    @ObservedObject private var accountNames = HelixAccountNames.shared
    @ObservedObject var session: HelixSession
    @State private var hover = false

    var body: some View {
        let provider = session.provider
        let signedIn = provider.flag("connected") && !provider.flag("pending_removal")
        let title = session.fixture ? "Test session" : accountNames.name(for: provider)
        Button {
            hover = false
            session.openSettings("chatgpt")
        } label: {
            HStack(spacing: 9) {
                if signedIn {
                    Text(verbatim: String(title.prefix(2)).uppercased())
                        .font(.system(size: 9, weight: .medium))
                        .frame(width: 21, height: 21)
                        .background(Color.helixControl.opacity(0.32), in: Circle())
                        .accessibilityHidden(true)
                }
                Text(verbatim: title).lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "gearshape").accessibilityHidden(true)
            }
            .foregroundStyle(hover ? Color.helixConversation : .helixOutput)
            .padding(.horizontal, 9)
            .frame(height: 34)
            .background(hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .accessibilityLabel(signedIn ? "Settings for " + title : title)
    }
}
