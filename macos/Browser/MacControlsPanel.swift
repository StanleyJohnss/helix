import AppKit
import SwiftUI

extension HelixMacAccess {
    static var forSettings: HelixMacAccess {
        #if HELIX_UI_TESTING
        HelixMacAccess(accessibility: { false }, preflight: { false })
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
    var canRestart = true
    var restart: () -> Void = {
        NotificationCenter.default.post(name: Notification.Name("HelixRestartForScreenRecording"), object: nil)
    }
    @State private var activation = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            permission("Accessibility", status: access.accessibility ? "Allowed" : "Not allowed",
                       allowed: access.accessibility, destination: "Privacy_Accessibility")
            Text("Let Helix read controls, click, scroll and type.")
                .font(.callout).foregroundStyle(.secondary)
            Divider().padding(.vertical, 4)
            permission("Screen Recording", status: captureLabel,
                       allowed: access.capture.available, destination: "Privacy_ScreenCapture")
            Text(captureDetail)
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Divider().padding(.vertical, 4)
            if needsAccess {
                Text("If Helix is missing or already on, use + in System Settings to add this copy. An older build can have the same name.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 10) {
                    Text(verbatim: (Bundle.main.bundlePath as NSString).abbreviatingWithTildeInPath)
                        .font(.callout).lineLimit(1).truncationMode(.middle)
                        .textSelection(.enabled).help(Bundle.main.bundlePath)
                    Spacer(minLength: 0)
                    Button("Show in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
                    }
                    .accessibilityIdentifier("helix.settings.mac.reveal")
                    .accessibilityLabel("Show Helix in Finder")
                }
            }
            HStack(spacing: 10) {
                Button("Verify Access") { Task { await access.verifyScreenRecording() } }
                    .help("Check both permissions without taking a snapshot. macOS may ask for access.")
                    .accessibilityIdentifier("helix.settings.mac.verify")
                if canRestart && needsAccess {
                    Button("Restart Helix", action: restart)
                        .help("Restart if macOS hasn’t applied a new permission.")
                        .accessibilityIdentifier("helix.settings.mac.restart")
                }
            }
            .disabled(access.checking)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
            .merge(with: NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification))) { _ in
                activation = UUID()
            }
        .task(id: activation) { await access.refreshAfterActivation() }
    }

    private var needsAccess: Bool {
        !access.accessibility || !access.capture.available
    }

    private var captureDetail: String {
        if access.checking { return "Checking access with macOS…" }
        if access.capture.available { return "Helix can take snapshots of other apps’ windows." }
        if access.capture == .unverified {
            return "Verify Access checks for other apps’ windows without taking a snapshot."
        }
        return access.capture.guidance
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
                Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.helixMint).accessibilityHidden(true)
            }
            Text(status).font(.callout).foregroundStyle(.secondary)
                .accessibilityIdentifier("helix.settings.mac.status." + destination)
                .accessibilityLabel(name + " access")
                .accessibilityValue(status)
        }
        let settings = Button {
            #if !HELIX_UI_TESTING
            guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(destination)") else { return }
            if NSWorkspace.shared.open(url), destination == "Privacy_ScreenCapture" { access.openingScreenSettings() }
            #endif
        } label: {
            Text(allowed ? "Manage…" : "Open Settings…").frame(minWidth: 96)
        }
        .accessibilityLabel("Manage \(name) in System Settings")
        .accessibilityIdentifier("helix.settings.mac.open." + destination)
        .accessibilityHint("Opens this permission in macOS System Settings.")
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
