import AppKit
import SwiftUI

/// Only a complete, empty first snapshot can trigger setup. A signed-out account
/// or an existing local chat still belongs to a returning user.
@MainActor
enum HelixFirstRun {
    private static var considered = false

    static func claim(snapshot: [String: Any], directory: URL) async -> Bool {
        guard snapshot["fixture"] as? Bool == false,
              let plan = snapshot["provider"] as? [String: Any],
              plan["connected"] as? Bool == false,
              plan["account"] as? String == nil,
              (plan["accounts"] as? [Any])?.isEmpty == true,
              let mail = snapshot["gmail"] as? [String: Any],
              mail["configured"] as? Bool == false,
              mail["connected"] as? Bool == false,
              ["threads", "projects", "schedules"].allSatisfy({ (snapshot[$0] as? [Any])?.isEmpty == true })
        else { return false }
        return await Task.detached(priority: .userInitiated) {
            do {
                try Data("1\n".utf8).write(to: directory.appendingPathComponent("setup-seen"), options: .withoutOverwriting)
                return true
            } catch {
                // Never replace an existing marker. Setup is always available in Settings.
                return false
            }
        }.value
    }

    static func presentIfNeeded(in main: NSWindow, transport: Transport, snapshot: [String: Any],
                                onChange: @escaping () -> Void, openSettings: @escaping (String) -> Void) {
        #if !HELIX_UI_TESTING
        guard !considered, main.isVisible, main.attachedSheet == nil, snapshot["provider"] != nil,
              let mailState = snapshot["gmail"] as? [String: Any], mailState["loading"] as? Bool != true,
              !CommandLine.arguments.contains("--reopen-mac-controls") else { return }
        considered = true
        Task { [weak main] in
            guard await claim(snapshot: snapshot, directory: Transport.root),
                  let main, main.isVisible, main.attachedSheet == nil else { return }
            present(in: main, transport: transport, snapshot: snapshot, onChange: onChange, openSettings: openSettings)
        }
        #endif
    }

    private static func present(in main: NSWindow, transport: Transport, snapshot: [String: Any],
                                onChange: @escaping () -> Void, openSettings: @escaping (String) -> Void) {
        let plan = SettingsSession<PlanStatus>("provider", transport, onChange, initial: snapshot["provider"])
        let mail = SettingsSession<MailStatus>("gmail", transport, onChange, initial: snapshot["gmail"])
        let sheet = NSWindow(contentRect: NSRect(origin: .zero, size: HelixSetupView.size),
                             styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
        sheet.title = "Set up Helix"
        sheet.titleVisibility = .hidden
        sheet.titlebarAppearsTransparent = true
        sheet.isReleasedWhenClosed = false
        var action = SetupDestination.close
        let view = HelixSetupView(transport: transport, plan: plan, mail: mail) { [weak main, weak sheet] next in
            guard let sheet else { return }
            plan.cancelLogin()
            mail.cancelLogin()
            action = next
            main?.endSheet(sheet)
        }
        let host = NSHostingView(rootView: view)
        host.safeAreaRegions = []
        sheet.contentView = host
        main.beginSheet(sheet) { _ in
            sheet.contentView = nil
            switch action {
            case .settings(let pane): openSettings(pane)
            case .restart: SetupDestination.requestRestart()
            case .close: break
            }
            onChange()
        }
    }
}

enum SetupDestination {
    case close, settings(String), restart

    static func requestRestart() {
        NotificationCenter.default.post(name: Notification.Name("HelixRestartForScreenRecording"), object: nil)
    }
}

@MainActor
struct HelixSetupView: View {
    static let size = NSSize(width: 510, height: 480)
    static let commandNotice = "Commands run as you, with access to your files and network."
    let transport: Transport
    @ObservedObject var plan: SettingsSession<PlanStatus>
    let mail: SettingsSession<MailStatus>
    @StateObject private var service = SettingsService()
    let finish: (SetupDestination) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                HelixMark(size: 42)
                VStack(alignment: .leading, spacing: 3) {
                    Text("Set up Helix")
                        .font(.system(size: 19, weight: .semibold)).accessibilityAddTraits(.isHeader)
                    Text("Helix uses your ChatGPT plan or credits.").foregroundStyle(.secondary)
                }
            }
            ScrollViewReader { reader in
                ScrollView {
                    HelixSetupForm(transport: transport, plan: plan, mail: mail, service: service, reader: reader,
                                   manage: { finish(.settings("chatgpt")) }, restart: { finish(.restart) })
                }
                .scrollBounceBehavior(.basedOnSize)
            }
            HStack(spacing: 16) {
                Text(Self.commandNotice)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(plan.status?.connected == true ? "Done" : "Skip for now") { finish(.close) }
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("helix.setup.done")
                    .accessibilityHint("Closes setup. You can return to these options in Settings.")
            }
        }
        .padding(20)
        .frame(width: Self.size.width, height: Self.size.height)
        .background(Color.helixSidebar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Set up Helix")
        .accessibilityIdentifier("helix.setup")
    }
}

@MainActor
struct HelixSetupForm: View {
    let transport: Transport
    @ObservedObject var plan: SettingsSession<PlanStatus>
    @ObservedObject var mail: SettingsSession<MailStatus>
    @ObservedObject var service: SettingsService
    let reader: ScrollViewProxy
    let manage: () -> Void
    let restart: () -> Void
    @State private var expanded: Option?
    @State private var login = HelixServices.Registration.checking
    @State private var wake = HelixServices.Registration.checking
    @State private var check = 0
    @StateObject private var access = HelixMacAccess.forSettings
    @ObservedObject private var personal = HelixBrowserBroker.shared.personal

    private enum Option: String { case mac, chrome, background, gmail }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Account").font(.headline).accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 8) {
                    if service.stopped {
                        service.startRow("Start it to manage accounts and schedules.")
                    } else {
                        account
                        if let error = plan.error { SettingsWarning(message: error) }
                        if let status = plan.status, status.canShowUsage, let id = status.account {
                            HelixUsageConnection(account: id, name: status.accountName ?? "ChatGPT")
                                .id(id)
                                .disabled(plan.pending != nil)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(Color.helixTint, in: HelixShape(12))
            }
            VStack(alignment: .leading, spacing: 0) {
                Text("Optional features").font(.headline).accessibilityAddTraits(.isHeader).padding(.bottom, 8)
                VStack(spacing: 0) {
                    row(.mac, "Mac control", "cursorarrow", access.accessSummary) {
                        HelixMacControlsPanel(access: access, canRestart: !service.stopped, restart: restart)
                    }
                    Divider()
                    row(.chrome, "Chrome tabs", "rectangle.on.rectangle", personal.shareSummary) {
                        HelixChromePanel(personal: personal)
                    }
                    Divider()
                    row(.background, "Startup and wake", "clock.arrow.circlepath", backgroundSummary) {
                        BackgroundPanel(transport: transport, service: service, onChange: refreshPermissions, onStop: nil)
                    }
                    Divider()
                    row(.gmail, "Gmail", "envelope", mailSummary) {
                        if service.stopped {
                            service.startRow("Start it to manage Gmail.")
                        } else {
                            ConnectorPane(session: mail) { GmailPanel(session: mail, status: $0, embedded: true) }
                        }
                    }
                }
                .padding(.horizontal, 14)
                .background(Color.helixTint, in: HelixShape(12))
            }
        }
        .onChange(of: expanded) {
            guard let expanded else { return }
            if expanded == .gmail, !service.stopped, mail.status == nil { mail.perform("status") }
            reader.scrollTo(expanded, anchor: .top)
        }
        .task(id: check) {
            let status = await HelixServices.registrations()
            guard !Task.isCancelled else { return }
            login = status.login
            wake = status.wake
        }
        .onAppear { access.refresh() }
        .onChange(of: plan.status?.connected) { previous, connected in
            if previous == false && connected == true { AccessibilityNotification.Announcement("Signed in to ChatGPT.").post() }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            refreshPermissions()
        }
    }

    @ViewBuilder private var account: some View {
        if plan.pending == "login" {
            HStack {
                let status = plan.cancelling ? "Cancelling sign-in…" : "Continue in your browser."
                ProgressView().controlSize(.small).helixStatus("setup.signInStatus", status)
                Text(status).accessibilityHidden(true)
                Spacer()
                Button("Cancel") { plan.cancelLogin() }.disabled(plan.cancelling)
                    .accessibilityIdentifier("helix.setup.cancel")
                    .accessibilityLabel("Cancel ChatGPT sign-in")
            }.frame(height: 32)
        } else if let status = plan.status, !status.connected, status.accounts.isEmpty {
            Button {
                plan.perform("login")
            } label: {
                Text("Continue with ChatGPT").frame(maxWidth: .infinity)
            }
            .buttonStyle(.helixPrimary).controlSize(.large)
            .disabled(plan.pending != nil)
            .accessibilityIdentifier("helix.setup.signIn")
            .accessibilityHint("Opens the ChatGPT sign-in page in your browser.")
        } else {
            HStack {
                Label(plan.status?.accountName ?? "ChatGPT", systemImage: "person.crop.circle")
                    .lineLimit(1).truncationMode(.middle)
                Spacer()
                if let status = plan.status {
                    if !status.connected { Text("Signed out").foregroundStyle(.secondary) }
                    else if status.usage_limited { Text("Paused").foregroundStyle(.secondary) }
                    else if !status.plan_enabled { Text("Plan off").foregroundStyle(.secondary) }
                }
                Button("Manage account", action: manage)
                    .accessibilityIdentifier("helix.setup.account")
                    .accessibilityHint("Opens ChatGPT settings.")
            }.frame(height: 32)
        }
    }

    private var mailSummary: String {
        if service.stopped { return "Service stopped" }
        if mail.pending == "login" { return "Signing in…" }
        guard let status = mail.status else { return "Check" }
        return status.connected ? "Connected" : "Not connected"
    }

    private var backgroundSummary: String {
        if login == .approval || wake == .approval { return "Needs approval" }
        if login == .enabled && wake == .enabled { return "Both on" }
        if login == .enabled { return "Starts at login" }
        if wake == .enabled { return "Wake enabled" }
        if login != .off { return login.rawValue }
        return wake.rawValue
    }

    private func refreshPermissions() {
        access.refresh()
        check += 1
    }

    private func row<Content: View>(_ option: Option, _ title: String, _ symbol: String, _ status: String,
                                    @ViewBuilder detail: () -> Content) -> some View {
        let open = expanded == option
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                expanded = open ? nil : option
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: symbol).frame(width: 18).accessibilityHidden(true)
                    Text(title)
                    Spacer()
                    Text(status).font(.callout).foregroundStyle(.secondary)
                    Image(systemName: open ? "chevron.down" : "chevron.right").accessibilityHidden(true)
                        .font(.system(size: 10, weight: .semibold)).frame(width: 10).foregroundStyle(.secondary)
                }
                .frame(minHeight: 40).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityIdentifier("helix.setup." + option.rawValue)
            .accessibilityHint(open ? "Hides these settings." : "Shows these settings.")
            .accessibilityValue(status + (open ? ", expanded" : ", collapsed"))
            if open {
                VStack(alignment: .leading, spacing: 10, content: detail).padding(.bottom, 14)
            }
        }
        .id(option)
    }
}
