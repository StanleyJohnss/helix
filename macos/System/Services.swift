import Foundation
import ServiceManagement
import IOKit.pwr_mgt

/// Called from explicit user actions in Settings. Merely reading status never registers anything.
enum HelixServices {
    enum Registration: String, Sendable {
        case checking = "Checking…"
        case enabled = "On"
        case off = "Off"
        case approval = "Needs approval"
        case unconfirmed = "Unconfirmed"
        case incomplete = "Incomplete app"
        case repair = "Needs repair"
        case unavailable = "Unavailable"
        case fixture = "Test mode"

        var canEnable: Bool { self == .off || self == .unconfirmed }
        var registered: Bool { self == .enabled || self == .approval || self == .repair }

        static func resolve(_ status: SMAppService.Status, embedded: @autoclosure () -> Bool) -> Self {
            switch status {
            case .enabled: .enabled
            case .requiresApproval: .approval
            case .notRegistered: embedded() ? .off : .incomplete
            // On macOS 27, a fresh ad hoc app can get notFound even with a
            // complete helper. Only an explicit registration can settle this.
            case .notFound: embedded() ? .unconfirmed : .incomplete
            @unknown default: .unavailable
            }
        }
    }

    typealias Status = (login: Registration, wake: Registration, local: Bool)

    /// Looking up the signing team validates code. A local helper may also
    /// need a launchctl query while the legacy registration database catches up.
    static func registrations() async -> Status {
        await Task.detached(priority: .utility) {
            (agentRegistration, wakeRegistration, localWake)
        }.value
    }

    static var agentEnabled: Bool { agentRegistration == .enabled }
    static var wakeEnabled: Bool { wakeRegistration == .enabled }

    #if HELIX_UI_TESTING
    static let localWake = false
    static let agentRegistration = Registration.fixture
    static let wakeRegistration = Registration.fixture

    @MainActor static func openSettings() {}

    static func setAgent(_ enabled: Bool) async throws {
        if enabled { throw CocoaError(.featureUnsupported) }
    }

    static func setWake(_ enabled: Bool) async throws {
        if enabled { throw CocoaError(.featureUnsupported) }
    }
    #else
    private static var agent: SMAppService { .agent(plistName: HelixIdentity.service + ".plist") }
    private static var wake: SMAppService { .daemon(plistName: HelixIdentity.daemon + ".plist") }
    private static let team = HelixIdentity.team(for: HelixIdentity.app)
    static let localWake = team == nil && Bundle.main.object(forInfoDictionaryKey: "HelixLocalWake") as? Bool == true

    static var agentRegistration: Registration {
        .resolve(agent.status, embedded: embedded("LaunchAgents", HelixIdentity.service, "helix-service"))
    }

    static var wakeRegistration: Registration {
        if localWake {
            let job = LocalWake(owner: getuid())
            let binary = FileManager.default.fileExists(atPath: job.daemon.path)
            let plist = FileManager.default.fileExists(atPath: job.plist.path)
            guard binary || plist else {
                return embedded("LaunchDaemons", HelixIdentity.daemon, "helix-waked") ? .off : .incomplete
            }
            guard binary && plist && FileManager.default.isExecutableFile(atPath: job.daemon.path) else { return .repair }
            switch SMAppService.statusForLegacyPlist(at: job.plist) {
            case .requiresApproval: return .approval
            case .enabled: return .enabled
            default:
                // The legacy registry can lag launchd. Files alone are
                // insufficient evidence that the job was bootstrapped.
                return (try? job.launchctl(.status)) == 0 ? .enabled : .repair
            }
        }
        guard team != nil else { return .unavailable }
        return .resolve(wake.status, embedded: embedded("LaunchDaemons", HelixIdentity.daemon, "helix-waked"))
    }

    private struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    private static func embedded(_ folder: String, _ label: String, _ executable: String) -> Bool {
        let bundle = Bundle.main.bundleURL
        let plist = bundle.appending(path: "Contents/Library/\(folder)/\(label).plist")
        let path = "Contents/MacOS/" + executable
        let binary = bundle.appending(path: path)
        guard let data = try? Data(contentsOf: plist),
              let definition = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              definition["Label"] as? String == label, definition["BundleProgram"] as? String == path,
              let file = try? binary.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              file.isRegularFile == true, file.isSymbolicLink != true else { return false }
        return FileManager.default.isExecutableFile(atPath: binary.path)
    }

    @MainActor static func openSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }

    static func setAgent(_ enabled: Bool) async throws {
        try await change(agent, enabled) { agentRegistration }
    }

    static func setWake(_ enabled: Bool) async throws {
        if localWake {
            let client = Bundle.main.bundleURL.appending(path: "Contents/MacOS/helix-wake")
            let reply: WakeReply = try await Task.detached {
                let process = Process()
                let output = Pipe()
                process.executableURL = client
                process.arguments = [enabled ? "enable" : "disable"]
                process.standardInput = FileHandle.nullDevice
                process.standardOutput = output
                process.standardError = FileHandle.nullDevice
                try process.run()
                let data = try output.fileHandleForReading.readToEnd()
                process.waitUntilExit()
                guard let data, let result = try? JSONDecoder().decode(WakeReply.self, from: data),
                      result.ok == (process.terminationStatus == 0) else {
                    return .failure("Couldn’t confirm the change to the local wake helper.")
                }
                return result
            }.value
            guard reply.ok, reply.status == "clear" else {
                throw Failure(reply.error ?? "Couldn’t change the local wake helper.")
            }
            return
        }
        guard let team else {
            if !enabled { return }
            throw Failure("Waking this Mac requires a notarized Helix build signed with Developer ID.")
        }
        if !enabled {
            if wake.status == .enabled {
                let reply = await WakeXPC.call(.cancel(retiring: true), endpoint: .developerID(team))
                guard reply.ok, reply.status == "clear" else {
                    throw Failure(reply.error ?? "Could not confirm cancellation. The wake helper is still registered.")
                }
            } else if let raw = IOPMCopyScheduledPowerEvents()?.takeRetainedValue() {
                guard let events = raw as? [[String: Any]] else {
                    throw Failure("Could not confirm that the wake queue is clear. Keep the helper installed.")
                }
                let prefix = HelixIdentity.daemon + "." + team + "."
                if events.contains(where: {
                    ($0[kIOPMPowerEventAppNameKey] as? String)?.hasPrefix(prefix) == true
                }) {
                    throw Failure("Helix wake requests remain. Approve the helper in Login Items and try turning it off again.")
                }
            }
        }
        try await change(wake, enabled) { wakeRegistration }
    }

    private static func change(_ service: SMAppService, _ enabled: Bool, check: () -> Registration) async throws {
        if enabled {
            let state = check()
            guard !state.registered else { return }
            guard state.canEnable else { throw Failure("Check that you have a complete copy of Helix.") }
            do { try service.register() }
            catch {
                guard !check().registered else { return }
                throw Failure("macOS couldn’t enable this service. \(error.localizedDescription)")
            }
            // Read back authorization after a single request. Never retry the mutation.
            for milliseconds in [150, 500] {
                if check().registered { return }
                try await Task.sleep(for: .milliseconds(milliseconds))
            }
            guard check().registered else {
                throw Failure("macOS hasn’t confirmed setup. Check Helix in Login Items before trying again.")
            }
        } else if check().registered {
            try await service.unregister()
        }
    }
    #endif
}
