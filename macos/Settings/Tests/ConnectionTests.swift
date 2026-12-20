import AppKit
import SwiftUI

@MainActor
final class Transport {
    var sent: [String] = []
    var serviceChecks = 0
    var login: CheckedContinuation<Void, Error>?

    func serviceRunning() async -> Bool {
        serviceChecks += 1
        return true
    }

    func send(_ cmd: String, _ args: [String: Any] = [:]) async throws -> Any {
        sent.append(cmd)
        switch cmd {
        case "provider.status":
            return ["connected": false, "plan_enabled": false, "usage_limited": false,
                    "accounts": [], "models": [], "capabilities": [:]] as [String: Any]
        case "gmail.status":
            return ["configured": true, "connected": false]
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
        precondition(transport.sent == ["provider.status", "gmail.status"])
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
