import Foundation
import ServiceManagement
import IOKit.pwr_mgt

/// Called from explicit user actions in Settings. Merely reading status never registers anything.
@MainActor
enum HelixServices {
    #if HELIX_UI_TESTING
    static let agentEnabled = false
    static let wakeEnabled = false
    static let agentStatus = "Unavailable"
    static let wakeStatus = "Unavailable"

    static func openSettings() {}

    static func setAgent(_ enabled: Bool) async throws {
        if enabled { throw CocoaError(.featureUnsupported) }
    }

    static func setWake(_ enabled: Bool) async throws {
        if enabled { throw CocoaError(.featureUnsupported) }
    }
    #else
    private static let agent = SMAppService.agent(plistName: HelixIdentity.service + ".plist")
    private static let wake = SMAppService.daemon(plistName: HelixIdentity.daemon + ".plist")
    private static let team = HelixIdentity.team(for: HelixIdentity.app)

    static var agentEnabled: Bool { agent.status == .enabled }
    static var wakeEnabled: Bool { team != nil && wake.status == .enabled }
    static var agentStatus: String { label(agent.status) }
    static var wakeStatus: String { team == nil ? "Requires signing" : label(wake.status) }

    private struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    private static func label(_ status: SMAppService.Status) -> String {
        switch status {
        case .enabled: "On"
        case .notRegistered: "Off"
        case .requiresApproval: "Needs approval"
        case .notFound: "Unavailable"
        @unknown default: "Unavailable"
        }
    }

    static func openSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }

    static func setAgent(_ enabled: Bool) async throws {
        try await change(agent, enabled)
    }

    static func setWake(_ enabled: Bool) async throws {
        guard let team else {
            if !enabled { return }
            throw Failure("Waking this Mac requires a notarized Helix build signed with Developer ID.")
        }
        if !enabled {
            if wake.status == .enabled {
                let reply = await WakeXPC.call(.cancel(retiring: true), team: team)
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
        try await change(wake, enabled)
    }

    private static func change(_ service: SMAppService, _ enabled: Bool) async throws {
        if enabled {
            switch service.status {
            case .enabled: return
            case .requiresApproval:
                throw Failure("Allow Helix in Login Items in System Settings.")
            default:
                try service.register()
            }
        } else if service.status == .enabled || service.status == .requiresApproval {
            try await service.unregister()
        }
    }
    #endif
}
