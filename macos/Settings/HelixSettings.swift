import AppKit
import SwiftUI

private enum SettingsPane: String, CaseIterable {
    case chatgpt, gmail, browser, background

    var title: String {
        switch self {
        case .chatgpt: "ChatGPT"
        case .gmail: "Gmail"
        case .browser: "Browser & Mac"
        case .background: "Background"
        }
    }

    var symbol: String {
        switch self {
        case .chatgpt: "bubble.left.and.bubble.right"
        case .gmail: "envelope"
        case .browser: "macwindow"
        case .background: "clock.arrow.circlepath"
        }
    }
}

@MainActor
struct HelixSettings: View {
    @State private var selection: SettingsPane?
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
         onChange: @escaping () -> Void, onStop: @escaping () -> Void) {
        self.transport = transport
        self.onStop = onStop
        self.onChange = onChange
        requestedPane = SettingsPane(rawValue: initialPane) ?? .chatgpt
        _selection = State(initialValue: requestedPane)
        _plan = StateObject(wrappedValue: SettingsSession("provider", transport, onChange, initial: snapshot["provider"]))
        _mail = StateObject(wrappedValue: SettingsSession("gmail", transport, onChange, initial: snapshot["gmail"]))
    }

    var body: some View {
        NavigationSplitView {
            VStack(spacing: 0) {
                List(SettingsPane.allCases, id: \.self, selection: $selection) { pane in
                    Label(pane.title, systemImage: pane.symbol)
                        .foregroundStyle(Color(nsColor: .labelColor))
                        .padding(.vertical, 4)
                        .listRowSeparator(.hidden)
                        .tag(pane)
                }
                .listStyle(.inset)
                Button {
                    setupDestination = .close
                    setupVisible = true
                } label: {
                    Label("Set Up Helix…", systemImage: "slider.horizontal.3")
                        .foregroundStyle(Color(nsColor: .labelColor))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.plain)
                .disabled(plan.pending != nil || mail.pending != nil)
                .padding(16)
            }
            .navigationSplitViewColumnWidth(min: 155, ideal: 172, max: 208)
        } detail: {
            let pane = selection ?? .chatgpt
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text(pane.title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    switch pane {
                    case .chatgpt:
                        ConnectorPane(session: plan) { ChatGPTPanel(session: plan, status: $0) }
                    case .gmail:
                        ConnectorPane(session: mail) { GmailPanel(session: mail, status: $0) }
                    case .background:
                        BackgroundPanel(transport: transport, onChange: onChange, onStop: onStop)
                    case .browser:
                        BrowserAccessView()
                    }
                }
                .frame(maxWidth: 640, alignment: .leading)
                .padding(24)
                .frame(maxWidth: .infinity)
            }
            .background(Color(nsColor: .windowBackgroundColor))
            .id(pane)
            .onChange(of: pane, initial: true) { refresh(pane) }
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
            onChange()
        }) {
            HelixSetupView(transport: transport, plan: plan, mail: mail, firstRun: false) { destination in
                setupDestination = destination
                setupVisible = false
            }
        }
        .frame(minWidth: 680, idealWidth: 770, minHeight: 485, idealHeight: 570)
    }

    private func refresh(_ pane: SettingsPane) {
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
        if let action = session.pending {
            HStack {
                ProgressView().controlSize(.small)
                if action == "login" {
                    Text(session.cancelling ? "Cancelling sign-in…" : "Continue in your browser.")
                    Spacer()
                    Button("Cancel") { session.cancelLogin() }.disabled(session.cancelling)
                } else {
                    Text("Updating…")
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
            VStack(alignment: .leading, spacing: 12, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 11))
                .overlay(RoundedRectangle(cornerRadius: 11).strokeBorder(.quaternary, lineWidth: 1))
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
