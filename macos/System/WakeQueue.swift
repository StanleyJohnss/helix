import Foundation
import IOKit.pwr_mgt

/// Preserve the exact IOKit triple, including Date precision, when cancelling.
struct PowerEvent: Equatable {
    let time: Date
    let name: String
    let type: String
}

protocol PowerQueue {
    func events() throws -> [PowerEvent]
    func schedule(_ event: PowerEvent) throws
    func cancel(_ event: PowerEvent) throws
}

struct SystemPowerQueue: PowerQueue {
    func events() throws -> [PowerEvent] {
        // The SDK defines NULL to mean that there are no scheduled power events.
        guard let raw = IOPMCopyScheduledPowerEvents()?.takeRetainedValue() else { return [] }
        guard let rows = raw as? [[String: Any]] else { throw PowerError("Could not read the wake queue.") }
        return try rows.compactMap { row in
            guard let name = row[kIOPMPowerEventAppNameKey] as? String,
                  name.hasPrefix(HelixIdentity.daemon + "."),
                  let type = row[kIOPMPowerEventTypeKey] as? String, type == kIOPMAutoWake
            else { return nil }
            guard let time = row[kIOPMPowerEventTimeKey] as? Date,
                  (1...253_402_300_799).contains(time.timeIntervalSince1970) else {
                throw PowerError("A Helix wake request has an invalid time.")
            }
            return PowerEvent(time: time, name: name, type: type)
        }
    }

    func schedule(_ event: PowerEvent) throws {
        let result = IOPMSchedulePowerEvent(event.time as CFDate, event.name as CFString, kIOPMAutoWake as CFString)
        guard result == kIOReturnSuccess else {
            throw PowerError("macOS rejected the wake request (IOKit \(result)).")
        }
    }

    func cancel(_ event: PowerEvent) throws {
        let result = IOPMCancelScheduledPowerEvent(event.time as CFDate, event.name as CFString, event.type as CFString)
        guard result == kIOReturnSuccess else {
            throw PowerError("macOS could not cancel a wake request (IOKit \(result)).")
        }
    }
}

struct PowerError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

/// IOKit stores the event persistently. Its app name carries the team, UID and
/// request UUID, so a daemon restart cannot lose ownership after a successful call.
final class WakeQueue {
    private let system: PowerQueue
    private let prefix: String
    private let lock = NSLock()
    private var retiringUntil: ContinuousClock.Instant?

    init(system: PowerQueue, team: String) {
        self.system = system
        prefix = HelixIdentity.daemon + "." + team + "."
    }

    private func owner(of event: PowerEvent) -> uid_t? {
        guard event.type == kIOPMAutoWake, event.name.hasPrefix(prefix) else { return nil }
        let parts = event.name.dropFirst(prefix.count).split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 2, let owner = uid_t(parts[0]), String(owner) == parts[0],
              let id = UUID(uuidString: String(parts[1])), id.uuidString == parts[1] else { return nil }
        return owner
    }

    func perform(_ request: WakeRequest, uid: uid_t, now: Date = Date()) -> WakeReply {
        lock.withLock {
            guard uid != 0, uid < uid_t.max - 1 else { return .failure("A signed-in user is required.") }
            do {
                let all = try system.events()
                let mine = all.filter { owner(of: $0) == uid }
                switch request {
                case .inspect:
                    let future = mine.filter { $0.time > now }
                    if future.count > 1 { return .failure("More than one wake request needs reconciliation.") }
                    guard let event = future.first else { return .clear }
                    return .init(ok: true, status: "scheduled", at: Int64(event.time.timeIntervalSince1970))

                case .cancel(let retiring):
                    if retiring && all.contains(where: { event in
                        event.time > now && owner(of: event).map { $0 != uid } == true
                    }) {
                        return .failure("Another Mac user still has a Helix wake request. Leave the helper enabled.")
                    }
                    try remove(mine, uid: uid)
                    if retiring {
                        // Close the gap between confirming the empty queue and
                        // SMAppService.unregister. Recover if unregistration failed.
                        retiringUntil = .now + .seconds(120)
                    }
                    return .clear

                case .reconcile(let requestID, let seconds):
                    if let retiringUntil, retiringUntil > .now {
                        return .unavailable("The wake helper is being disabled.")
                    }
                    guard requestID.utf8.count == 36, let id = UUID(uuidString: requestID),
                          seconds <= 253_402_300_799, Double(seconds) > now.timeIntervalSince1970
                    else { return .failure("A future time and a valid wake request ID are required.") }
                    let wanted = PowerEvent(
                        time: Date(timeIntervalSince1970: Double(seconds)),
                        name: prefix + String(uid) + "." + id.uuidString,
                        type: kIOPMAutoWake
                    )
                    if mine != [wanted] {
                        try remove(mine, uid: uid)
                        try system.schedule(wanted)
                        guard try system.events().filter({ owner(of: $0) == uid }) == [wanted] else {
                            return .failure("macOS did not confirm the wake request. Refresh its status.")
                        }
                    }
                    return .init(ok: true, status: "scheduled", at: seconds)
                }
            } catch {
                return .failure(error.localizedDescription)
            }
        }
    }

    private func remove(_ events: [PowerEvent], uid: uid_t) throws {
        guard !events.isEmpty else { return }
        for event in events { try system.cancel(event) }
        guard try !system.events().contains(where: { owner(of: $0) == uid }) else {
            throw PowerError("macOS did not confirm cancellation. A wake request may remain.")
        }
    }
}
