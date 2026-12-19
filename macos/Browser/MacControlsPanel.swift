import AppKit
import SwiftUI

@MainActor
struct HelixMacControlsPanel: View {
    @ObservedObject var access: HelixMacAccess
    @State private var activation = UUID()

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 12) {
                permission("Accessibility", status: access.accessibility ? "Allowed" : "Not allowed",
                           allowed: access.accessibility, destination: "Privacy_Accessibility")
                Text("Helix checks the active window before acting. Enter passwords and verification codes yourself.")
                    .foregroundStyle(.secondary)
                Divider()
                permission("Screen Recording", status: captureLabel,
                           allowed: access.capture.available, destination: "Privacy_ScreenCapture")
                if !access.checking {
                    Text(access.capture.guidance)
                        .foregroundStyle(access.capture.available ? Color.secondary : Color.primary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text("macOS may ask for permission to list available windows. This check won’t take a screenshot.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 10) {
                    Button("Check Access") { Task { await access.checkAccess() } }
                        .buttonStyle(.borderedProminent)
                    if access.checking {
                        ProgressView().controlSize(.small)
                    } else if !access.capture.available {
                        Button("Restart Helix") {
                            NotificationCenter.default.post(name: Notification.Name("HelixRestartForScreenRecording"), object: nil)
                        }
                    }
                }.disabled(access.checking)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(8)
        } label: { Label("Mac controls", systemImage: "macwindow") }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            activation = UUID()
        }
        .task(id: activation) { await access.refreshAfterActivation() }
    }

    private var captureLabel: String {
        if access.checking { return "Checking…" }
        switch access.capture {
        case .unverified, .noWindow: return "Not verified"
        case .allowed: return "Allowed"
        case .verified: return "Verified"
        case .denied: return "Access denied"
        case .failed: return "Check failed"
        }
    }

    private func permission(_ name: String, status: String, allowed: Bool, destination: String) -> some View {
        let label = Text(name).fontWeight(.medium)
        let state = HStack(spacing: 5) {
            Image(systemName: allowed ? "checkmark.circle.fill" : "exclamationmark.circle")
                .foregroundStyle(allowed ? Color.green : Color.orange)
                .accessibilityHidden(true)
            Text(status).font(.callout)
        }
        let settings = Button {
            guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(destination)") else { return }
            if destination == "Privacy_ScreenCapture" { access.openingScreenSettings() }
            NSWorkspace.shared.open(url)
        } label: {
            Text(allowed ? "Manage…" : "Open Settings…").frame(minWidth: 96)
        }
        .accessibilityLabel("Manage \(name) in System Settings")
        .disabled(access.checking)
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) {
                label
                Spacer(minLength: 0)
                state
                settings
            }
            VStack(alignment: .leading, spacing: 6) {
                label
                HStack { state; Spacer(minLength: 0); settings }
            }
        }
    }
}
