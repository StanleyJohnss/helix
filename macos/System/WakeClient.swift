import AppKit
import Foundation
import IOKit.pwr_mgt

/// A bounded, unprivileged idle-sleep assertion. It never holds the display on.
@MainActor private final class Preparation {
    private var assertion: IOPMAssertionID?
    private var deadline = ContinuousClock.now

    func update(seconds: UInt32) {
        let target = ContinuousClock.now + .seconds(seconds)
        if seconds > 0, assertion != nil, deadline > .now,
           (.seconds(-1)...Duration.seconds(1)).contains(deadline.duration(to: target)) { return }
        if let assertion {
            if deadline > .now { IOPMAssertionRelease(assertion) }
            self.assertion = nil
        }
        guard seconds > 0 else { return }
        var token: IOPMAssertionID = 0
        let result = IOPMAssertionCreateWithDescription(
            kIOPMAssertPreventUserIdleSystemSleep as CFString,
            "Preparing a scheduled Helix task" as CFString,
            nil, nil, nil, TimeInterval(seconds), kIOPMAssertionTimeoutActionRelease as CFString, &token
        )
        if result == kIOReturnSuccess {
            assertion = token
            deadline = target
        }
    }
}

@main
private enum WakeClient {
    static func main() async {
        let args = Array(CommandLine.arguments.dropFirst())
        guard getuid() != 0, getuid() == geteuid() else {
            finish(.unavailable("The wake client runs in a user session."))
        }
        if args == ["watch"] {
            watch()
            return
        }
        #if HELIX_LOCAL_WAKE
        let installation = LocalWake(owner: getuid())
        let endpoint = WakeEndpoint.local(installation)
        if args == ["enable"] || args == ["disable"] {
            guard HelixIdentity.launched(by: HelixIdentity.app, endpoint: endpoint) else {
                finish(.unavailable("Change Mac wake in Helix Settings."))
            }
            finish(WakeAuthorization.change(enabled: args == ["enable"], installation: installation))
        }
        guard FileManager.default.fileExists(atPath: installation.plist.path) else {
            finish(.unavailable("To wake this Mac, turn on Wake this Mac in Background settings."))
        }
        #else
        guard let team = HelixIdentity.team(for: HelixIdentity.client) else {
            finish(.unavailable("Waking this Mac requires a notarized Helix build signed with Developer ID."))
        }
        let endpoint = WakeEndpoint.developerID(team)
        #endif
        let request: WakeRequest
        if args == ["status"] {
            request = .inspect
        } else if args == ["cancel"] {
            request = .cancel(retiring: false)
        } else if args.count == 3, args[0] == "reconcile", let at = Int64(args[2]),
                  let id = UUID(uuidString: args[1]) {
            request = .reconcile(id.uuidString, at)
        } else {
            finish(.failure("Invalid wake command."))
        }
        guard HelixIdentity.launched(by: HelixIdentity.service, endpoint: endpoint) else {
            finish(.unavailable("Only the signed Helix service can submit wake requests."))
        }
        finish(await WakeXPC.call(request, endpoint: endpoint))
    }

    private static func finish(_ reply: WakeReply) -> Never {
        FileHandle.standardOutput.write(reply.json + Data([10]))
        exit(reply.ok ? EXIT_SUCCESS : EXIT_FAILURE)
    }

    private static func emit(_ event: String) {
        FileHandle.standardOutput.write(Data("{\"event\":\"\(event)\"}\n".utf8))
    }

    /// No XPC or privileged calls in this process. An EOF means the service is gone.
    @MainActor private static func watch() {
        let session = NSWorkspace.shared.notificationCenter
        let center = NotificationCenter.default
        let observers = [
            session.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { _ in emit("wake") },
            center.addObserver(forName: .NSSystemClockDidChange, object: nil, queue: .main) { _ in emit("clock") },
            center.addObserver(forName: .NSSystemTimeZoneDidChange, object: nil, queue: .main) { _ in emit("zone") }
        ]
        let preparation = Preparation()
        DispatchQueue.global().async {
            while let command = readLine() {
                if command == "release" {
                    DispatchQueue.main.async { preparation.update(seconds: 0) }
                } else if command.hasPrefix("hold "), let seconds = UInt32(command.dropFirst(5)), seconds <= 120 {
                    DispatchQueue.main.async { preparation.update(seconds: seconds) }
                }
            }
            DispatchQueue.main.async {
                preparation.update(seconds: 0)
                exit(EXIT_SUCCESS)
            }
        }
        emit("ready")
        withExtendedLifetime(observers) { RunLoop.main.run() }
    }
}
