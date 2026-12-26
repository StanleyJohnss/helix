import AppKit
import Carbon.HIToolbox
import ScreenCaptureKit
import SwiftUI

@main
@MainActor
struct MacAccessChecks {
    private final class Probe {
        var trusted = false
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

    private static func screenOnly() async throws {
        let access = HelixMacAccess(accessibility: { false }, preflight: { true })
        let bundle = "org.helix.fixture.form.screenonly"
        let bounds = CGRect(x: 100, y: 50, width: 240, height: 120)
        func window(_ id: CGWindowID, pid: pid_t = 17, layer: Int = 0) -> [String: Any] {
            [kCGWindowOwnerPID as String: pid, kCGWindowLayer as String: layer,
             kCGWindowNumber as String: id, kCGWindowBounds as String: bounds.dictionaryRepresentation]
        }
        var windows = [window(1, pid: 42), window(2, layer: 7), window(3), window(4)]
        var changeWindow = false
        var changedPixel = false
        var missingOnce = true
        let control = HelixMacControl(access: access, frontWindow: {
            HelixMacControl.ScreenWindow.front(bundle: $0, pid: 17, windows: windows)
        }, captureImage: { selected, rect, active in
            try require(active() && selected.id == 3 && selected.bundle == bundle, "Wrong capture target")
            // Simulate a window missing from the first ScreenCaptureKit listing.
            if missingOnce {
                missingOnce = false
                return nil
            }
            return try await access.withCaptureAccess {
                let bitmap = CGContext(data: nil, width: Int(rect.width), height: Int(rect.height), bitsPerComponent: 8,
                                       bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                       bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
                if changedPixel {
                    bitmap?.setFillColor(gray: 1, alpha: 1)
                    bitmap?.fill(CGRect(x: 0, y: 0, width: 1, height: 1))
                }
                guard let image = bitmap?.makeImage() else { throw HelixBrowserError("No fixture image") }
                if changeWindow { windows.remove(at: 2) }
                return image
            }
        })
        let request: [String: Any] = ["bundle": bundle, "rect": ["x": 5, "y": 7, "width": 40, "height": 30]]
        let shot = try await control.run("snapshot", request: request, active: { true })
        try require(!access.accessibility && shot["image_base64"] is HelixSnapshotPayload &&
                    shot["width"] as? Int == 40 && shot["height"] as? Int == 30,
                    "Screen Recording alone did not allow a snapshot")
        var repeatRequest = request
        repeatRequest["compare"] = "start"
        let baseline = try await control.run("snapshot", request: repeatRequest, active: { true })
        guard let id = baseline["snapshot_id"] as? String else { throw HelixBrowserError("Missing comparison ID") }
        repeatRequest["compare"] = id
        let same = try await control.run("snapshot", request: repeatRequest, active: { true })
        try require(same["unchanged"] as? Bool == true && same["image_base64"] == nil, "Redundant PNG returned")
        changedPixel = true
        let changed = try await control.run("snapshot", request: repeatRequest, active: { true })
        try require(changed["image_base64"] is HelixSnapshotPayload && changed["snapshot_id"] as? String != id,
                    "A one-pixel change was skipped")
        repeatRequest["compare"] = changed["snapshot_id"]
        control.reset()
        let resumed = try await control.run("snapshot", request: repeatRequest, active: { true })
        try require(resumed["image_base64"] is HelixSnapshotPayload, "A comparison crossed control sessions")
        let sample: [String: Any] = ["bundle": bundle, "points": [["x": 5, "y": 36], ["x": 44, "y": 7]]]
        let colors = try await control.run("sample", request: sample, active: { true })
        try require(colors["rgb"] as? [[Int]] == [[255, 255, 255], [0, 0, 0]],
                    "Screen samples used the wrong window origin")
        changeWindow = true
        let stale = try? await control.run("snapshot", request: request, active: { true })
        try require(stale == nil, "The window changed during the capture")
        print("Verified locally — Screen Recording without Accessibility and a simulated window change")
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

    private static func input() throws {
        // JSON false bridges to NSNumber zero. It must not produce an edge click.
        let invalid: [String: Any] = ["x": NSNumber(value: false), "y": 20]
        try require((try? invalid.screenPoint()) == nil, "A boolean produced a click coordinate")

        func layout(_ id: String) throws -> Data {
            let filter = [kTISPropertyInputSourceID as String: "com.apple.keylayout." + id] as CFDictionary
            guard let sources = TISCreateInputSourceList(filter, true)?.takeRetainedValue() as? [TISInputSource],
                  let source = sources.first, let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
                else { throw HelixBrowserError("No keyboard layout " + id) }
            return Unmanaged<CFData>.fromOpaque(raw).takeUnretainedValue() as Data
        }
        for (ids, name, held, code, added) in [
            (["US"], "a", .maskCommand, kVK_ANSI_A, []), (["French"], "a", .maskCommand, kVK_ANSI_Q, []),
            (["French"], "z", .maskCommand, kVK_ANSI_W, []), (["German"], "z", .maskCommand, kVK_ANSI_Y, []),
            (["DVORAK-QWERTYCMD"], "c", .maskCommand, kVK_ANSI_C, []), (["DVORAK-QWERTYCMD"], "c", [], kVK_ANSI_I, []),
            (["French"], ".", .maskCommand, kVK_ANSI_Comma, .maskShift),
            (["German"], "[", .maskCommand, kVK_ANSI_5, .maskAlternate),
            (["German"], "'", .maskCommand, kVK_ANSI_Backslash, .maskShift),
            (["Russian", "US"], "a", [], kVK_ANSI_A, []), (["RussianWin", "US"], "d", .maskControl, kVK_ANSI_D, [])
        ] as [([String], String, CGEventFlags, Int, CGEventFlags)] {
            let found = try HelixMacEvents.code(for: name, in: ids.map(layout), flags: held)
            try require(found?.code == CGKeyCode(code) && found?.flags == held.union(added),
                        "\(name) presses the wrong key in the \(ids[0]) layout")
        }
        try require(HelixMacEvents.code(for: "a", in: [layout("Russian")], flags: []) == nil, "A key was read from the wrong layout")

        // 300 points of a document 20,000 points high in a 200 point view.
        let next = HelixMacControl.scrolled(0.5, by: 300, content: 20_200, visible: 200)
        try require(next == 0.515 && HelixMacControl.scrolled(0, by: 300, content: 100, visible: 200) == nil &&
                    HelixMacControl.scrolled(0.99, by: 900, content: 20_200, visible: 200) == 1,
                    "Scrolling did not move by the requested distance")

        let parents = ["window": "app", "header": "window", "button": "header", "list": "window", "field": "list", "text": "field"]
        func separate(_ hit: String) -> Bool { HelixMacControl.separate(hit, "field", in: "window") { parents[$0] } }
        try require(separate("button") && separate("header"), "A control under a header counted as visible")
        try require(!separate("text") && !separate("field") && !separate("window") && !separate("app") && !separate("orphan"),
                    "A visible control counted as covered")
        print("Verified locally — keyboard layouts, scroll distance and covered controls")
    }

    static func main() async {
        do { try await run() }
        catch {
            print("Mac access check failed — \(error)")
            exit(1)
        }
    }

    private static func run() async throws {
        try await screenOnly()
        try input()
        let settings = Probe()
        let afterGrant = HelixMacAccess(accessibility: { settings.trusted }, preflight: settings.query, verifyWindows: {
            settings.checks += 1
            return try settings.verification.get()
        })
        await afterGrant.refreshAfterActivation(delays: [.zero])
        try require(settings.checks == 0, "Ordinary focus requested Screen Recording")
        afterGrant.openingScreenSettings()
        await afterGrant.refreshAfterActivation(delays: [.zero])
        await afterGrant.refreshAfterActivation(delays: [.zero])
        try require(settings.checks == 1 && afterGrant.status()["screen_capture"] as? Bool == true,
                    "Returning from System Settings lost a grant because preflight was stale")
        let declined = NSError(domain: SCStreamErrorDomain, code: SCStreamError.Code.userDeclined.rawValue)
        settings.trusted = true
        settings.verification = .failure(declined)
        await afterGrant.verifyScreenRecording()
        try require(settings.checks == 2 && afterGrant.accessibility && afterGrant.capture == .denied,
                    "Verify Access reused a stale verification or missed an Accessibility change")

        settings.preflight = true
        afterGrant.refresh()
        afterGrant.openingScreenSettings()
        await afterGrant.refreshAfterActivation(delays: [.zero])
        await afterGrant.refreshAfterActivation(delays: [.zero])
        try require(settings.checks == 3 && afterGrant.capture == .denied,
                    "A stale positive preflight skipped the one check after visiting Screen Recording")
        settings.verification = .success(false)
        await afterGrant.verifyScreenRecording()
        try require(afterGrant.capture == .noWindow, "A stale positive preflight counted as verification")
        settings.verification = .success(true)
        await afterGrant.verifyScreenRecording()
        try require(settings.checks == 5 && afterGrant.capture == .verified,
                    "An explicit retry could not recover after the user restored access")

        let probe = Probe()
        let access = HelixMacAccess(accessibility: { probe.trusted }, preflight: probe.query)
        func enumerate() async throws {
            _ = try await access.withCaptureAccess(verifyingWindows: { (hasOtherWindow: Bool) in hasOtherWindow }) {
                probe.checks += 1
                return try probe.verification.get()
            }
        }
        let control = HelixMacControl(access: access)
        func status() async throws -> [String: Any] {
            try await control.run("status", request: [:], active: { true })
        }
        let initial = try await status()
        try require(initial["screen_capture_status"] as? String == "unverified" && probe.checks == 0,
                    "A false preflight is inconclusive. Status must not prompt.")
        if CommandLine.arguments.count == 2 { try preview(access, to: URL(fileURLWithPath: CommandLine.arguments[1])) }

        probe.trusted = true
        await access.refreshAfterActivation(delays: [.zero])
        var attempted = false
        do { try await access.withCaptureAccess { attempted = true } } catch is HelixBrowserError {}
        try require(access.accessibility && !attempted && probe.checks == 0,
                    "Focus must refresh Accessibility without requesting a snapshot or prompting")
        try await enumerate()
        let confirmed = try await status()
        let image = try await access.withCaptureAccess { "mock image" }
        try require(confirmed["screen_capture"] as? Bool == true && access.capture == .verified &&
                    image == "mock image" && probe.checks == 1, "False preflight erased a verified grant")

        do {
            try await access.withCaptureAccess { throw declined }
        } catch is HelixBrowserError {}
        await access.refreshAfterActivation(delays: [.zero])
        do { try await enumerate() } catch is HelixBrowserError {}
        do { try await access.withCaptureAccess { attempted = true } } catch is HelixBrowserError {}
        let revoked = try await status()
        try require(!attempted && probe.checks == 1 && revoked["screen_capture"] as? Bool == false && access.capture == .denied,
                    "A real capture refusal must invalidate earlier evidence")

        probe.subsequent = [false, true]
        await access.refreshAfterActivation(delays: [.zero])
        try require(access.capture == .allowed && probe.checks == 1, "A passive retry missed a late grant or prompted")
        probe.verification = .failure(declined)
        do { try await enumerate() } catch is HelixBrowserError {}
        try require(try await status()["screen_capture_status"] as? String == "denied",
                    "Stale positive preflight overwrote the explicit denial")
        probe.preflight = false
        access.refresh()
        try require(access.capture == .denied, "A negative preflight must not reopen a declined request")
        access.openingScreenSettings()

        probe.verification = .success(HelixMacAccess.isOtherApp(getpid()))
        do { try await enumerate() } catch is HelixBrowserError {}
        try require(!access.capture.available, "A Helix-only result cannot establish other-app access")
        probe.verification = .failure(NSError(domain: "fixture", code: declined.code))
        do { try await enumerate() } catch is HelixBrowserError {}
        try require(access.capture == .failed, "A service error was reported as a user refusal")

        probe.preflight = true
        access.refresh()
        probe.subsequent = [true, false]
        probe.verification = .success(true)
        do { try await enumerate() } catch is HelixBrowserError {}
        try require(!access.capture.available, "Enumeration must not override a grant revoked in flight")
        print("Verified locally — passive refresh, stale preflight, ScreenCaptureKit refusal and recovery")
    }
}
