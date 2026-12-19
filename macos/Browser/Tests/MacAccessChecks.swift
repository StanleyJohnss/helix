import AppKit
import ScreenCaptureKit
import SwiftUI

@main
@MainActor
struct MacAccessChecks {
    private final class Probe {
        var preflight = false
        var subsequent: [Bool] = []
        var verification: Result<Bool, Error> = .success(true)
        var checks = 0

        func query() -> Bool {
            if !subsequent.isEmpty { preflight = subsequent.removeFirst() }
            return preflight
        }
    }

    private static func require(_ condition: Bool, _ message: String) throws {
        if !condition { throw HelixBrowserError(message) }
    }

    private static func preview(_ access: HelixMacAccess, to url: URL) throws {
        NSApplication.shared.setActivationPolicy(.prohibited)
        NSApplication.shared.appearance = NSAppearance(named: .darkAqua)
        let content = HelixMacControlsPanel(access: access)
            .frame(width: 496)
            .padding(20)
            .background(Color(nsColor: .windowBackgroundColor))
            .environment(\.colorScheme, .dark)
        let view = NSHostingView(rootView: content)
        view.frame.size = view.fittingSize
        let window = NSWindow(contentRect: view.bounds, styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = view
        defer { window.contentView = nil }
        view.layoutSubtreeIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw HelixBrowserError("Could not draw the isolated controls")
        }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let data = bitmap.representation(using: .png, properties: [:]) else {
            throw HelixBrowserError("Could not encode the controls preview")
        }
        try data.write(to: url, options: .atomic)
    }

    static func main() async throws {
        let probe = Probe()
        let access = HelixMacAccess(accessibility: { true }, preflight: probe.query, verify: {
            probe.checks += 1
            return try probe.verification.get()
        })
        let control = HelixMacControl(access: access)
        func status() async throws -> [String: Any] {
            try await control.run("status", request: [:], active: { true })
        }
        let initial = try await status()
        try require(initial["screen_capture_status"] as? String == "unverified" && probe.checks == 0,
                    "A false preflight is inconclusive. Status must not prompt.")
        if CommandLine.arguments.count == 2 { try preview(access, to: URL(fileURLWithPath: CommandLine.arguments[1])) }

        await access.checkAccess()
        let confirmed = try await status()
        let image = try await access.withCaptureAccess { "mock image" }
        try require(confirmed["screen_capture"] as? Bool == true && access.capture == .verified &&
                    image == "mock image" && probe.checks == 1, "False preflight erased a verified grant")

        let declined = NSError(domain: SCStreamErrorDomain, code: SCStreamError.Code.userDeclined.rawValue)
        do {
            try await access.withCaptureAccess { throw declined }
        } catch is HelixBrowserError {}
        var attempted = false
        do { try await access.withCaptureAccess { attempted = true } } catch is HelixBrowserError {}
        let revoked = try await status()
        try require(!attempted && revoked["screen_capture"] as? Bool == false && access.capture == .denied,
                    "A real capture refusal must invalidate earlier evidence")

        probe.subsequent = [false, true]
        await access.refreshAfterActivation(delays: [.zero])
        try require(access.capture == .allowed && probe.checks == 1, "A passive retry missed a late grant or prompted")
        probe.verification = .failure(declined)
        await access.checkAccess()
        try require(try await status()["screen_capture_status"] as? String == "denied",
                    "Stale positive preflight overwrote the explicit denial")
        probe.preflight = false
        access.refresh()
        try require(access.capture == .unverified, "Preflight change was not reflected")

        probe.verification = .success(HelixMacAccess.isOtherApp(getpid()))
        await access.checkAccess()
        try require(!access.capture.available, "A Helix-only result cannot establish other-app access")
        probe.verification = .failure(NSError(domain: "fixture", code: declined.code))
        await access.checkAccess()
        try require(access.capture == .failed, "A service error was reported as a user refusal")
        print("Verified locally — passive refresh, stale preflight, ScreenCaptureKit refusal and recovery")
    }
}
