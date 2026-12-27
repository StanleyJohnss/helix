import AppKit
import Combine
import SwiftUI

enum SettingsPane: String, CaseIterable {
    case overview, appearance, instructions, prompts, browser, background, chatgpt, gmail

    var title: String {
        switch self {
        case .overview: "Overview"
        case .appearance: "Appearance"
        case .instructions: "Instructions"
        case .prompts: "Prompts"
        case .chatgpt: "ChatGPT"
        case .gmail: "Gmail"
        case .browser: "Browser & Mac"
        case .background: "Background"
        }
    }

    var summary: String {
        switch self {
        case .overview: "Your ChatGPT account, Mac permissions, chat preferences and optional services."
        case .appearance: "Theme, accent, Dock icon, chat text and cards in empty chats."
        case .instructions: "What Helix should know or do in every chat, scheduled task and subagent."
        case .prompts: "Messages you send often. Type / in the message field to use one."
        case .chatgpt: "The account and plan your requests use."
        case .gmail: "The mailbox Helix can work with."
        case .browser: "How Helix uses websites and apps on this Mac."
        case .background: "Work that continues with the window closed."
        }
    }

    var symbol: String {
        switch self {
        case .overview: "square.grid.2x2"
        case .appearance: "circle.lefthalf.filled"
        case .instructions: "text.alignleft"
        case .prompts: "text.append"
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

/// The window keeps this for its whole life. Leaving Settings must not drop
/// unsaved instructions or a sign-in that continues in the browser.
@MainActor
final class HelixSettingsModel: ObservableObject {
    @Published private(set) var pane = SettingsPane.appearance
    private(set) var showCards = false
    let transport: Transport
    let service: SettingsService
    let appearance: HelixAppearance
    let instructions: InstructionsSession
    let prompts: PromptsSession
    let claude: ServiceSwitch
    let tip: ServiceSwitch
    let workflow: ServiceSwitch
    let plan: SettingsSession<PlanStatus>
    let mail: SettingsSession<MailStatus>
    let servers: SettingsSession<ServersStatus>
    let onChange: () -> Void
    let onStop: () -> Void

    init(transport: Transport, snapshot: [String: Any] = [:], appearance: HelixAppearance? = nil,
         serviceStopped: Published<Bool>.Publisher? = nil, onStart: (() -> Void)? = nil,
         onChange: @escaping () -> Void, onStop: @escaping () -> Void) {
        self.transport = transport
        self.appearance = appearance ?? HelixAppearance()
        self.onChange = onChange
        self.onStop = onStop
        service = SettingsService(serviceStopped, onStart: onStart)
        instructions = InstructionsSession(transport)
        prompts = PromptsSession()
        claude = ServiceSwitch("claude", transport)
        tip = ServiceSwitch("tip", transport) {
            NotificationCenter.default.post(name: .helixDailyTip, object: nil)
        }
        workflow = ServiceSwitch("workflow", transport) {
            NotificationCenter.default.post(name: .helixWorkflow, object: nil)
        }
        plan = SettingsSession("provider", transport, onChange, initial: snapshot["provider"])
        mail = SettingsSession("gmail", transport, onChange, initial: snapshot["gmail"])
        servers = SettingsSession("mcp", transport, onChange)
    }

    /// An empty name returns to the pane that was open last.
    func open(_ name: String) {
        if name == "cards" { select(.appearance, showCards: true) }
        else { select(SettingsPane(rawValue: name) ?? pane) }
    }

    func select(_ pane: SettingsPane, showCards: Bool = false) {
        self.showCards = showCards
        self.pane = pane
        refresh()
    }

    func refresh() {
        guard !service.stopped else { return }
        switch pane {
        case .overview:
            plan.perform("status")
            mail.perform("status")
            servers.perform("status")
        case .instructions:
            instructions.load()
            claude.load()
        case .chatgpt: plan.perform("status")
        case .appearance:
            tip.load()
            workflow.load()
        case .gmail: mail.perform("status")
        case .background, .browser, .prompts: break
        }
    }
}

/// Settings take the place of the chat, beside their own sidebar.
@MainActor
struct HelixSettings: View {
    @AppStorage(HelixDelivery.preferenceKey) private var followUpDelivery = HelixDelivery.nextSafe
    @ObservedObject private var model: HelixSettingsModel
    @ObservedObject private var service: SettingsService
    private let provider: HelixObject

    private let projects: [HelixObject]

    /// `provider` is the live account state. It carries the plan limits.
    init(model: HelixSettingsModel, provider: HelixObject = [:], projects: [HelixObject] = []) {
        self.projects = projects
        self.model = model
        self.service = model.service
        self.provider = provider
    }

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: 26) {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(model.pane.title)
                            .font(.system(size: 24, weight: .semibold))
                            .helixTitle(24)
                            .accessibilityAddTraits(.isHeader)
                            .accessibilityIdentifier("helix.settings.heading")
                        Text(model.pane.summary).foregroundStyle(Color.helixMuted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    content(reader)
                }
                .buttonStyle(.helixSoft)
                .frame(maxWidth: 660, alignment: .leading)
                .padding(.horizontal, 30)
                .padding(.top, 12)
                .padding(.bottom, 32)
                .frame(maxWidth: .infinity)
            }
            .defaultScrollAnchor(model.showCards ? .bottom : nil)
            .helixCleanScroll()
            .scrollBounceBehavior(.basedOnSize)
        }
        .id(model.pane)
        .onChange(of: service.stopped) { model.refresh() }
    }

    @ViewBuilder private func content(_ reader: ScrollViewProxy) -> some View {
        switch model.pane {
        case .overview:
            VStack(alignment: .leading, spacing: 14) {
                HelixSetupForm(transport: model.transport, plan: model.plan, mail: model.mail, service: service,
                               reader: reader, manage: { model.select(.chatgpt) }, restart: SetupDestination.requestRestart)
                Text(HelixSetupView.commandNotice).font(.callout).foregroundStyle(.secondary)
            }
            SettingsGroup("Chat") {
                SettingsRow("Follow-ups during a task", detail: followUpDelivery == .nextSafe
                            ? "Send as soon as possible without stopping work. This ends a timed wait early."
                            : "Wait for the final reply or the end of a wait.") {
                    Picker("Follow-ups during a task", selection: $followUpDelivery) {
                        Text(HelixDelivery.nextSafe.title).tag(HelixDelivery.nextSafe)
                        Text(HelixDelivery.afterTurn.title).tag(HelixDelivery.afterTurn)
                    }
                    .labelsHidden()
                    .accessibilityIdentifier("helix.settings.followUpDelivery")
                }
            }
            if !service.stopped { ServersPanel(session: model.servers) }
        case .appearance:
            AppearancePanel(appearance: model.appearance)
            if service.stopped {
                service.startRow("Start it to change workflow suggestions and daily tips.")
            } else {
                chatCards
            }
        case .instructions where service.stopped:
            service.startRow("Start it to view and edit your instructions.")
        case .instructions:
            InstructionsPanel(session: model.instructions)
            SettingsGroup("Project instructions") {
                ServiceSwitchPanel(
                    title: "Fall back to CLAUDE.md",
                    detail: "Use CLAUDE.md in project folders where AGENTS.md and AGENTS.override.md are missing or empty. Changes apply to new tasks.",
                    hint: "Applies to new tasks in projects without other instructions.",
                    session: model.claude)
            }
        case .prompts where service.stopped:
            service.startRow("Start it to view and edit your prompts.")
        case .prompts:
            PromptsPanel(transport: model.transport, projects: projects, session: model.prompts,
                         store: model.prompts.store)
        case .chatgpt where service.stopped, .gmail where service.stopped:
            service.startRow("Start it to manage your \(model.pane.title) account.")
        case .chatgpt:
            ConnectorPane(session: model.plan) { ChatGPTPanel(session: model.plan, status: $0, provider: provider) }
        case .gmail:
            ConnectorPane(session: model.mail) { GmailPanel(session: model.mail, status: $0) }
        case .background:
            BackgroundPanel(transport: model.transport, service: service, onChange: model.onChange, onStop: model.onStop)
            NoticesPanel()
            SettingsGroup("Quick entry") { HelixQuickKeySettings() }
        case .browser:
            BrowserAccessView(service: service)
        }
    }

    @ViewBuilder private var chatCards: some View {
        SettingsGroup("Suggestions") {
            ServiceSwitchPanel(
                title: "Workflow Suggestions",
                detail: """
                    Shows a card on an empty chat when enough work has piled up to look for repeated commands. \
                    Counting happens on this Mac and uses no tokens. A review starts only when you click it.
                    """,
                hint: "Shows suggestions based on repeated commands.",
                session: model.workflow)
        }
        SettingsGroup("Daily card") {
            ServiceSwitchPanel(
                title: "Daily tip from your chats",
                detail: """
                    Choose View → Daily Card to show the card. When you open an empty chat with the card enabled, Astra can write one tip a day using your ChatGPT plan. \
                    Helix sends the titles of up to 8 chats from the last 7 days and the first 300 characters of your latest message in each. \
                    Chats that used Gmail, scheduled tasks and messages that look like they hold a password or key are left out. \
                    This check can miss one. Turning this off deletes the tip.
                    """,
                hint: "Uses recent messages and your ChatGPT plan. Turning it off deletes the tip.",
                session: model.tip)
        }
    }
}

@MainActor
struct HelixSettingsSidebar: View {
    @ObservedObject private var model: HelixSettingsModel
    @FocusState private var focusedPane: SettingsPane?
    private let onSelect: () -> Void
    private let onBack: () -> Void

    init(model: HelixSettingsModel, onSelect: @escaping () -> Void, onBack: @escaping () -> Void) {
        self.model = model
        self.onSelect = onSelect
        self.onBack = onBack
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            HelixNavRow("Back", "chevron.left", id: "settings.back", hint: "Closes Settings. Escape also goes back.", action: onBack)
                .padding(.bottom, 8)
            ForEach(SettingsPane.allCases, id: \.self) { pane in
                if pane == .appearance { heading("Preferences") }
                if pane == .chatgpt { heading("Accounts") }
                HelixNavRow(pane.title, pane.symbol, id: "settings.pane.\(pane.rawValue)",
                            selected: pane == model.pane, hint: pane.summary) {
                    model.select(pane)
                    onSelect()
                }
                .focused($focusedPane, equals: pane)
                .onMoveCommand { direction in
                    let panes = SettingsPane.allCases
                    guard direction == .up || direction == .down, let index = panes.firstIndex(of: pane) else { return }
                    let next = index + (direction == .up ? -1 : 1)
                    guard panes.indices.contains(next) else { return }
                    model.select(panes[next])
                    focusedPane = panes[next]
                }
            }
            Spacer(minLength: 0)
        }
    }

    private func heading(_ title: String) -> some View {
        Text(title).font(.system(size: 11, weight: .medium))
            .foregroundStyle(Color.helixMuted).accessibilityAddTraits(.isHeader)
            .padding(.horizontal, 9)
            .frame(height: 26)
            .padding(.top, 10)
    }
}

// Keep in-flight authentication independent of which pane is visible. The service
// owns the browser callback and account identity, including on cancellation.
@MainActor
final class SettingsSession<Status: Decodable>: ObservableObject {
    @Published private(set) var status: Status?
    @Published private(set) var pending: String?
    /// The server a pending command is about.
    private(set) var subject: String?
    @Published private(set) var cancelling = false
    @Published private(set) var error: String?
    fileprivate let prefix: String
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
        subject = args["server"] as? String
        pending = action
        Task {
            do {
                status = try await request(action, args)
            } catch {
                self.error = error.localizedDescription
                // A disconnect may have cleared local tokens despite a failed revocation.
                status = action == "status" ? nil : try? await request("status")
            }
            if action == "logout", let id = args["account"] as? String,
               let plan = status as? PlanStatus,
               plan.accounts.first(where: { $0.id == id })?.connected != true {
                UsageWebsite.shared.disconnect(id)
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
                    .accessibilityIdentifier("helix.settings." + session.prefix + "retry")
            }
        }
        if let action = session.pending, action != "status" || session.status == nil {
            HStack {
                let status = action == "login" ? (session.cancelling ? "Cancelling sign-in…" : "Continue in your browser.")
                    : action == "status" ? "Checking account…" : "Updating…"
                ProgressView().controlSize(.small).helixStatus("settings." + session.prefix + "progress", status)
                Text(status).accessibilityHidden(true)
                if action == "login" {
                    Spacer()
                    Button("Cancel") { session.cancelLogin() }.disabled(session.cancelling)
                        .accessibilityIdentifier("helix.settings." + session.prefix + "cancel")
                        .accessibilityLabel("Cancel sign-in")
                        .accessibilityHint("Stops waiting for the browser to finish signing in.")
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
                .background(Color.helixPanel, in: HelixShape(12))
                .overlay {
                    if contrast == .increased {
                        HelixShape(12).strokeBorder(Color.helixPanelLine)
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
                .accessibilityHidden(true)
        }
        .onChange(of: message, initial: true) { AccessibilityNotification.Announcement(message).post() }
    }
}
