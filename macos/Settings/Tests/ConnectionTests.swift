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
            return ["text": instructions]
        case "instructions.set":
            guard !stopped else { throw CocoaError(.fileWriteUnknown) }
            instructions = args["text"] as! String
            return ["text": instructions]
        case "tip.get":
            return ["enabled": false]
        case "wake.refresh":
            return [:]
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
        try firstRun()
        try accountNames()
        localNames()
        switchAccountPanes()
        stoppedSettings()
        instructionsDraft()
        backgroundRegistration()
        usageReset()
        cancelSignIn()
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
        precondition(!HelixFirstRun.claim(snapshot: existing, directory: root))
        precondition(HelixFirstRun.claim(snapshot: fresh, directory: root))
        precondition(!HelixFirstRun.claim(snapshot: fresh, directory: root))

        let transport = Transport()
        let plan = SettingsSession<PlanStatus>("provider", transport, {}, initial: provider)
        let mail = SettingsSession<MailStatus>("gmail", transport, {}, initial: gmail)
        let setup = HelixSetupView(transport: transport, plan: plan, mail: mail, firstRun: true, finish: { _ in })
        let host = NSHostingView(rootView: setup)
        host.frame.size = HelixSetupView.size
        host.layoutSubtreeIfNeeded()
        precondition(transport.sent.isEmpty && transport.serviceChecks == 0)
        precondition(plan.status?.connected == false && mail.status?.configured == false)
    }

    // An existing window can be reopened directly to Gmail while ChatGPT is selected.
    // Relying on onAppear alone left the new pane empty.
    static func switchAccountPanes() {
        let transport = Transport()
        func settings(_ pane: String) -> HelixSettings {
            HelixSettings(transport: transport, initialPane: pane, onChange: {}, onStop: {})
        }
        let host = NSHostingView(rootView: settings("chatgpt"))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 485),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        until { transport.sent.contains("provider.status") }
        window.close()
        host.rootView = settings("gmail")
        until { transport.sent.contains("gmail.status") }
        // Opening Background can only inspect the connection. The normal send
        // path could start a stopped service or interact with an account.
        host.rootView = settings("background")
        until { transport.serviceChecks > 0 }
        precondition(transport.sent == ["provider.status", "tip.get", "gmail.status"])
    }

    /// Merely opening Settings or returning from System Settings must not
    /// restart a deliberately stopped service. The next start updates the same window.
    static func stoppedSettings() {
        let transport = Transport()
        transport.stopped = true
        func settings(_ pane: String) -> HelixSettings {
            HelixSettings(transport: transport, initialPane: pane, serviceStopped: transport.$stopped,
                          onStart: { transport.stopped = false }, onChange: {}, onStop: {})
        }
        let host = NSHostingView(rootView: settings("chatgpt"))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 485),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        host.rootView = settings("background")
        until { transport.serviceChecks > 0 }
        host.rootView = settings("instructions")
        host.layoutSubtreeIfNeeded()
        precondition(transport.sent.isEmpty && transport.stopped)
        host.rootView = settings("gmail")
        host.layoutSubtreeIfNeeded()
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
    }

    /// Reflect the state macOS accepted, even after a registration request
    /// succeeded but still needs approval or removal failed.
    static func backgroundRegistration() {
        let transport = Transport()
        let service = SettingsService(transport.$stopped)
        var login = HelixServices.Registration.unconfirmed
        var wake = HelixServices.Registration.off
        var changes = 0
        let controls = BackgroundControls(read: { $0 == .login ? login : wake }, apply: { feature, enabled in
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
        controls.refresh()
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

    static func until(_ ready: () -> Bool) {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !ready() {
            precondition(ContinuousClock.now < deadline, "No settings transition")
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        }
    }
}
