import AppKit
import ApplicationServices
import Combine
import ScreenCaptureKit

/// Access belongs to the running interface. Do not persist an authorization
/// result across launches or infer one from a window owned by Helix.
@MainActor
final class HelixMacAccess: ObservableObject {
    enum Capture: String {
        case unverified, allowed, verified, denied, failed
        case noWindow = "no_window"

        var available: Bool { self == .allowed || self == .verified }
        var guidance: String {
            switch self {
            case .unverified:
                "If Screen Recording is already on, try Check Access before restarting Helix."
            case .noWindow:
                "Bring a window from another app onscreen, then check access again."
            case .denied:
                "macOS declined access. Enable Screen Recording for Helix in System Settings. If it’s already on, restart Helix."
            case .failed:
                "Helix couldn’t verify access. Try again or restart Helix."
            case .allowed:
                "macOS reports that Helix has Screen Recording access."
            case .verified:
                "Helix can list other apps’ windows for snapshots."
            }
        }
    }

    static let shared = HelixMacAccess(
        accessibility: { AXIsProcessTrusted() },
        preflight: { CGPreflightScreenCaptureAccess() },
        verify: {
            #if HELIX_UI_TESTING
            // A fixture UI must never request new system permissions.
            return false
            #else
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            return content.windows.contains { isOtherApp($0.owningApplication?.processID) }
            #endif
        }
    )

    static func isOtherApp(_ pid: pid_t?) -> Bool {
        guard let pid else { return false }
        return pid > 0 && pid != getpid()
    }

    @Published private(set) var accessibility: Bool
    @Published private(set) var capture: Capture
    @Published private(set) var checking = false

    private let accessibilityProbe: () -> Bool
    private let preflight: () -> Bool
    private let verify: () async throws -> Bool
    private var lastPreflight: Bool

    init(accessibility: @escaping () -> Bool, preflight: @escaping () -> Bool,
         verify: @escaping () async throws -> Bool) {
        accessibilityProbe = accessibility
        self.preflight = preflight
        self.verify = verify
        self.accessibility = accessibility()
        lastPreflight = preflight()
        capture = lastPreflight ? .allowed : .unverified
    }

    /// These two queries are passive. Keep a stronger ScreenCaptureKit result
    /// while Core Graphics returns the same value, including a stale negative.
    func refresh() {
        let trusted = accessibilityProbe()
        if trusted != accessibility { accessibility = trusted }
        let value = preflight()
        if value != lastPreflight {
            lastPreflight = value
            capture = value ? .allowed : .unverified
        }
    }

    func refreshAfterActivation(delays: [Duration] = [.milliseconds(350), .seconds(1), .seconds(2)]) async {
        refresh()
        for delay in delays {
            do { try await Task.sleep(for: delay) } catch { return }
            refresh()
        }
    }

    func openingScreenSettings() {
        if !lastPreflight && capture == .verified { capture = .unverified }
    }

    /// Only the user-facing Check Access button may start this probe. No
    /// pixels are requested. Only a Boolean leaves the enumeration callback.
    func checkAccess() async {
        guard !checking else { return }
        checking = true
        defer { checking = false }
        do {
            let foundOtherWindow = try await verify()
            refresh()
            capture = foundOtherWindow ? .verified : (lastPreflight ? .allowed : .noWindow)
        } catch {
            recordFailure(error)
        }
    }

    private func recordFailure(_ error: Error) {
        refresh()
        let failure = error as NSError
        capture = failure.domain == SCStreamErrorDomain &&
            failure.code == SCStreamError.Code.userDeclined.rawValue ? .denied : .failed
    }

    func status() -> [String: Any] {
        refresh()
        return ["ok": true, "accessibility": accessibility, "screen_capture": capture.available && !checking,
                "screen_capture_status": checking ? "checking" : capture.rawValue]
    }

    func requireCapture() throws {
        refresh()
        if checking { throw HelixBrowserError("Wait for the access check to finish.") }
        guard capture.available else {
            throw HelixBrowserError("Open Helix Settings → Browser & Mac. " + capture.guidance)
        }
    }

    /// Guard both enumerating the requested window and taking its image.
    /// A refusal from the actual operation supersedes an earlier positive check.
    func withCaptureAccess<T>(_ operation: () async throws -> T) async throws -> T {
        try requireCapture()
        let result: T
        do {
            result = try await operation()
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            recordFailure(error)
            throw HelixBrowserError(capture.guidance)
        }
        try requireCapture()
        return result
    }
}
