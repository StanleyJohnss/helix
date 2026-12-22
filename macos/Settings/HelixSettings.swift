import AppKit
import Combine
import SwiftUI

private enum SettingsPane: String, CaseIterable {
    case appearance, instructions, safety, background, browser, chatgpt, gmail

    var title: String {
        switch self {
        case .appearance: "Appearance"
        case .instructions: "Instructions"
        case .safety: "Protected Mode"
        case .chatgpt: "ChatGPT"
        case .gmail: "Gmail"
        case .browser: "Browser & Mac"
        case .background: "Background"
        }
    }

    var symbol: String {
        switch self {
        case .appearance: "circle.lefthalf.filled"
        case .instructions: "text.alignleft"
        case .safety: "lock.shield"
        case .chatgpt: "bubble.left.and.bubble.right"
        case .gmail: "envelope"
        case .browser: "macwindow"
        case .background: "clock.arrow.circlepath"
        }
    }
}

/// This is the user's explicit stop, distinct from a transient failure to
/// reach the service. Reading preferences must never undo it.
@MainActor
final class SettingsService: ObservableObject {
    @Published private(set) var stopped = false
    let start: (() -> Void)?
    // Keep a single in-flight registration across pane switches and setup.
    lazy var background = BackgroundControls()

    init(_ stopped: Published<Bool>.Publisher? = nil, onStart: (() -> Void)? = nil) {
        self.start = onStart
        stopped?.removeDuplicates().assign(to: &$stopped)
    }

    func startRow(_ detail: String, title: String = "Helix service is stopped") -> some View {
        SettingsRow(title, detail: detail) {
            if let start = self.start { Button("Start Service", action: start) }
        }
    }
}

@MainActor
struct HelixSettings: View {
    static let initialSize = NSSize(width: 770, height: 612)
    @State private var selection: SettingsPane
    @StateObject private var service: SettingsService
    @StateObject private var appearance: HelixAppearance
    @StateObject private var instructions: InstructionsSession
    @StateObject private var protection: ServiceSwitch
    @StateObject private var tip: ServiceSwitch
    @StateObject private var plan: SettingsSession<PlanStatus>
    @StateObject private var mail: SettingsSession<MailStatus>
    @State private var setupVisible = false
    @State private var setupDestination = SetupDestination.close
    @FocusState private var focusedPane: SettingsPane?
    private let onStop: () -> Void
    private let onChange: () -> Void
    private let transport: Transport
    private let requestedPane: SettingsPane
    private let presentation = UUID()

    init(transport: Transport, initialPane: String = "chatgpt", snapshot: [String: Any] = [:],
         appearance: HelixAppearance? = nil, serviceStopped: Published<Bool>.Publisher? = nil,
         onStart: (() -> Void)? = nil, onChange: @escaping () -> Void, onStop: @escaping () -> Void) {
        _appearance = StateObject(wrappedValue: appearance ?? HelixAppearance())
        _instructions = StateObject(wrappedValue: InstructionsSession(transport))
        _protection = StateObject(wrappedValue: ServiceSwitch("protected", transport))
        _tip = StateObject(wrappedValue: ServiceSwitch("tip", transport) {
            NotificationCenter.default.post(name: .helixDailyTip, object: nil)
        })
        _service = StateObject(wrappedValue: SettingsService(serviceStopped, onStart: onStart))
        self.transport = transport
        self.onStop = onStop
        self.onChange = onChange
        requestedPane = SettingsPane(rawValue: initialPane) ?? .chatgpt
        _selection = State(initialValue: requestedPane)
        _plan = StateObject(wrappedValue: SettingsSession("provider", transport, onChange, initial: snapshot["provider"]))
        _mail = StateObject(wrappedValue: SettingsSession("gmail", transport, onChange, initial: snapshot["gmail"]))
    }

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            Color.helixLine.frame(width: 1)
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    Text(selection.title)
                        .font(.system(size: 22, weight: .semibold))
                        .accessibilityAddTraits(.isHeader)
                    switch selection {
                    case .appearance:
                        AppearancePanel(appearance: appearance)
                    case .instructions where service.stopped:
                        service.startRow("Start it to view and edit your instructions.")
                    case .instructions:
                        InstructionsPanel(session: instructions)
                    case .safety where service.stopped:
                        service.startRow("Start it to view and change protected mode.")
                    case .safety:
                        ServiceSwitchPanel(
                            title: "Protected mode",
                            detail: """
                                Optional, for projects you don't trust. Commands run in a sandbox: they see only the chat's project, not your other files, and have no network. \
                                Web search, MCP, Gmail, Mac control and scheduling are off. \
                                When protected mode is off, tasks can use all your files and the network without asking.
                                """,
                            session: protection)
                    case .chatgpt where service.stopped, .gmail where service.stopped:
                        service.startRow("Start it to manage your \(selection.title) account.")
                    case .chatgpt:
                        ConnectorPane(session: plan) { ChatGPTPanel(session: plan, status: $0) }
                        SettingsGroup("Daily card") {
                            ServiceSwitchPanel(
                                title: "Daily tip from your chats",
                                detail: """
                                    Once a day, when you open an empty chat, Astra writes a tip about your recent work. It uses your ChatGPT plan. \
                                    Helix sends the titles of up to 8 chats from the last 7 days and the first 300 characters of your latest message in each. \
                                    Chats that used Gmail, scheduled tasks and messages that look like they hold a password or key are left out. \
                                    This check can miss one. Turning this off deletes the tip.
                                    """,
                                session: tip)
                        }
                    case .gmail:
                        ConnectorPane(session: mail) { GmailPanel(session: mail, status: $0) }
                    case .background:
                        BackgroundPanel(transport: transport, service: service, onChange: onChange, onStop: onStop)
                    case .browser:
                        BrowserAccessView(service: service)
                    }
                }
                .frame(maxWidth: 620, alignment: .leading)
                .padding(.horizontal, 30)
                .padding(.top, 36)
                .padding(.bottom, 24)
                .frame(maxWidth: .infinity)
            }
            .helixCleanScroll()
            .scrollBounceBehavior(.basedOnSize)
            .id(selection)
            .onChange(of: selection, initial: true) { refresh(selection) }
        }
        .background(Color.helixCanvas)
        .helixStandardSurface()
        .onChange(of: service.stopped) {
            if !service.stopped { refresh(selection) }
        }
        .onChange(of: presentation) {
            if selection == requestedPane { refresh(requestedPane) }
            selection = requestedPane
        }
        .sheet(isPresented: $setupVisible, onDismiss: {
            switch setupDestination {
            case .close: break
            case .settings(let pane): selection = SettingsPane(rawValue: pane) ?? .chatgpt
            case .restart: SetupDestination.requestRestart()
            }
            if !service.stopped { onChange() }
        }) {
            HelixSetupView(transport: transport, plan: plan, mail: mail, firstRun: false, service: service) { destination in
                setupDestination = destination
                setupVisible = false
            }
        }
        .frame(minWidth: 680, idealWidth: Self.initialSize.width, minHeight: 485, idealHeight: Self.initialSize.height)
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(SettingsPane.allCases, id: \.self) { pane in
                if pane == .appearance { heading("Preferences") }
                if pane == .chatgpt { heading("Accounts").padding(.top, 18) }
                SettingsNavigationButton(pane.title, symbol: pane.symbol, selected: pane == selection) {
                    selection = pane
                }
                .focused($focusedPane, equals: pane)
                .onMoveCommand { direction in
                    let panes = SettingsPane.allCases
                    guard direction == .up || direction == .down, let index = panes.firstIndex(of: pane) else { return }
                    let next = index + (direction == .up ? -1 : 1)
                    guard panes.indices.contains(next) else { return }
                    selection = panes[next]
                    focusedPane = selection
                }
            }
            Spacer(minLength: 12)
            Divider().padding(.horizontal, 8).padding(.bottom, 6)
            SettingsNavigationButton("Set Up Helix…", symbol: "slider.horizontal.3") {
                setupDestination = .close
                setupVisible = true
            }
            .disabled(plan.pending != nil || mail.pending != nil)
        }
        .padding(10)
        .padding(.top, 36)
        .frame(width: 188)
        .background(Color.helixSidebar)
    }

    private func heading(_ title: String) -> some View {
        Text(title).font(.system(size: 12, weight: .medium))
            .foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            .padding(.leading, 10).padding(.bottom, 5)
    }

    private func refresh(_ pane: SettingsPane) {
        guard !service.stopped else { return }
        if pane == .instructions { instructions.load() }
        if pane == .safety { protection.load() }
        if pane == .chatgpt { plan.perform("status"); tip.load() }
        if pane == .gmail { mail.perform("status") }
    }
}

private struct SettingsNavigationButton: View {
    let title: String
    let symbol: String
    let selected: Bool
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ title: String, symbol: String, selected: Bool = false, action: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.selected = selected
        self.action = action
    }

    var body: some View {
        Button {
            hovering = false
            action()
        } label: {
            HStack(spacing: 9) {
                Image(systemName: symbol).frame(width: 17).accessibilityHidden(true)
                Text(title).fontWeight(selected ? .medium : .regular)
            }
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: 33, alignment: .leading)
            .background(selected ? Color.primary.opacity(0.092) : (hovering && isEnabled) ? .helixTint : .clear,
                        in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .onHover { hovering = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hovering = false } }
        .onDisappear { hovering = false }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

// Keep in-flight authentication independent of which pane is visible. The service
// owns the browser callback and account identity, including on cancellation.
@MainActor
final class SettingsSession<Status: Decodable>: ObservableObject {
    @Published private(set) var status: Status?
    @Published private(set) var pending: String?
    @Published private(set) var cancelling = false
    @Published private(set) var error: String?
    private let prefix: String
    private let transport: Transport
    private let onChange: () -> Void

    init(_ connector: String, _ transport: Transport, _ onChange: @escaping () -> Void, initial: Any? = nil) {
        prefix = connector + "."
        self.transport = transport
        self.onChange = onChange
        if let initial = initial as? [String: Any], let data = try? JSONSerialization.data(withJSONObject: initial) {
            status = try? JSONDecoder().decode(Status.self, from: data)
        }
    }

    private func request(_ action: String, _ args: [String: Any] = [:]) async throws -> Status {
        let response = try await transport.send(prefix + action, args)
        let data = try JSONSerialization.data(withJSONObject: response, options: .fragmentsAllowed)
        return try JSONDecoder().decode(Status.self, from: data)
    }

    func perform(_ action: String, _ args: [String: Any] = [:]) {
        guard pending == nil else { return }
        error = nil
        pending = action
        Task {
            do {
                status = try await request(action, args)
            } catch {
                self.error = error.localizedDescription
                // A disconnect may have cleared local tokens despite a failed revocation.
                status = action == "status" ? nil : try? await request("status")
            }
            pending = nil
            cancelling = false
            if action != "status" { onChange() }
        }
    }

    func cancelLogin() {
        guard pending == "login", !cancelling else { return }
        cancelling = true
        Task {
            do {
                _ = try await transport.send(prefix + "cancel_login")
            } catch {
                guard pending == "login" else { return }
                self.error = error.localizedDescription
                cancelling = false
            }
        }
    }
}

@MainActor
struct ConnectorPane<Status: Decodable, Content: View>: View {
    @ObservedObject var session: SettingsSession<Status>
    @ViewBuilder let content: (Status) -> Content

    var body: some View {
        #if HELIX_UI_TESTING
        Label("Isolated test data. Account changes are disabled.", systemImage: "testtube.2")
            .foregroundStyle(.secondary)
        #endif
        if let error = session.error {
            SettingsWarning(message: error)
            if session.status == nil && session.pending == nil {
                Button("Try again") { session.perform("status") }
            }
        }
        if let action = session.pending, action != "status" || session.status == nil {
            HStack {
                ProgressView().controlSize(.small)
                if action == "login" {
                    Text(session.cancelling ? "Cancelling sign-in…" : "Continue in your browser.")
                    Spacer()
                    Button("Cancel") { session.cancelLogin() }.disabled(session.cancelling)
                } else {
                    Text(action == "status" ? "Checking account…" : "Updating…")
                }
            }
        }
        if let status = session.status {
            #if HELIX_UI_TESTING
            content(status).disabled(true)
            #else
            content(status).disabled(session.pending != nil)
            #endif
        }
    }
}

struct SettingsGroup<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content
    @Environment(\.colorSchemeContrast) private var contrast

    init(_ title: String, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 14, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(Color.helixPanel, in: RoundedRectangle(cornerRadius: 12))
                .overlay {
                    if contrast == .increased {
                        RoundedRectangle(cornerRadius: 12).strokeBorder(Color.helixPanelLine)
                    }
                }
        }
    }
}

struct SettingsRow<Control: View>: View {
    let title: String
    let detail: String?
    @ViewBuilder let control: () -> Control

    init(_ title: String, detail: String? = nil, @ViewBuilder control: @escaping () -> Control) {
        self.title = title
        self.detail = detail
        self.control = control
    }

    var body: some View {
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).fontWeight(.medium)
                if let detail {
                    Text(detail).font(.callout).foregroundStyle(.secondary).lineSpacing(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            control().fixedSize()
        }
    }
}

struct SettingsWarning: View {
    let message: String

    var body: some View {
        Label {
            Text(message).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Color.helixAmber)
        }
    }
}
