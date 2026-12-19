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
        VStack(alignment: .leading, spacing: 14) {
            if let warning { SettingsWarning(message: warning) }
            if busy { ProgressView("Updating…").controlSize(.small) }
            if let onStop {
                sessionStatus(onStop)
                Divider()
            }
            serviceRow(.agent, status: agentStatus)
            if onStop == nil {
                Text("Resume schedules when you log in to your Mac.").font(.callout).foregroundStyle(.secondary)
            }
            Divider()
            serviceRow(.wake, status: wakeStatus)
            if wakeStatus != .enabled {
                Label("Run when Mac is available", systemImage: "clock").foregroundStyle(.secondary)
            }
            if agentStatus == .approval || wakeStatus == .approval {
                Button("Open Login Items…") { HelixServices.openSettings() }
            }
            if onStop != nil {
                DisclosureGroup("About background tasks") { guidance }
            } else {
                guidance
            }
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

    private var guidance: some View {
        VStack(alignment: .leading, spacing: 8) {
            if onStop != nil {
                Text("Tasks continue after you quit the interface until you log out of macOS. Start at login resumes scheduling without opening Helix.")
            }
            if wakeStatus == .developerID {
                Text("Scheduled wake requires a notarized copy of Helix signed with Developer ID.")
            } else {
                Text("The wake helper needs administrator approval. Choose which tasks can wake your Mac in Scheduled Tasks. The screen stays locked.")
            }
            if agentStatus == .incomplete || wakeStatus == .incomplete {
                SettingsWarning(message: "A helper is missing. Reinstall the complete Helix app.")
            }
            if agentStatus != .approval && wakeStatus != .approval {
                #if !HELIX_UI_TESTING
                Button("Open Login Items…") { HelixServices.openSettings() }
                #endif
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .padding(.top, 4)
    }

    @ViewBuilder private func sessionStatus(_ stop: @escaping () -> Void) -> some View {
        if let running {
            HStack {
                Label {
                    Text(running ? "Running in this session" : "No connection")
                } icon: {
                    Image(systemName: running ? "checkmark.circle.fill" : "bolt.slash")
                        .foregroundStyle(running ? Color.green : .secondary)
                }
                Spacer()
                Button("Stop Helix Service…", role: .destructive, action: stop)
            }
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
                Button(service == .wake ? "Turn on…" : "Turn on") { set(service, enabled: true) }
                    .accessibilityLabel("Turn on \(service.title)")
                    .help(service == .wake ? "Requires administrator approval." : "Start Helix when you log in to this Mac.")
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
