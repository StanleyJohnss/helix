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

/// A personal build uses a separate launchd job and IOKit namespace per login.
/// Its registration has no executable path or job name supplied by a caller.
struct LocalWake: Sendable {
    static let namespace = "local"
    let owner: uid_t
    var label: String { "\(HelixIdentity.daemon).\(Self.namespace).\(owner)" }
    #if HELIX_UI_TESTING
    var library = URL(fileURLWithPath: "/dev/null")
    #else
    private let library = URL(fileURLWithPath: "/Library")
    #endif
    var daemon: URL { library.appending(path: "PrivilegedHelperTools/" + label) }
    var plist: URL { library.appending(path: "LaunchDaemons/" + label + ".plist") }

    enum Action { case status, bootstrap, bootout }

    func arguments(for action: Action) -> [String] {
        switch action {
        case .status: ["print", "system/" + label]
        case .bootstrap: ["bootstrap", "system", plist.path]
        case .bootout: ["bootout", "system/" + label]
        }
    }

    func launchctl(_ action: Action) throws -> Int32 {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        process.arguments = arguments(for: action)
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        return process.terminationStatus
    }

    #if HELIX_LOCAL_WAKE
    struct Signature {
        let hash: Data
        let developmentTeam: String?
    }

    /// Verify the local app and preserve the exact identity of its nested
    /// helper across the administrator prompt. Never persist a build hash.
    static func verifiedCode(_ file: URL, role: String) -> Signature? {
        var code: SecStaticCode?
        var information: CFDictionary?
        let strict = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckNestedCode)
        guard SecStaticCodeCreateWithPath(file as CFURL, [], &code) == errSecSuccess, let code,
              SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &information) == errSecSuccess,
              let info = information as? [String: Any],
              info[kSecCodeInfoIdentifier as String] as? String == role,
              let flags = info[kSecCodeInfoFlags as String] as? UInt32,
              let hash = info[kSecCodeInfoUnique as String] as? Data
        else { return nil }
        if flags & SecCodeSignatureFlags.adhoc.rawValue != 0 {
            guard SecStaticCodeCheckValidity(code, strict, nil) == errSecSuccess else { return nil }
            return Signature(hash: hash, developmentTeam: nil)
        }
        // A personal team may sign the local installer. The shared daemon
        // remains restricted to Developer ID Application builds.
        let development = """
        anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.1] exists \
        and certificate leaf[field.1.2.840.113635.100.6.1.12] exists \
        and !(entitlement["com.apple.security.get-task-allow"] exists)
        """
        var requirement: SecRequirement?
        guard let team = info[kSecCodeInfoTeamIdentifier as String] as? String, !team.isEmpty,
              SecRequirementCreateWithString(development as CFString, [], &requirement) == errSecSuccess,
              let requirement,
              SecStaticCodeCheckValidity(code, strict, requirement) == errSecSuccess
        else { return nil }
        return Signature(hash: hash, developmentTeam: team)
    }
    #endif
}

enum WakeEndpoint: Sendable {
    case developerID(String)
    case local(LocalWake)

    var name: String {
        switch self {
        case .developerID: HelixIdentity.daemon
        case .local(let service): service.label
        }
    }

    func requirement(roles: [String]) -> String {
        switch self {
        case .developerID(let team): HelixIdentity.requirement(team: team, roles: roles)
        // Ad hoc signatures don't establish authorship. The local daemon
        // authenticates the login UID using XPC. Clients use system launchd.
        case .local: HelixIdentity.identifiers(roles)
        }
    }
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

    static func identifiers(_ roles: [String]) -> String {
        roles.map { "identifier \"\($0)\"" }.joined(separator: " or ")
    }

    static func requirement(team: String, roles: [String]) -> String {
        // Developer ID Application only. Development builds can allow debugger attachment.
        return """
        anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
        and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
        and certificate leaf[subject.OU] = "\(team)" and (\(identifiers(roles))) \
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
    static func launched(by role: String, endpoint: WakeEndpoint) -> Bool {
        let parent = getppid()
        var code: SecCode?
        let attributes = [kSecGuestAttributePid as String: parent] as CFDictionary
        guard parent > 1,
              SecCodeCopyGuestWithAttributes(nil, attributes, [], &code) == errSecSuccess,
              let code, valid(code, requirement: endpoint.requirement(roles: [role]))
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

        init(_ continuation: CheckedContinuation<WakeReply, Never>, endpoint: WakeEndpoint) {
            self.continuation = continuation
            connection = NSXPCConnection(machServiceName: endpoint.name, options: .privileged)
            connection.remoteObjectInterface = NSXPCInterface(with: WakeProtocol.self)
            connection.setCodeSigningRequirement(
                endpoint.requirement(roles: [HelixIdentity.daemon])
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

    static func call(_ request: WakeRequest, endpoint: WakeEndpoint) async -> WakeReply {
        await withCheckedContinuation { continuation in
            let call = Completion(continuation, endpoint: endpoint)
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
