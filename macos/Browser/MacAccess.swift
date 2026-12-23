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
                "Allow Screen Recording in System Settings or choose Verify Access if it’s already on."
            case .noWindow:
                "Bring another app’s window onscreen and try again."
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
        verifyWindows: {
            #if HELIX_UI_TESTING
            return false
            #else
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            return hasOtherWindow(content)
            #endif
        }
    )

    static func hasOtherWindow(_ content: SCShareableContent) -> Bool {
        content.windows.contains { isOtherApp($0.owningApplication?.processID) }
    }

    static func isOtherApp(_ pid: pid_t?) -> Bool {
        guard let pid else { return false }
        return pid > 0 && pid != getpid()
    }

    @Published private(set) var accessibility: Bool
    @Published private(set) var capture: Capture
    @Published private(set) var checking = false

    private let accessibilityProbe: () -> Bool
    private let preflight: () -> Bool
    private let verifyWindows: () async throws -> Bool
    private var lastPreflight: Bool
    private var verifyOnReturn = false

    init(accessibility: @escaping () -> Bool, preflight: @escaping () -> Bool,
         verifyWindows: @escaping () async throws -> Bool = { false }) {
        accessibilityProbe = accessibility
        self.preflight = preflight
        self.verifyWindows = verifyWindows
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
            if value { capture = .allowed }
            else if capture != .denied { capture = .unverified }
        }
    }

    func refreshAfterActivation(delays: [Duration] = [.milliseconds(350), .seconds(1), .seconds(2)]) async {
        refresh()
        if verifyOnReturn { await verifyScreenRecording() }
        for delay in delays {
            do { try await Task.sleep(for: delay) } catch { return }
            refresh()
        }
    }

    func openingScreenSettings() {
        // Never trigger a system prompt on ordinary focus or status requests.
        // Only a visit to Screen Recording starts a one-time check on return.
        verifyOnReturn = true
        if capture == .denied || !lastPreflight { capture = .unverified }
    }

    func verifyScreenRecording() async {
        verifyOnReturn = false
        // A user check must reach ScreenCaptureKit even if the cached answer is positive.
        _ = try? await withCaptureAccess(verifyingWindows: { $0 }, recheck: true, verifyWindows)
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

    private var unavailable: HelixBrowserError {
        HelixBrowserError("Open Helix Settings → Browser & Mac. " + capture.guidance)
    }

    /// Settings verification and actual snapshots both use ScreenCaptureKit
    /// to recover from stale preflight. Capturing pixels still requires a grant.
    func withCaptureAccess<T>(verifyingWindows: ((T) -> Bool)? = nil, recheck: Bool = false,
                              _ operation: () async throws -> T) async throws -> T {
        refresh()
        if checking { throw HelixBrowserError("Wait for the access check to finish.") }
        if recheck { capture = .unverified }
        guard capture != .denied, capture.available || verifyingWindows != nil else { throw unavailable }
        let beganWithGrant = lastPreflight
        let verifying = !capture.available
        if verifying { checking = true }
        defer { if verifying { checking = false } }
        let result: T
        do {
            result = try await operation()
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            recordFailure(error)
            throw HelixBrowserError(capture.guidance)
        }
        refresh()
        // An enumeration started before revocation cannot restore access.
        if beganWithGrant && !lastPreflight { throw unavailable }
        if let verifyingWindows, capture != .denied, recheck || !lastPreflight {
            capture = verifyingWindows(result) ? .verified : .noWindow
        } else if lastPreflight, capture == .failed || capture == .unverified {
            capture = .allowed
        }
        guard capture.available else { throw unavailable }
        return result
    }
}
