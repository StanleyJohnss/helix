import Foundation
import Security

// Only this protocol crosses the privilege boundary. The peer UID comes from XPC.
@objc(HelixWakeProtocol)
protocol WakeProtocol {
    func inspect(withReply reply: @escaping (Data) -> Void)
    func reconcile(_ request: String, at time: Int64, withReply reply: @escaping (Data) -> Void)
    func cancel(_ retiring: Bool, withReply reply: @escaping (Data) -> Void)
}

struct WakeReply: Codable, Sendable {
    let ok: Bool
    let status: String
    var at: Int64?
    var error: String?

    static func unavailable(_ reason: String) -> Self {
        WakeReply(ok: false, status: "unavailable", error: reason)
    }

    static func failure(_ reason: String) -> Self {
        WakeReply(ok: false, status: "error", error: reason)
    }

    static let clear = WakeReply(ok: true, status: "clear")

    var json: Data { (try? JSONEncoder().encode(self)) ?? Data() }
}

enum WakeRequest: Sendable {
    case inspect
    case reconcile(String, Int64)
    case cancel(retiring: Bool)
}

enum HelixIdentity {
    static let app = "org.helix.desktop"
    static let service = app + ".service"
    static let daemon = app + ".wake"
    static let client = app + ".wake-client"

    // Derive the expected team from *this* executable. Never accept it from the caller.
    static func team(for role: String) -> String? {
        var code: SecCode?
        var bundle: SecStaticCode?
        var information: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &bundle) == errSecSuccess, let bundle,
              SecCodeCopySigningInformation(bundle, SecCSFlags(rawValue: kSecCSSigningInformation), &information) == errSecSuccess,
              let info = information as? [String: Any],
              let team = info[kSecCodeInfoTeamIdentifier as String] as? String,
              team.utf8.count == 10,
              team.utf8.allSatisfy({ (65...90).contains($0) || (48...57).contains($0) }),
              valid(code, requirement: requirement(team: team, roles: [role]))
        else { return nil }
        return team
    }

    static func requirement(team: String, roles: [String]) -> String {
        let allowed = roles.map { "identifier \"\($0)\"" }.joined(separator: " or ")
        // Developer ID Application only. Development builds can allow debugger attachment.
        return """
        anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
        and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
        and certificate leaf[subject.OU] = "\(team)" and (\(allowed)) \
        and !(entitlement["com.apple.security.get-task-allow"] exists)
        """
    }

    private static func valid(_ code: SecCode, requirement: String) -> Bool {
        var compiled: SecRequirement?
        guard SecRequirementCreateWithString(requirement as CFString, [], &compiled) == errSecSuccess,
              let compiled else { return false }
        return SecCodeCheckValidity(code, [], compiled) == errSecSuccess
    }

    // A copied, legitimately signed CLI must not become a public proxy for the daemon.
    static func launchedByService(team: String) -> Bool {
        let parent = getppid()
        var code: SecCode?
        let attributes = [kSecGuestAttributePid as String: parent] as CFDictionary
        guard parent > 1,
              SecCodeCopyGuestWithAttributes(nil, attributes, [], &code) == errSecSuccess,
              let code, valid(code, requirement: requirement(team: team, roles: [service]))
        else { return false }
        return getppid() == parent
    }
}

enum WakeXPC {
    // Errors, interrupted connections, timeout and a late successful reply can race.
    private final class Completion: @unchecked Sendable {
        let connection: NSXPCConnection
        private let lock = NSLock()
        private var continuation: CheckedContinuation<WakeReply, Never>?

        init(_ continuation: CheckedContinuation<WakeReply, Never>, team: String) {
            self.continuation = continuation
            connection = NSXPCConnection(machServiceName: HelixIdentity.daemon, options: .privileged)
            connection.remoteObjectInterface = NSXPCInterface(with: WakeProtocol.self)
            connection.setCodeSigningRequirement(
                HelixIdentity.requirement(team: team, roles: [HelixIdentity.daemon])
            )
        }

        func finish(_ reply: WakeReply) {
            let once = lock.withLock {
                defer { continuation = nil }
                return continuation
            }
            guard let once else { return }
            connection.invalidate()
            once.resume(returning: reply)
        }
    }

    static func call(_ request: WakeRequest, team: String) async -> WakeReply {
        await withCheckedContinuation { continuation in
            let call = Completion(continuation, team: team)
            let offline = WakeReply.unavailable("The wake helper is unavailable. Check Login Items in System Settings.")
            call.connection.invalidationHandler = { call.finish(offline) }
            call.connection.interruptionHandler = { call.finish(.failure("The wake helper disconnected. Check the wake request again.")) }
            call.connection.activate()
            guard let proxy = call.connection.remoteObjectProxyWithErrorHandler({ _ in
                call.finish(offline)
            }) as? WakeProtocol else {
                call.finish(offline)
                return
            }
            let reply: (Data) -> Void = { data in
                let result = try? JSONDecoder().decode(WakeReply.self, from: data)
                call.finish(result ?? .failure("The wake helper returned an invalid reply."))
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + 5) {
                call.finish(.failure("The wake request timed out. Its outcome is unknown."))
            }
            switch request {
            case .inspect: proxy.inspect(withReply: reply)
            case let .reconcile(id, at): proxy.reconcile(id, at: at, withReply: reply)
            case .cancel(let retiring): proxy.cancel(retiring, withReply: reply)
            }
        }
    }
}
