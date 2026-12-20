import AppKit
import Combine
import SwiftUI

private enum SettingsPane: String {
    case appearance, background, browser, chatgpt, gmail

    var title: String {
        switch self {
        case .appearance: "Appearance"
        case .chatgpt: "ChatGPT"
        case .gmail: "Gmail"
        case .browser: "Browser & Mac"
        case .background: "Background"
        }
    }

    var symbol: String {
        switch self {
        case .appearance: "textformat.size"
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

    func startRow(_ detail: String) -> some View {
        SettingsRow("Helix Service is stopped", detail: detail) {
            if let start = self.start { Button("Start Service", action: start) }
        }
    }
}

@MainActor
struct HelixSettings: View {
    @State private var selection: SettingsPane
    @StateObject private var service: SettingsService
    @StateObject private var appearance: HelixAppearance
    @StateObject private var plan: SettingsSession<PlanStatus>
    @StateObject private var mail: SettingsSession<MailStatus>
    @State private var setupVisible = false
    @State private var setupDestination = SetupDestination.close
    private let onStop: () -> Void
    private let onChange: () -> Void
    private let transport: Transport
    private let requestedPane: SettingsPane
    private let presentation = UUID()

    init(transport: Transport, initialPane: String = "chatgpt", snapshot: [String: Any] = [:],
         appearance: HelixAppearance? = nil, serviceStopped: Published<Bool>.Publisher? = nil,
         onStart: (() -> Void)? = nil, onChange: @escaping () -> Void, onStop: @escaping () -> Void) {
        _appearance = StateObject(wrappedValue: appearance ?? HelixAppearance())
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
                VStack(alignment: .leading, spacing: 22) {
                    Text(selection.title)
                        .font(.system(size: 22, weight: .semibold))
                        .accessibilityAddTraits(.isHeader)
                    switch selection {
                    case .appearance:
                        AppearancePanel(appearance: appearance)
                    case .chatgpt where service.stopped, .gmail where service.stopped:
                        SettingsGroup("Account") {
                            service.startRow("Start it to manage your \(selection.title) account.")
                        }
                    case .chatgpt:
                        ConnectorPane(session: plan) { ChatGPTPanel(session: plan, status: $0) }
                    case .gmail:
                        ConnectorPane(session: mail) { GmailPanel(session: mail, status: $0) }
                    case .background:
                        BackgroundPanel(transport: transport, service: service, onChange: onChange, onStop: onStop)
                    case .browser:
                        BrowserAccessView(service: service)
                    }
                }
                .frame(maxWidth: 620, alignment: .leading)
                .padding(30)
                .frame(maxWidth: .infinity)
            }
            .scrollBounceBehavior(.basedOnSize)
            .id(selection)
            .onChange(of: selection, initial: true) { refresh(selection) }
        }
        .background(Color.helixCanvas)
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
        .frame(minWidth: 680, idealWidth: 770, minHeight: 485, idealHeight: 570)
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            List(selection: Binding<SettingsPane?>(
                get: { selection }, set: { if let pane = $0 { selection = pane } }
            )) {
                heading("Preferences")
                row(.appearance)
                row(.background)
                row(.browser)
                heading("Accounts").padding(.top, 16)
                row(.chatgpt)
                row(.gmail)
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .padding(.top, 10)
            Divider().padding(.horizontal, 15)
            Button {
                setupDestination = .close
                setupVisible = true
            } label: {
                Label("Set Up Helix…", systemImage: "slider.horizontal.3")
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(plan.pending != nil || mail.pending != nil)
            .padding(18)
        }
        .frame(width: 188)
        .background(Color.helixSidebar)
    }

    private func heading(_ title: String) -> some View {
        Text(title).font(.system(size: 12, weight: .medium))
            .foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            .selectionDisabled().listRowSeparator(.hidden)
    }

    private func row(_ pane: SettingsPane) -> some View {
        Label {
            Text(pane.title)
        } icon: {
            Image(systemName: pane.symbol).frame(width: 19)
        }
        .foregroundStyle(.primary)
        .padding(.vertical, 5)
        .listRowSeparator(.hidden)
        .tag(pane)
    }

    private func refresh(_ pane: SettingsPane) {
        guard !service.stopped else { return }
        if pane == .chatgpt { plan.perform("status") }
        if pane == .gmail { mail.perform("status") }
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

    init(_ title: String, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 14, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .background(Color.helixPanel, in: RoundedRectangle(cornerRadius: 13))
                .overlay(RoundedRectangle(cornerRadius: 13).strokeBorder(Color.helixLine))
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
                    Text(detail).font(.callout).foregroundStyle(.secondary)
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
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
        }
    }
}
