import AppKit
import SwiftUI

@MainActor
final class BackgroundControls: ObservableObject {
    typealias Registration = HelixServices.Registration

    enum Feature: String, Identifiable {
        case login, wake
        var id: String { rawValue }
        var title: String { self == .login ? "Start at macOS login" : "Wake this Mac" }
        func consequence(local: Bool) -> String {
            switch self {
            case .login: "Running tasks may stop. After you log in to your Mac, open Helix to resume scheduled tasks."
            case .wake: local
                ? "Helix will cancel your next wake and remove the local helper. macOS will ask for administrator approval."
                : "Helix will cancel your scheduled wakes. Tasks can still run while the Mac is awake."
            }
        }
    }

    @Published private(set) var login: Registration = .checking
    @Published private(set) var wake: Registration = .checking
    @Published private(set) var pending: Feature?
    @Published private(set) var warning: String?
    private var requested = false
    @Published private(set) var local = false
    private var generation = 0
    private let read: @MainActor () async -> HelixServices.Status
    private let apply: @MainActor (Feature, Bool) async throws -> Void

    init(read: @escaping @MainActor () async -> HelixServices.Status = {
        await HelixServices.registrations()
    }, apply: @escaping @MainActor (Feature, Bool) async throws -> Void = { feature, enabled in
        switch feature {
        case .login: try await HelixServices.setAgent(enabled)
        case .wake: try await HelixServices.setWake(enabled)
        }
    }) {
        self.read = read
        self.apply = apply
    }

    @discardableResult
    private func refresh() async -> Bool {
        generation += 1
        let request = generation
        let (startup, waking, personal) = await read()
        guard request == generation else { return false }
        if pending == nil && (startup != login || waking != wake) { warning = nil }
        if startup != login { login = startup }
        if waking != wake { wake = waking }
        if personal != local { local = personal }
        return true
    }

    func activated(service: SettingsService, transport: Transport, ready: @escaping () -> Void = {}) {
        guard pending == nil else { return }
        // Window and app activation can arrive together. Only the newest
        // read can consume a transition or open a permission prompt.
        Task {
            let waiting = wake == .approval
            guard pending == nil, await refresh(), pending == nil else { return }
            ready()
            if waiting, wake == .enabled, !service.stopped {
                await syncWake(service: service, transport: transport)
            }
        }
    }

    func isOn(_ feature: Feature) -> Bool {
        if pending == feature { return requested }
        // A registered service awaiting approval is still off.
        return (feature == .login ? login : wake) == .enabled
    }

    /// A user-initiated start may still be opening its socket. These reads
    /// never launch the service, and a later stop supersedes this check.
    func connected(to transport: Transport, service: SettingsService, retry: [Duration]) async -> Bool {
        if await transport.serviceRunning() { return !service.stopped }
        for delay in retry {
            guard !service.stopped else { return false }
            do { try await Task.sleep(for: delay) } catch { return false }
            guard !service.stopped else { return false }
            if await transport.serviceRunning() { return !service.stopped }
        }
        return false
    }

    func set(_ feature: Feature, enabled: Bool, service: SettingsService,
             transport: Transport, onChange: @escaping () -> Void) {
        guard pending == nil, !service.stopped else { return }
        warning = nil
        requested = enabled
        pending = feature
        Task {
            defer {
                pending = nil
                if !service.stopped { onChange() }
            }
            guard await refresh(), !service.stopped else { return }
            let before = feature == .login ? login : wake
            guard enabled ? before.canEnable : before.registered else { return }
            do {
                try await apply(feature, enabled)
            } catch {
                await refresh()
                warning = (error as? LocalizedError)?.errorDescription ??
                    "macOS couldn’t change “\(feature.title)”. Check Login Items in System Settings."
                return
            }
            await refresh()
            let result = feature == .login ? login : wake
            guard result.registered == enabled else {
                warning = "macOS hasn’t applied the change to “\(feature.title)”. Check Login Items in System Settings."
                return
            }
            if feature == .wake, result != .approval {
                await syncWake(service: service, transport: transport)
            }
        }
    }

    private func syncWake(service: SettingsService, transport: Transport) async {
        guard !service.stopped, await transport.serviceRunning(), !service.stopped else { return }
        do {
            let reply = try await transport.send("wake.refresh") as? [String: Any]
            if wake == .enabled { warning = reply?["error"] as? String }
        } catch {
            if !service.stopped { warning = "Helix couldn’t update the next scheduled wake. Check Scheduled Tasks." }
        }
    }
}

/// Installing the link needs an administrator, so the owner runs the command.
private struct CommandLineRow: View {
    @State private var copied = false

    var body: some View {
        SettingsRow("The helix command",
                    detail: "Start tasks and read answers in Terminal. Paste the copied command there once to install it. It asks for your Mac password.") {
            Button(copied ? "Copied" : "Copy Install Command") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(Self.command(for: Bundle.main.bundlePath), forType: .string)
                copied = true
            }
            .accessibilityIdentifier("helix.settings.copyInstallCommand")
            .accessibilityHint("Copies a command to run in Terminal.")
        }
    }

    static func command(for bundle: String) -> String {
        let program = (bundle + "/Contents/MacOS/helix-cli").replacingOccurrences(of: "'", with: "'\\''")
        return "sudo mkdir -p /usr/local/bin && sudo ln -sfn '\(program)' /usr/local/bin/helix"
    }
}

@MainActor
struct BackgroundPanel: View {
    private typealias Feature = BackgroundControls.Feature
    let transport: Transport
    @ObservedObject var service: SettingsService
    let onChange: () -> Void
    let onStop: (() -> Void)?
    @ObservedObject private var controls: BackgroundControls
    @State private var running: Bool?
    @State private var check = 0
    @State private var disabling: Feature?

    init(transport: Transport, service: SettingsService, onChange: @escaping () -> Void, onStop: (() -> Void)?) {
        self.transport = transport
        self.service = service
        self.onChange = onChange
        self.onStop = onStop
        self.controls = service.background
    }

    var body: some View {
        VStack(alignment: .leading, spacing: onStop == nil ? 14 : 24) {
            if let onStop {
                SettingsGroup("Helix service") { sessionStatus(onStop) }
                if running == true && !service.stopped { RemotePanel(transport: transport, check: check) }
                SettingsGroup("Scheduled tasks") { services }
                #if !HELIX_UI_TESTING
                SettingsGroup("Terminal") { CommandLineRow() }
                #endif
            } else {
                services
            }
            if let warning = controls.warning { SettingsWarning(message: warning) }
            #if !HELIX_UI_TESTING
            Button("Open Login Items…") { HelixServices.openSettings() }
            #endif
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .disabled(controls.pending != nil)
        .task(id: check) {
            controls.activated(service: service, transport: transport)
            if onStop != nil {
                let retry: [Duration] = running == nil ? [.milliseconds(250), .milliseconds(750), .seconds(1),
                                                          .seconds(2), .seconds(2)] : []
                let connected = await controls.connected(to: transport, service: service, retry: retry)
                if !Task.isCancelled { running = connected }
            }
        }
        .onChange(of: service.stopped) {
            running = nil
            check += 1
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
            .merge(with: NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification))) { _ in
                check += 1
            }
        .alert(item: $disabling) { feature in
            let pendingApproval = (feature == .login ? controls.login : controls.wake) == .approval
            return Alert(
                title: Text(pendingApproval ? "Cancel the request for “\(feature.title)”?" : "Turn off “\(feature.title)”?"),
                message: Text(feature.consequence(local: controls.local)),
                primaryButton: .destructive(Text(pendingApproval ? "Cancel Request" : "Turn off")) { set(feature, enabled: false) },
                secondaryButton: .cancel(Text(pendingApproval ? "Keep Request" : "Cancel"))
            )
        }
    }

    @ViewBuilder private var services: some View {
        serviceRow(.login, status: controls.login)
        Divider()
        serviceRow(.wake, status: controls.wake)
    }

    @ViewBuilder private func sessionStatus(_ stop: @escaping () -> Void) -> some View {
        if service.stopped {
            service.startRow("Start the service to run tasks and change startup settings.", title: "Stopped")
        } else if let running {
            if running {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.helixMint).accessibilityHidden(true)
                    SettingsRow("Running in this session",
                                detail: "You can quit the interface. Tasks keep running until you log out of macOS.") {
                        Button("Stop Service…", role: .destructive, action: stop)
                            .accessibilityIdentifier("helix.settings.background.stop")
                            .accessibilityHint("Asks before stopping the per-user Helix service.")
                    }
                }
            } else {
                SettingsRow("Can’t reach the service") {
                    Button("Try again") { check += 1 }
                }
            }
        } else {
            ProgressView("Checking the current session…").controlSize(.small)
                .accessibilityIdentifier("helix.settings.background.check")
        }
    }

    private func serviceRow(_ feature: Feature, status: HelixServices.Registration) -> some View {
        SettingsRow(feature.title, detail: detail(for: feature, status: status)) {
            HStack(spacing: 10) {
                if controls.pending == feature {
                    ProgressView().controlSize(.small)
                        .helixStatus("settings.background.progress." + feature.id, "Updating " + feature.title)
                }
                if status == .repair {
                    Button("Remove Helper…") { disabling = feature }
                        .accessibilityIdentifier("helix.settings.background.remove.\(feature.id)")
                        .accessibilityLabel("Remove helper for \(feature.title)")
                } else if status == .approval {
                    Button("Cancel Request…") { disabling = feature }
                        .accessibilityIdentifier("helix.settings.background.cancel.\(feature.id)")
                        .accessibilityLabel("Cancel request for \(feature.title)")
                }
                Toggle(feature.title, isOn: Binding(
                    get: { controls.isOn(feature) },
                    set: { enabled in
                        if enabled { set(feature, enabled: true) }
                        else { disabling = feature }
                    }
                ))
                .toggleStyle(.switch)
                .labelsHidden()
                .accessibilityIdentifier("helix.settings.background." + feature.id)
                .accessibilityLabel(feature.title)
                .accessibilityHint(detail(for: feature, status: status))
                .disabled(!status.canEnable && status != .enabled)
            }
            .disabled(service.stopped)
        }
    }

    private func detail(for feature: Feature, status: HelixServices.Registration) -> String {
        switch (feature, status) {
        case (_, .approval): "Allow Helix in Login Items to finish setup."
        case (_, .incomplete): "Reinstall Helix to restore this setting."
        case (_, .unavailable): "macOS can’t change this setting right now."
        case (_, .fixture): "Unavailable in this test session."
        case (.login, _): "Resume scheduled tasks when you log in, without opening Helix."
        case (.wake, .repair): "Remove the incomplete helper, then turn on Mac wake again."
        case (.wake, .enabled): "Choose which tasks can wake your Mac in Scheduled Tasks. The screen stays locked."
        case (.wake, _) where controls.local: "Install a local helper so scheduled tasks can wake this Mac. Requires administrator approval."
        case (.wake, _): "Let scheduled tasks wake your Mac. An administrator must approve this change."
        }
    }

    private func set(_ feature: Feature, enabled: Bool) {
        controls.set(feature, enabled: enabled, service: service, transport: transport, onChange: onChange)
    }
}
