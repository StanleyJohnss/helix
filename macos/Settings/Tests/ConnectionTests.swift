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
        switchAccountPanes()
        cancelSignIn()
    }

    /// Opening setup is not a login, grant or service registration.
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
