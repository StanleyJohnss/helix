import AppKit
import SwiftUI

@MainActor
struct BackgroundPanel: View {
    let transport: Transport
    let onChange: () -> Void
    let onStop: () -> Void
    @State private var agentStatus = HelixServices.agentStatus
    @State private var wakeStatus = HelixServices.wakeStatus
    @State private var busy = false
    @State private var warning: String?
    @State private var disabling: Service?

    private enum Service: String, Identifiable {
        case agent, wake
        var id: String { rawValue }
        var title: String { self == .agent ? "Start at login" : "Wake this Mac" }
        var consequence: String {
            switch self {
            case .agent: "Turning off automatic startup may interrupt running tasks. After you log in, open Helix to resume scheduling. The wake helper has a separate setting."
            case .wake: "Helix will cancel its wake requests and remove the helper for all users on this Mac. Tasks can still run when the Mac is available."
            }
        }
    }

    var body: some View {
        if let warning { SettingsWarning(message: warning) }
        if busy { ProgressView("Updating background services…").controlSize(.small) }
        SettingsGroup("Helix service") {
            serviceRow(.agent, status: agentStatus)
            Text("The service runs tasks and schedules after you quit the interface. Start it at login to resume work without opening Helix.")
                .foregroundStyle(.secondary)
            if agentStatus == "Needs approval" {
                SettingsWarning(message: "Allow Helix to run in the background in Login Items.")
            }
            Divider()
            Button("Stop Helix Service…", role: .destructive, action: onStop)
        }
        .disabled(busy)
        SettingsGroup("Scheduled wake") {
            serviceRow(.wake, status: wakeStatus)
            if wakeStatus == "Requires signing" {
                Text("Waking this Mac requires a notarized copy of Helix signed with Developer ID.")
            } else {
                Text("The wake helper needs administrator approval. Choose which tasks can wake your Mac in Scheduled Tasks. Waking doesn’t unlock the screen.")
            }
            if wakeStatus == "Needs approval" {
                SettingsWarning(message: "Approve the wake helper in Login Items.")
            }
            if wakeStatus != "On" {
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
            let awaitingApproval = wakeStatus == "Needs approval"
            refresh()
            if awaitingApproval && wakeStatus == "On" {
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

    private func serviceRow(_ service: Service, status: String) -> some View {
        HStack {
            Text(service.title).fontWeight(.medium)
            Spacer()
            Text(status).foregroundStyle(.secondary)
            if status == "On" || status == "Needs approval" {
                Button("Turn off…") { disabling = service }
                    .accessibilityLabel("Turn off \(service.title)")
            } else if status == "Off" {
                Button("Turn on") { set(service, enabled: true) }
                    .accessibilityLabel("Turn on \(service.title)")
            }
        }
    }

    private func refresh() {
        agentStatus = HelixServices.agentStatus
        wakeStatus = HelixServices.wakeStatus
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
                refresh()
                onChange()
            }
            do { try await change() }
            catch { warning = error.localizedDescription }
        }
    }
}
