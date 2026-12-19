import AppKit
import SwiftUI

extension HelixMacAccess {
    static var forSettings: HelixMacAccess {
        #if HELIX_UI_TESTING
        HelixMacAccess(accessibility: { false }, preflight: { false }, verify: { false })
        #else
        shared
        #endif
    }

    var accessSummary: String {
        if checking { return "Checking…" }
        if accessibility && capture.available { return "Allowed" }
        if accessibility { return "Control only" }
        if capture.available { return "Screen only" }
        return "Set up"
    }
}

@MainActor
struct HelixMacControlsPanel: View {
    @ObservedObject var access: HelixMacAccess
    var restart: () -> Void = {
        NotificationCenter.default.post(name: Notification.Name("HelixRestartForScreenRecording"), object: nil)
    }
    @State private var activation = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            permission("Accessibility", status: access.accessibility ? "Allowed" : "Not allowed",
                       allowed: access.accessibility, destination: "Privacy_Accessibility")
            Text("Allow clicks and typing. Enter passwords yourself.")
                .font(.callout).foregroundStyle(.secondary)
            Divider()
            permission("Screen Recording", status: captureLabel,
                       allowed: access.capture.available, destination: "Privacy_ScreenCapture")
            if !access.checking, !access.capture.available, access.capture != .unverified {
                Text(access.capture.guidance).fixedSize(horizontal: false, vertical: true)
            }
            Text("Screen access enables snapshots. Check Access only lists windows and may ask for permission.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button("Check Access") { Task { await access.checkAccess() } }
                    .help("If Screen Recording is already on, check access before restarting Helix.")
                if access.checking {
                    ProgressView().controlSize(.small)
                } else if !access.capture.available {
                    Button("Restart Helix", action: restart)
                }
            }.disabled(access.checking)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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
            if allowed {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).accessibilityHidden(true)
            }
            Text(status).font(.callout).foregroundStyle(.secondary)
        }
        let settings = Button {
            #if !HELIX_UI_TESTING
            guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(destination)") else { return }
            if destination == "Privacy_ScreenCapture" { access.openingScreenSettings() }
            NSWorkspace.shared.open(url)
            #endif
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
                HStack { state; Spacer(); settings }
            }
        }
    }
}
