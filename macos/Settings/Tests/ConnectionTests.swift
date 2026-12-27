import AppKit
import SwiftUI

@MainActor
final class Transport {
    @Published var stopped = false
    var sent: [String] = []
    var serviceChecks = 0
    var starting = false
    var login: CheckedContinuation<Void, Error>?
    var instructions = "Original instructions"
    var instructionsFile = "~/.helix/agents.md"
    var claude = true
    var server = "required"

    var remote: [String: Any] = ["enabled": false, "bind_mode": "tailscale", "port": 7742,
                                 "address": "", "addresses": [], "devices": []]

    var invitationWait: CheckedContinuation<Void, Never>?

    func remoteStatus(waitingFor pairID: String? = nil) async throws -> Any {
        guard !stopped else { throw CocoaError(.fileReadUnknown) }
        if let pairID {
            precondition(pairID == remote["pair_id"] as? String && invitationWait == nil)
            await withCheckedContinuation { invitationWait = $0 }
        }
        return remote
    }

    func serviceRunning() async -> Bool {
        serviceChecks += 1
        if starting { starting = false; return false }
        return !stopped
    }

    func send(_ cmd: String, _ args: [String: Any] = [:]) async throws -> Any {
        sent.append(cmd)
        switch cmd {
        case "provider.status":
            return ["connected": false, "plan_enabled": false, "usage_limited": false,
                    "accounts": [], "models": [], "capabilities": [:]] as [String: Any]
        case "gmail.status":
            return ["configured": true, "connected": false]
        case "instructions.get":
            return ["text": instructions, "file": instructionsFile]
        case "instructions.set":
            guard !stopped else { throw CocoaError(.fileWriteUnknown) }
            guard args["file"] as? String == instructionsFile, args["previous"] as? String == instructions else {
                throw CocoaError(.fileWriteFileExists)
            }
            instructions = args["text"] as! String
            return ["text": instructions, "file": instructionsFile]
        case "claude.get":
            return ["enabled": claude]
        case "claude.set":
            claude = args["enabled"] as! Bool
            return ["enabled": claude]
        case "tip.get":
            return ["enabled": false]
        case "workflow.get":
            return ["enabled": true]
        case "remote.set":
            if args["enabled"] as? Bool == true {
                precondition(args["bind_mode"] as? String == "loopback" && args["port"] as? Int == 8899)
                remote.merge(args) { _, value in value }
                remote["url"] = "http://127.0.0.1:8899"
            } else {
                precondition(args.count == 1 && args["enabled"] as? Bool == false)
                remote["enabled"] = false
                remote["url"] = nil
            }
            return remote
        case "remote.pair":
            remote["pair_id"] = "invitation"
            remote["pair_expires"] = Date().timeIntervalSince1970 + 300
            return remote.merging(["pair_url": "http://127.0.0.1:8899/#pair=sample"]) { _, value in value }
        case "remote.revoke":
            remote["devices"] = []
            remote["pair_id"] = nil
            remote["pair_expires"] = nil
            return remote
        case "wake.refresh":
            return [:]
        case "mcp.status", "mcp.login", "mcp.logout":
            if cmd == "mcp.login" { server = "signed_in" }
            if cmd == "mcp.logout" { server = "signed_out" }
            guard cmd == "mcp.status" || args["server"] as? String == "files" else { fatalError("Wrong server") }
            return ["servers": [["name": "files", "host": "files.example", "state": server, "saved": server == "signed_in"],
                                ["name": "own", "host": NSNull(), "state": "header", "saved": false]]]
        case "gmail.login":
            try await withCheckedThrowingContinuation { login = $0 }
            fatalError("The cancelled login must never finish")
        case "gmail.cancel_login":
            login?.resume(throwing: CancellationError())
            login = nil
            return [:]
        default:
            fatalError("Unexpected command \(cmd)")
        }
    }
}

@main @MainActor
struct ConnectionTests {
    static func main() throws {
        _ = NSApplication.shared.setActivationPolicy(.prohibited)
        // Run this first. Opening a browser elsewhere masks the cold-start crash.
        var found: Bool?
        Task { found = await LegacyUsageStore.contains(UUID()) }
        until { found != nil }
        precondition(found == false)
        try firstRun()
        setupFitsAfterSignIn()
        try accountNames()
        localNames()
        accountSwitchTargets()
        switchAccountPanes()
        leavingSettings()
        stoppedSettings()
        instructionsDraft()
        backgroundRegistration()
        remoteAccess()
        usageReset()
        cancelSignIn()
        serverSignIn()
    }

    /// Prefer the ChatGPT profile name, even if an older registration label
    /// contains an email. Two matching names must still identify distinct users.
    static func accountNames() throws {
        func status(_ names: [String?]) throws -> PlanStatus {
            let accounts: [[String: Any]] = names.enumerated().map { index, name in
                let id = "0000000\(index)"
                return ["id": id, "label": "user\(index)@example.com · \(id)",
                        "display_name": name as Any, "connected": true]
            }
            var plan = accounts[0]
            plan["account"] = plan["id"]
            plan["accounts"] = accounts
            plan["plan_enabled"] = true
            plan["usage_limited"] = false
            return try JSONDecoder().decode(PlanStatus.self, from: JSONSerialization.data(withJSONObject: plan))
        }
        let named = try status(["Ada", "Lou"])
        let duplicate = try status(["Ada", "ada"])
        let unnamed = try status([nil])
        precondition(named.accountName == "Ada")
        precondition(duplicate.accountName == "Ada · 00000000")
        precondition(unnamed.accountName == "ChatGPT")
    }

    static func accountSwitchTargets() {
        let names = HelixAccountNames.shared
        var accounts: [HelixObject] = [
            ["id": "current", "connected": true, "display_name": "Ada"],
            ["id": "offline", "connected": false],
            ["id": "leaving", "connected": true, "pending_removal": true]
        ]
        func targets() -> [(id: String, name: String)] {
            names.switchTargets(for: ["account": "current", "accounts": accounts])
        }
        precondition(targets().isEmpty)
        accounts.append(["id": "other", "connected": true, "display_name": "Ada"])
        let choices = targets()
        precondition(choices.count == 1 && choices[0].id == "other" && choices[0].name == "Ada · other")
    }

    static func localNames() {
        let names = HelixAccountNames.shared
        let id = UUID().uuidString
        names.save("  Ada\nLovelace  ", for: id)
        precondition(names.name(for: ["account": id]) == "Ada Lovelace")
        precondition(names.name(for: ["account": UUID().uuidString]) == "ChatGPT")
        precondition(names.name(for: ["account": id, "display_name": "Grace"]) == "Grace")
        names.save("", for: id)
        precondition(names.name(for: ["account": id]) == "ChatGPT")
    }

    /// Opening setup must leave accounts and background services unchanged.
    static func firstRun() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let provider = ["connected": false, "plan_enabled": false, "usage_limited": false,
                        "accounts": []] as [String: Any]
        let gmail = ["connected": false, "configured": false]
        let fresh: [String: Any] = ["provider": provider, "gmail": gmail, "fixture": false,
                                    "threads": [], "projects": [], "schedules": []]
        var existing = fresh
        existing["provider"] = ["connected": false, "accounts": [["id": "previous"]]] as [String: Any]
        func claim(_ snapshot: [String: Any]) -> Bool {
            var result: Bool?
            Task { result = await HelixFirstRun.claim(snapshot: snapshot, directory: root) }
            until { result != nil }
            return result == true
        }
        precondition(!claim(existing))
        precondition(claim(fresh))
        precondition(!claim(fresh))

        let transport = Transport()
        let plan = SettingsSession<PlanStatus>("provider", transport, {}, initial: provider)
        let mail = SettingsSession<MailStatus>("gmail", transport, {}, initial: gmail)
        let setup = HelixSetupView(transport: transport, plan: plan, mail: mail, finish: { _ in })
        let host = NSHostingView(rootView: setup)
        host.frame.size = HelixSetupView.size
        host.layoutSubtreeIfNeeded()
        precondition(transport.sent.isEmpty && transport.serviceChecks == 0)
        precondition(plan.status?.connected == false && mail.status?.configured == false)
    }

    /// Adding Usage after sign-in must not push Gmail below the fold.
    static func setupFitsAfterSignIn() {
        let transport = Transport()
        let provider: HelixObject = ["connected": true, "plan_enabled": true, "usage_limited": false,
                                     "account": "sample", "display_name": "Ada", "accounts": []]
        let plan = SettingsSession<PlanStatus>("provider", transport, {}, initial: provider)
        let mail = SettingsSession<MailStatus>("gmail", transport, {})
        precondition(plan.status?.canShowUsage == true)
        let setup = HelixSetupView(transport: transport, plan: plan, mail: mail) { _ in }
        let host = NSHostingView(rootView: setup)
        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: HelixSetupView.size),
                            styleMask: .borderless, backing: .buffered, defer: false)
        panel.contentView = host
        host.layoutSubtreeIfNeeded()
        func scrollView(in view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView { return scroll }
            return view.subviews.compactMap { scrollView(in: $0) }.first
        }
        guard let scroll = scrollView(in: host), let document = scroll.documentView else {
            preconditionFailure("Missing setup scroll view")
        }
        precondition(document.bounds.height <= scroll.contentSize.height + 1, "Setup clips the last option")
    }

    private static func window(_ model: HelixSettingsModel) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 485),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: HelixSettings(model: model))
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        return window
    }

    /// Opening Settings on another account must load it, and opening them
    /// without a name returns to the last pane.
    static func switchAccountPanes() {
        let transport = Transport()
        let model = HelixSettingsModel(transport: transport, onChange: {}, onStop: {})
        model.open("chatgpt")
        let window = window(model)
        until { model.plan.status != nil }
        precondition(transport.sent == ["provider.status"], "ChatGPT still loads the empty chat preferences")
        model.open("cards")
        precondition(model.pane == .appearance && model.showCards)
        until { model.tip.enabled == false && model.workflow.enabled == true }
        model.open("gmail")
        precondition(!model.showCards)
        until { transport.sent.contains("gmail.status") }
        // Opening Background can only inspect the connection. The normal send
        // path could start a stopped service or interact with an account.
        model.open("background")
        until { transport.serviceChecks > 0 }
        model.open("")
        precondition(model.pane == .background)
        precondition(transport.sent == ["provider.status", "tip.get", "workflow.get", "gmail.status"])
        window.close()
    }

    /// Leaving Settings removes the views. The sign-in in progress and the
    /// unsaved instructions must be there on return.
    static func leavingSettings() {
        let transport = Transport()
        let model = HelixSettingsModel(transport: transport, onChange: {}, onStop: {})
        model.open("instructions")
        let first = window(model)
        until { model.instructions.saved != nil && !model.instructions.pending && !model.claude.pending }
        precondition(model.claude.enabled == true)
        model.instructions.draft = "Unsaved"
        model.claude.set(false)
        until { !model.claude.pending }
        precondition(!transport.claude && transport.instructions == "Original instructions")
        model.open("gmail")
        until { model.mail.pending == nil && model.mail.status != nil }
        model.mail.perform("login")
        until { transport.login != nil }
        first.contentView = nil
        first.close()
        model.open("instructions")
        let second = window(model)
        until { !model.instructions.pending && !model.claude.pending }
        precondition(model.claude.enabled == false)
        precondition(model.instructions.draft == "Unsaved" && model.mail.pending == "login")
        model.mail.cancelLogin()
        until { model.mail.pending == nil }
        second.close()
    }

    /// Merely opening Settings or returning from System Settings must not
    /// restart a deliberately stopped service. The next start updates the open pane.
    static func stoppedSettings() {
        let transport = Transport()
        transport.stopped = true
        let model = HelixSettingsModel(transport: transport, serviceStopped: transport.$stopped,
                                       onStart: { transport.stopped = false }, onChange: {}, onStop: {})
        model.open("chatgpt")
        let window = window(model)
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        model.open("background")
        until { transport.serviceChecks > 0 }
        model.open("appearance")
        window.contentView?.layoutSubtreeIfNeeded()
        model.open("instructions")
        window.contentView?.layoutSubtreeIfNeeded()
        precondition(transport.sent.isEmpty && transport.stopped)
        model.open("gmail")
        window.contentView?.layoutSubtreeIfNeeded()
        transport.stopped = false
        until { transport.sent.contains("gmail.status") }
        precondition(transport.sent == ["gmail.status"])
        window.close()
    }

    static func instructionsDraft() {
        let transport = Transport()
        let session = InstructionsSession(transport)
        session.load()
        until { !session.pending }
        precondition(session.draft == transport.instructions)
        let text = "Keep line breaks.\n\n  Ask before deleting.\n"
        session.draft = text
        transport.stopped = true
        session.save()
        until { !session.pending }
        precondition(session.error != nil && session.changed && session.draft == text)
        transport.stopped = false
        session.load()
        session.save()
        session.draft += "One more rule."
        until { !session.pending }
        precondition(transport.instructions == text && session.saved == text)
        precondition(session.changed && session.draft == text + "One more rule.")

        // An override may have appeared outside Helix while the draft was open.
        transport.instructionsFile = "~/.helix/AGENTS.override.md"
        session.save()
        until { !session.pending }
        precondition(session.error != nil && session.draft == text + "One more rule.")
        transport.instructions = "External edit"
        session.reload()
        until { !session.pending }
        precondition(session.draft == "External edit" && session.file == transport.instructionsFile)
        precondition(!session.changed && session.error == nil)
    }

    /// Reflect the state macOS accepted, even after a registration request
    /// succeeded but still needs approval or removal failed.
    static func backgroundRegistration() {
        let transport = Transport()
        let service = SettingsService(transport.$stopped)
        var login = HelixServices.Registration.unconfirmed
        var wake = HelixServices.Registration.off
        var changes = 0
        let controls = BackgroundControls(read: { (login, wake, false) }, apply: { feature, enabled in
            changes += 1
            switch feature {
            case .login:
                guard enabled else { throw CocoaError(.userCancelled) }
                login = .approval
            case .wake:
                wake = enabled ? .enabled : .off
            }
        })
        func set(_ feature: BackgroundControls.Feature, _ enabled: Bool) {
            controls.set(feature, enabled: enabled, service: service, transport: transport, onChange: {})
            until { controls.pending == nil }
        }
        set(.login, true)
        precondition(controls.login == .approval && !controls.isOn(.login))
        login = .enabled
        set(.login, false)
        precondition(controls.isOn(.login) && controls.warning != nil)
        transport.stopped = true
        set(.wake, true)
        precondition(changes == 2 && transport.sent.isEmpty)
        transport.stopped = false
        set(.wake, true)
        precondition(controls.isOn(.wake) && controls.warning == nil && transport.sent == ["wake.refresh"])
        transport.starting = true
        var connected: Bool?
        Task { connected = await controls.connected(to: transport, service: service, retry: [.zero]) }
        until { connected != nil }
        precondition(connected == true && transport.sent == ["wake.refresh"])
    }

    /// An open account pane may re-read the local status when a limit expires.
    /// It must not contact the provider or resume a paused account itself.
    static func usageReset() {
        let transport = Transport()
        let paused: [String: Any] = [
            "account": "A", "accounts": [], "model": "astra",
            "connected": true, "plan_enabled": true, "usage_limited": true,
            "usage_resets_at": 1, "capabilities": ["web_search": "Unavailable"]
        ]
        let plan = SettingsSession<PlanStatus>("provider", transport, {}, initial: paused)
        guard let status = plan.status else { preconditionFailure("Missing account") }
        precondition(status.availabilityIssue != nil)
        let host = NSHostingView(rootView: ChatGPTPanel(session: plan, status: status).frame(width: 430))
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: host.fittingSize),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        until { plan.status?.usage_limited == false }
        precondition(transport.sent == ["provider.status"])
        window.close()
    }

    static func cancelSignIn() {
        let transport = Transport()
        let account = SettingsSession<MailStatus>("gmail", transport, {})
        account.perform("login")
        account.perform("login")
        until { transport.login != nil }
        account.cancelLogin()
        account.cancelLogin()
        until { account.pending == nil }
        precondition(transport.sent == ["gmail.login", "gmail.cancel_login", "gmail.status"])
        precondition(account.status?.connected == false)
    }

    /// Overview lists the user's MCP servers. Opening it only reads their state.
    static func serverSignIn() {
        let transport = Transport()
        let model = HelixSettingsModel(transport: transport, onChange: {}, onStop: {})
        model.open("overview")
        until { model.servers.status != nil && model.servers.pending == nil }
        precondition(!transport.sent.contains("mcp.login"))
        func files() -> ServersStatus.Server { model.servers.status!.servers[0] }
        precondition(files().canSignIn && !files().saved && files().detail == "files.example · Sign-in needed")
        precondition(!model.servers.status!.servers[1].canSignIn)
        let window = window(model)
        model.servers.perform("login", ["server": "files"])
        precondition(model.servers.subject == "files")
        until { model.servers.pending == nil }
        precondition(files().state == .signedIn && files().saved && !files().canSignIn)
        model.servers.perform("logout", ["server": "files"])
        until { model.servers.pending == nil }
        precondition(files().canSignIn && !files().saved)
        window.close()
    }

    /// A scan consumes only its own invitation. Invalid edits must never
    /// block revocation or keep an existing listener open.
    static func remoteAccess() {
        let transport = Transport()
        let model = MobileRemote(transport)
        Task { await model.refresh() }
        until { model.status != nil }
        precondition(model.status?.enabled == false && transport.sent.isEmpty)
        model.draft = .init(network: .loopback, port: "8899")
        model.configure(true)
        until { !model.busy }
        precondition(transport.sent == ["remote.set", "remote.pair"] && model.invitation?.image != nil)

        model.draft.port = "70000"
        Task { await model.watchInvitation() }
        until { transport.invitationWait != nil }
        transport.remote["pair_id"] = nil
        transport.remote["pair_expires"] = nil
        transport.remote["devices"] = [["name": "Телефон", "created": 123, "expires": 456]]
        transport.invitationWait?.resume()
        transport.invitationWait = nil
        until { model.status?.devices.count == 1 }
        precondition(model.invitation == nil && model.draft.port == "70000" && model.draft.number == nil)
        model.revoke()
        until { !model.busy }
        precondition(model.status?.devices.isEmpty == true && transport.sent.last == "remote.revoke")
        model.configure(false)
        until { !model.busy }
        precondition(model.status?.enabled == false && transport.sent.last == "remote.set")
    }

    static func until(_ ready: () -> Bool) {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !ready() {
            precondition(ContinuousClock.now < deadline, "No settings transition")
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        }
    }
}
