import AppKit
import ApplicationServices
import ScreenCaptureKit

struct HelixMacFocus<Element: Equatable>: Equatable {
    let bundle: String
    let pid: pid_t
    let window: Element
    let focused: Element?
}

/// A handle is valid for one action while the app, window, focus and element
/// remain unchanged. No keystroke or mouse event is sent to a global queue.
struct HelixMacSelection<Element: Equatable> {
    let focus: HelixMacFocus<Element>
    let element: Element
    let signature: [String]

    func permits(_ action: String, in current: HelixMacFocus<Element>, window: Element?,
                 signature: [String]) -> Bool {
        focus == current && current.window == window && signature == self.signature &&
            (action != "type" || current.focused == element)
    }
}

@MainActor
final class HelixMacControl {
    struct ScreenWindow: Equatable {
        let bundle: String
        let pid: pid_t
        let id: CGWindowID
        let frame: CGRect

        // Prefer the frontmost regular window. An app with only a floating
        // panel still has a valid capture target.
        static func front(bundle: String, pid: pid_t, windows: [[String: Any]]) -> Self? {
            var panel: Self?
            for entry in windows {
                guard entry[kCGWindowOwnerPID as String] as? pid_t == pid,
                      (entry[kCGWindowAlpha as String] as? Double ?? 1) > 0,
                      let id = entry[kCGWindowNumber as String] as? CGWindowID,
                      let bounds = entry[kCGWindowBounds as String] as? NSDictionary,
                      let frame = CGRect(dictionaryRepresentation: bounds), !frame.isEmpty else { continue }
                let window = Self(bundle: bundle, pid: pid, id: id, frame: frame)
                if entry[kCGWindowLayer as String] as? Int == 0 { return window }
                if panel == nil { panel = window }
            }
            return panel
        }
    }

    private typealias Target = HelixMacFocus<AXUIElement>
    typealias CaptureImage = @MainActor (ScreenWindow, CGRect, @MainActor () -> Bool) async throws -> CGImage
    private let access: HelixMacAccess
    private let frontWindow: @MainActor (String) -> ScreenWindow?
    private let captureImage: CaptureImage

    init(access: HelixMacAccess? = nil,
         frontWindow: (@MainActor (String) -> ScreenWindow?)? = nil,
         captureImage: CaptureImage? = nil) {
        let access = access ?? .shared
        self.access = access
        self.frontWindow = frontWindow ?? Self.foregroundWindow
        self.captureImage = captureImage ?? { window, rect, active in
            try await Self.capture(window, rect: rect, access: access, active: active)
        }
    }

    private var selections: [String: HelixMacSelection<AXUIElement>] = [:]
    private var observed: Target?
    private var captured: ScreenWindow?
    private let focusError = HelixBrowserError("The app, window or field changed. Read the foreground window again.")

    func reset() {
        selections.removeAll()
        observed = nil
        captured = nil
    }

    private func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        var item: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, name as CFString, &item) == .success else { return nil }
        return item
    }

    private func linked(_ element: AXUIElement, _ key: String) -> AXUIElement? {
        guard let value = attribute(element, key), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        return (value as! AXUIElement)
    }

    private static func foregroundPID(_ bundle: String) -> pid_t? {
        guard HelixBrowserSafety.unlocked(),
              let app = NSWorkspace.shared.frontmostApplication,
              app.bundleIdentifier == bundle, app.processIdentifier != getpid(), app.isActive
            else { return nil }
        return app.processIdentifier
    }

    private func activate(_ bundle: String, launch: Bool, active: () -> Bool) async throws -> [String: Any] {
        guard active() else { throw CancellationError() }
        guard bundle != Bundle.main.bundleIdentifier else {
            throw HelixBrowserError("Choose the bundle identifier of another app.")
        }
        reset()
        let application: NSRunningApplication
        let running = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
        if let app = running.first(where: { $0.isActive }) ?? running.first {
            application = app
            if !app.isActive {
                guard active() else { throw CancellationError() }
                guard app.activate(options: []) else { throw HelixBrowserError("macOS declined the focus request.") }
            }
        } else {
            guard launch else { throw HelixBrowserError("The app isn’t running. Use activate to open it.") }
            guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle),
                  Bundle(url: url)?.bundleIdentifier == bundle else {
                throw HelixBrowserError("No installed app matches that bundle identifier.")
            }
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = true
            guard active() else { throw CancellationError() }
            application = try await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        }
        // An accepted request does not guarantee foreground ownership.
        for _ in 0..<80 {
            guard active(), !application.isTerminated else { break }
            if application.isFinishedLaunching && Self.foregroundPID(bundle) == application.processIdentifier {
                return ["ok": true, "bundle": bundle, "pid": application.processIdentifier, "active": true]
            }
            try await Task.sleep(for: .milliseconds(25))
        }
        return ["ok": false, "outcome_unknown": true, "error": "The app didn’t take focus. Check status before sending input."]
    }

    private static func foregroundWindow(_ bundle: String) -> ScreenWindow? {
        guard let pid = foregroundPID(bundle),
              let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
                as? [[String: Any]] else { return nil }
        return ScreenWindow.front(bundle: bundle, pid: pid, windows: windows)
    }

    private func target(_ bundle: String) throws -> Target {
        guard AXIsProcessTrusted() else { throw HelixBrowserError("Allow Accessibility for Helix in System Settings to read controls or send input.") }
        guard let pid = Self.foregroundPID(bundle) else { throw focusError }
        let handle = AXUIElementCreateApplication(pid)
        _ = AXUIElementSetMessagingTimeout(handle, 0.25)
        guard let window = linked(handle, kAXFocusedWindowAttribute) else { throw focusError }
        return Target(bundle: bundle, pid: pid, window: window, focused: linked(handle, kAXFocusedUIElementAttribute))
    }

    private struct Field {
        let role: String
        let title: String
        let protected: Bool
        let enabled: Bool
        let value: String
        let signature: [String]
    }

    private func field(_ element: AXUIElement) -> Field? {
        var raw: CFArray?
        let keys = [kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute,
                    kAXDescriptionAttribute, kAXIdentifierAttribute, kAXEnabledAttribute]
        guard AXUIElementCopyMultipleAttributeValues(element, keys as CFArray, [], &raw) == .success,
              let fields = raw as? [Any], fields.count == keys.count, let role = fields[0] as? String else { return nil }
        let attributes = fields.prefix(5).map { String(($0 as? String ?? "").prefix(256)) }
        let title = attributes[2].isEmpty ? attributes[3] : attributes[2]
        let protected = attributes[1] == kAXSecureTextFieldSubrole
        let enabled = fields[5] as? Bool ?? true
        let readable = [kAXStaticTextRole, kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole, kAXCheckBoxRole].contains(role)
        let value = (protected || !readable) ? "" : (attribute(element, kAXValueAttribute) as? String ?? "")
        return Field(role: role, title: title, protected: protected, enabled: enabled, value: value,
                     signature: attributes + [value, String(enabled)])
    }

    private func scan(_ focus: Target, active: () -> Bool) async throws -> [String: Any] {
        let bounds = try? frame(of: focus.window)
        var queue = [focus.window], index = 0
        var elements: [[String: Any]] = [], truncated = false
        var visited = Set<AXUIElement>()
        var saved: [String: HelixMacSelection<AXUIElement>] = [:]
        let start = ProcessInfo.processInfo.systemUptime
        while index < queue.count {
            if index.isMultiple(of: 12) { await Task.yield() }
            guard active() else { throw focusError }
            if ProcessInfo.processInfo.systemUptime - start > 2 { truncated = true; break }
            let element = queue[index]
            index += 1
            guard visited.insert(element).inserted else { continue }
            _ = AXUIElementSetMessagingTimeout(element, 0.15)
            guard let entry = field(element) else { continue }
            if entry.protected {
                elements.append(["role": "protected", "label": "User input required"])
                continue
            }
            let id = UUID().uuidString
            let interactive = ![kAXWindowRole, kAXStaticTextRole, kAXGroupRole].contains(entry.role)
            if !entry.title.isEmpty || !entry.value.isEmpty || interactive {
                var row: [String: Any] = ["role": entry.role, "label": entry.title,
                    "focused": focus.focused == element, "enabled": entry.enabled]
                if !entry.value.isEmpty { row["value"] = String(entry.value.prefix(1024)) }
                if entry.enabled && interactive {
                    if let bounds, let box = try? frame(of: element), bounds.contains(CGPoint(x: box.midX, y: box.midY)) {
                        row["x"] = box.midX - bounds.minX
                        row["y"] = box.midY - bounds.minY
                    }
                    row["id"] = id
                    saved[id] = HelixMacSelection(focus: focus, element: element, signature: entry.signature)
                }
                elements.append(row)
            }
            let children = attribute(element, kAXVisibleChildrenAttribute) ?? attribute(element, kAXChildrenAttribute)
            if let children = children as? [AXUIElement] { queue.append(contentsOf: children) }
        }
        guard active(), try target(focus.bundle) == focus else { throw focusError }
        selections = saved
        captured = nil
        observed = focus
        var result: [String: Any] = ["ok": true, "bundle": focus.bundle, "elements": elements, "truncated": truncated]
        result["window_width"] = bounds?.width
        result["window_height"] = bounds?.height
        return result
    }

    private func point(_ request: [String: Any], in frame: CGRect) throws -> CGPoint {
        guard let x = request["x"] as? NSNumber, let y = request["y"] as? NSNumber,
              x.doubleValue >= 0, y.doubleValue >= 0, x.doubleValue < frame.width, y.doubleValue < frame.height else {
            throw HelixBrowserError("Specify x and y in points from the top left of the window.")
        }
        return CGPoint(x: frame.minX + x.doubleValue, y: frame.minY + y.doubleValue)
    }

    private func directInput(_ action: String, request: [String: Any],
                             focus: Target, active: () -> Bool) async throws -> [String: Any] {
        if let observed, observed.bundle == focus.bundle,
           observed.pid != focus.pid || observed.window != focus.window { throw focusError }
        if let captured, captured.bundle == focus.bundle {
            guard frontWindow(focus.bundle) == captured, captured.pid == focus.pid,
                  try frame(of: focus.window) == captured.frame else { throw focusError }
        }
        let events = HelixMacEvents(pid: focus.pid)
        func current() -> Bool { active() && (try? target(focus.bundle)) == focus }
        guard current() else { throw focusError }
        switch action {
        case "click":
            let bounds = try frame(of: focus.window)
            try events.click(point(request, in: bounds), in: bounds, request: request)
        case "scroll":
            let bounds = try frame(of: focus.window)
            try events.scroll(point(request, in: bounds), in: bounds, request: request)
        case "key":
            try events.press(request)
        case "type":
            guard let text = request["text"] as? String else { throw HelixBrowserError("Supply text to type.") }
            if let element = focus.focused, field(element)?.protected == true {
                throw HelixBrowserError("Enter the value in this secure field yourself.")
            }
            // Quartz keyboard events carry short UTF-16 strings. Keep
            // composed characters intact across successive key pairs.
            var chunk = ""
            for character in text {
                if !chunk.isEmpty && chunk.utf16.count + character.utf16.count > 20 {
                    try events.insert(chunk)
                    chunk.removeAll(keepingCapacity: true)
                    await Task.yield()
                    guard current() else {
                        return ["ok": false, "outcome_unknown": true, "error": "Focus changed during typing. Check the field."]
                    }
                }
                chunk.append(character)
            }
            if !chunk.isEmpty { try events.insert(chunk) }
        default: throw HelixBrowserError("Unsupported Mac action.")
        }
        captured = nil
        observed = focus
        return ["ok": true, "posted": true]
    }

    func run(_ action: String, request: [String: Any], active: () -> Bool) async throws -> [String: Any] {
        if action == "status" {
            var status = access.status()
            #if !HELIX_UI_TESTING
            status["bundle"] = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            #endif
            return status
        }
        guard let bundle = request["bundle"] as? String, !bundle.isEmpty else { throw HelixBrowserError("Specify the app bundle identifier.") }
        if action == "activate" || action == "focus" {
            return try await activate(bundle, launch: action == "activate", active: active)
        }
        if action == "snapshot" {
            selections.removeAll()
            return try await snapshot(bundle, request: request, active: active)
        }
        let focus = try target(bundle)
        let selected = (request["element"] as? String).flatMap { selections[$0] }
        selections.removeAll()
        if action == "read" { return try await scan(focus, active: active) }
        if request.screenOption("element") == nil {
            return try await directInput(action, request: request, focus: focus, active: active)
        }
        guard let selected, selected.focus == focus, let entry = field(selected.element), !entry.protected, entry.enabled,
              selected.permits(action, in: focus, window: linked(selected.element, kAXWindowAttribute),
                               signature: entry.signature),
              active(), try target(bundle) == focus else { throw focusError }
        let element = selected.element
        let status: AXError
        switch action {
        case "click":
            let custom = ["button", "count", "modifiers"].contains { request.screenOption($0) != nil }
            status = custom ? .actionUnsupported : AXUIElementPerformAction(element, kAXPressAction as CFString)
            if status == .actionUnsupported || status == .notImplemented {
                let box = try frame(of: element)
                let center = CGPoint(x: box.midX, y: box.midY)
                let bounds = try frame(of: focus.window)
                guard bounds.contains(center), active(), try target(bundle) == focus else { throw focusError }
                try HelixMacEvents(pid: focus.pid).click(center, in: bounds, request: request)
                return ["ok": true, "posted": true]
            }
        case "type":
            guard [kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole].contains(entry.role),
                  let text = request["text"] as? String,
                  attribute(element, kAXFocusedAttribute) as? Bool == true,
                  try target(bundle) == focus else { throw focusError }
            status = AXUIElementSetAttributeValue(element, kAXValueAttribute as CFString, text as CFString)
        case "scroll":
            guard let amount = request["dy"] as? NSNumber, amount.doubleValue.isFinite,
                  let scrollbar = linked(element, kAXVerticalScrollBarAttribute),
                  let value = attribute(scrollbar, kAXValueAttribute) as? NSNumber,
                  try target(bundle) == focus else { throw focusError }
            let next = min(1, max(0, value.doubleValue + amount.doubleValue / 2000))
            status = AXUIElementSetAttributeValue(scrollbar, kAXValueAttribute as CFString, NSNumber(value: next))
        default: throw HelixBrowserError("Unsupported Mac action.")
        }
        guard status == .success else {
            return ["ok": false, "outcome_unknown": status == .cannotComplete,
                    "error": "The app did not confirm the change. Check the window before another action."]
        }
        if action == "type" {
            guard (try? target(bundle)) == focus, let result = field(element), !result.protected else {
                return ["ok": false, "outcome_unknown": true, "error": "The field changed during input. Check its value."]
            }
            return ["ok": true, "matches": result.value == request["text"] as? String]
        }
        return ["ok": true]
    }

    private func frame(of window: AXUIElement) throws -> CGRect {
        var point = CGPoint.zero, size = CGSize.zero
        guard let origin = attribute(window, kAXPositionAttribute), CFGetTypeID(origin) == AXValueGetTypeID(),
              let dimensions = attribute(window, kAXSizeAttribute), CFGetTypeID(dimensions) == AXValueGetTypeID(),
              AXValueGetValue(origin as! AXValue, .cgPoint, &point),
              AXValueGetValue(dimensions as! AXValue, .cgSize, &size) else { throw focusError }
        return CGRect(origin: point, size: size)
    }

    private func snapshot(_ bundle: String, request: [String: Any], active: () -> Bool) async throws -> [String: Any] {
        guard active(), let target = frontWindow(bundle) else { throw focusError }
        let rect = try HelixBrowserSafety.crop(for: request, bounds: CGRect(origin: .zero, size: target.frame.size))
        func current() -> Bool { active() && frontWindow(bundle) == target }
        let image = try await captureImage(target, rect, current)
        var result = try await HelixBrowserSafety.png(image, rect: rect)
        guard current() else { throw focusError }
        observed = nil
        captured = target
        result["window_width"] = target.frame.width
        result["window_height"] = target.frame.height
        return result
    }

    private static func capture(_ target: ScreenWindow, rect: CGRect, access: HelixMacAccess,
                                active: @MainActor () -> Bool) async throws -> CGImage {
        let verify: ((SCShareableContent) -> Bool)?
        #if HELIX_UI_TESTING
        // A fixture must pass the passive check before enumerating real windows.
        verify = nil
        #else
        verify = HelixMacAccess.hasOtherWindow
        #endif
        let content = try await access.withCaptureAccess(verifyingWindows: verify) {
            try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        }
        guard active(), let window = content.windows.first(where: {
            $0.owningApplication?.processID == target.pid && $0.windowID == target.id
        }) else { throw HelixBrowserError("The foreground window changed. Request another snapshot.") }
        let config = SCStreamConfiguration()
        config.sourceRect = rect
        config.width = max(1, Int(rect.width))
        config.height = max(1, Int(rect.height))
        config.showsCursor = false
        let filter = SCContentFilter(desktopIndependentWindow: window)
        return try await access.withCaptureAccess {
            try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        }
    }
}
