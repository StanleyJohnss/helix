import AppKit
import SwiftUI

@MainActor
struct BackgroundPanel: View {
    let transport: Transport
    let onChange: () -> Void
    let onStop: (() -> Void)?
    @State private var agentStatus = HelixServices.Registration.checking
    @State private var wakeStatus = HelixServices.Registration.checking
    @State private var running: Bool?
    @State private var check = 0
    @State private var busy = false
    @State private var warning: String?
    @State private var disabling: Service?

    private enum Service: String, Identifiable {
        case agent, wake
        var id: String { rawValue }
        var title: String { self == .agent ? "Start at macOS login" : "Wake this Mac" }
        var consequence: String {
            switch self {
            case .agent: "Turning off automatic startup may interrupt running tasks. Open Helix after each Mac login to resume scheduling. The wake helper stays separate."
            case .wake: "Helix will cancel its wake requests and remove the helper for all users on this Mac. Tasks can still run when the Mac is available."
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: onStop == nil ? 14 : 22) {
            if let warning { SettingsWarning(message: warning) }
            if let onStop {
                SettingsGroup("Helix service") { sessionStatus(onStop) }
                SettingsGroup("Scheduled tasks") { services }
            } else {
                services
            }
            if agentStatus == .incomplete || wakeStatus == .incomplete {
                SettingsWarning(message: "A helper is missing. Reinstall the complete Helix app.")
            }
            #if !HELIX_UI_TESTING
            Button("Open Login Items…") { HelixServices.openSettings() }
            #endif
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .disabled(busy)
        .task(id: check) {
            agentStatus = HelixServices.agentRegistration
            wakeStatus = HelixServices.wakeRegistration
            if onStop != nil {
                let connected = await transport.serviceRunning()
                if !Task.isCancelled { running = connected }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            check += 1
            if wakeStatus == .approval && HelixServices.wakeEnabled {
                update { try await syncWake() }
            }
        }
        .alert(item: $disabling) { service in
            Alert(
                title: Text("Turn off “\(service.title)”?"),
                message: Text(service.consequence),
                primaryButton: .destructive(Text("Turn off")) { set(service, enabled: false) },
                secondaryButton: .cancel()
            )
        }
    }

    @ViewBuilder private var services: some View {
        serviceRow(.agent, status: agentStatus)
        Divider()
        serviceRow(.wake, status: wakeStatus)
        if busy { ProgressView("Updating…").controlSize(.small) }
    }

    @ViewBuilder private func sessionStatus(_ stop: @escaping () -> Void) -> some View {
        if let running {
            HStack(spacing: 10) {
                Image(systemName: running ? "checkmark.circle.fill" : "bolt.slash")
                    .foregroundStyle(running ? Color.green : .secondary)
                    .accessibilityHidden(true)
                SettingsRow(running ? "Running in this session" : "No connection") {
                    Button("Stop Helix Service…", role: .destructive, action: stop)
                }
            }
            if running {
                Text("You can quit the interface. Tasks keep running until you log out of macOS.")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                Button("Check again") { check += 1 }
            }
        } else {
            ProgressView("Checking the current session…").controlSize(.small)
        }
    }

    private func serviceRow(_ service: Service, status: HelixServices.Registration) -> some View {
        SettingsRow(service.title, detail: detail(for: service, status: status)) {
            HStack(spacing: 10) {
                Text(status.rawValue).font(.callout).foregroundStyle(.secondary)
                if status.registered {
                    Button("Turn off…") { disabling = service }
                        .accessibilityLabel("Turn off \(service.title)")
                } else if status.canEnable {
                    Button(service == .wake ? "Turn on…" : "Turn on") { set(service, enabled: true) }
                        .accessibilityLabel("Turn on \(service.title)")
                        .help(service == .wake ? "Requires administrator approval." : "Start Helix when you log in to this Mac.")
                }
            }
        }
    }

    private func detail(for service: Service, status: HelixServices.Registration) -> String {
        switch (service, status) {
        case (.agent, .approval):
            "Allow Helix to run in the background in Login Items."
        case (.agent, .unavailable), (.agent, .unconfirmed):
            "Open Helix after each login until macOS confirms automatic startup."
        case (.agent, _):
            "Resume schedules at login without opening Helix."
        case (.wake, .developerID):
            "Tasks run when your Mac is available. Scheduled wake requires a notarized build signed with Developer ID."
        case (.wake, .approval):
            "An administrator needs to approve the wake helper in Login Items."
        case (.wake, .enabled):
            "Choose which tasks can wake your Mac in Scheduled Tasks. The screen stays locked."
        case (.wake, _):
            "Tasks run when your Mac is available. Waking it for a schedule requires administrator approval."
        }
    }

    private func set(_ service: Service, enabled: Bool) {
        update {
            switch service {
            case .agent:
                try await HelixServices.setAgent(enabled)
            case .wake:
                try await HelixServices.setWake(enabled)
                try await syncWake()
            }
        }
    }

    private func syncWake() async throws {
        let reply = try await transport.send("wake.refresh") as? [String: Any]
        if HelixServices.wakeEnabled { warning = reply?["error"] as? String }
    }

    private func update(_ change: @escaping () async throws -> Void) {
        guard !busy else { return }
        busy = true
        warning = nil
        Task {
            defer {
                busy = false
                check += 1
                onChange()
            }
            do { try await change() }
            catch { warning = error.localizedDescription }
        }
    }
}
