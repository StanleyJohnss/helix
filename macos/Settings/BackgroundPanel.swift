import AppKit
import SwiftUI

@MainActor
struct BackgroundPanel: View {
    let transport: Transport
    let onChange: () -> Void
    let onStop: () -> Void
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
            case .agent: "Turning off automatic startup may interrupt running tasks. Open Helix after each macOS login to resume scheduling. The wake helper has a separate setting."
            case .wake: "Helix will cancel its wake requests and remove the helper for all users on this Mac. Tasks can still run when the Mac is available."
            }
        }
    }

    var body: some View {
        if let warning { SettingsWarning(message: warning) }
        if busy { ProgressView("Updating background services…").controlSize(.small) }
        SettingsGroup("Helix service") {
            sessionStatus
            Divider()
            serviceRow(.agent, status: agentStatus)
            switch agentStatus {
            case .approval:
                SettingsWarning(message: "Allow Helix to run in the background in Login Items.")
            case .incomplete:
                SettingsWarning(message: "The startup helper is missing or damaged. Reinstall the complete Helix app.")
            case .unconfirmed, .unavailable:
                Text("Until macOS confirms startup, open Helix after each Mac login. Your ChatGPT sign-in is separate.")
                    .foregroundStyle(.secondary)
            case .off:
                Text("Turn this on to resume schedules when you log in to your Mac. Your ChatGPT sign-in is separate.")
                    .foregroundStyle(.secondary)
            case .enabled:
                Text("macOS starts the service when you log in to your Mac.").foregroundStyle(.secondary)
            case .fixture, .developerID, .checking:
                EmptyView()
            }
        }
        .disabled(busy)
        .task(id: check) {
            agentStatus = HelixServices.agentRegistration
            wakeStatus = HelixServices.wakeRegistration
            let connected = await transport.serviceRunning()
            if !Task.isCancelled { running = connected }
        }
        SettingsGroup("Scheduled wake") {
            serviceRow(.wake, status: wakeStatus)
            switch wakeStatus {
            case .developerID:
                Text("This build can run tasks while your Mac is awake. Waking it requires a notarized copy of Helix signed with Developer ID.")
            case .incomplete:
                SettingsWarning(message: "The wake helper is missing or damaged. Reinstall the complete Helix app.")
            case .approval:
                SettingsWarning(message: "An administrator needs to approve the wake helper in Login Items.")
            default:
                Text("The wake helper needs administrator approval. Choose which tasks can wake your Mac in Scheduled Tasks. Waking doesn’t unlock the screen.")
            }
            if wakeStatus != .enabled {
                Label("Run when Mac is available", systemImage: "clock").foregroundStyle(.secondary)
            }
        }
        .disabled(busy)
        Group {
            #if HELIX_UI_TESTING
            Text("System changes are disabled in the test build.").foregroundStyle(.secondary)
            #else
            Button("Open Login Items…") { HelixServices.openSettings() }.disabled(busy)
            #endif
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

    @ViewBuilder private var sessionStatus: some View {
        if let running {
            HStack {
                Label {
                    Text(running ? "Running in this session" : "No connection")
                } icon: {
                    Image(systemName: running ? "checkmark.circle.fill" : "bolt.slash")
                        .foregroundStyle(running ? Color.green : .secondary)
                }
                Spacer()
                Button("Stop Helix Service…", role: .destructive, action: onStop)
            }
            Text(running
                 ? "You can quit the interface. Tasks continue until you log out of macOS."
                 : "Open the main Helix window to check the connection.")
                .foregroundStyle(.secondary)
            if !running { Button("Check again") { check += 1 } }
        } else {
            Text("Checking the current session…").foregroundStyle(.secondary)
        }
    }

    private func serviceRow(_ service: Service, status: HelixServices.Registration) -> some View {
        HStack {
            Text(service.title).fontWeight(.medium)
            Spacer()
            Text(status.rawValue).foregroundStyle(.secondary)
            if status.registered {
                Button("Turn off…") { disabling = service }
                    .accessibilityLabel("Turn off \(service.title)")
            } else if status.canEnable {
                Button("Turn on") { set(service, enabled: true) }
                    .accessibilityLabel("Turn on \(service.title)")
            }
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
