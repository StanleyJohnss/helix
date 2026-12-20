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
    private typealias Target = HelixMacFocus<AXUIElement>
    private let access: HelixMacAccess
    init(access: HelixMacAccess? = nil) { self.access = access ?? .shared }

    private var selections: [String: HelixMacSelection<AXUIElement>] = [:]
    private var observed: Target?
    private let focusError = HelixBrowserError("The app, window or field changed. Read the foreground window again.")

    func reset() {
        selections.removeAll()
        observed = nil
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

    private func target(_ bundle: String) throws -> Target {
        guard AXIsProcessTrusted() else { throw HelixBrowserError("Allow Accessibility for Helix in System Settings to use Mac controls.") }
        guard HelixBrowserSafety.unlocked(),
              let app = NSWorkspace.shared.frontmostApplication,
              app.bundleIdentifier == bundle, app.processIdentifier != getpid(), app.isActive
            else { throw focusError }
        let handle = AXUIElementCreateApplication(app.processIdentifier)
        _ = AXUIElementSetMessagingTimeout(handle, 0.25)
        guard let window = linked(handle, kAXFocusedWindowAttribute) else { throw focusError }
        return Target(bundle: bundle, pid: app.processIdentifier, window: window, focused: linked(handle, kAXFocusedUIElementAttribute))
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
        let events = HelixMacEvents(pid: focus.pid)
        func current() -> Bool { active() && (try? target(focus.bundle)) == focus }
        guard current() else { throw focusError }
        switch action {
        case "click":
            let bounds = try frame(of: focus.window)
            try events.click(point(request, in: bounds), in: bounds, request: request)
        case "scroll":
            throw HelixBrowserError("Choose a scroll area from read and supply its element ID.")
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
        let focus = try target(bundle)
        let selected = (request["element"] as? String).flatMap { selections[$0] }
        selections.removeAll()
        if action == "read" { return try await scan(focus, active: active) }
        if action == "snapshot" { return try await snapshot(focus, request: request, active: active) }
        if request["element"] == nil {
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
            let custom = request["button"] != nil || request["count"] != nil || request["modifiers"] != nil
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

    private func snapshot(_ focus: Target, request: [String: Any], active: () -> Bool) async throws -> [String: Any] {
        try access.requireCapture()
        let content = try await access.withCaptureAccess {
            try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        }
        guard active(), try target(focus.bundle) == focus else { throw focusError }
        let frame = try frame(of: focus.window)
        let id = try HelixMacEvents(pid: focus.pid).windowNumber(in: frame)
        guard let window = content.windows.first(where: {
            $0.owningApplication?.processID == focus.pid && $0.windowID == id
        }) else { throw focusError }
        let rect = try HelixBrowserSafety.crop(for: request, bounds: CGRect(origin: .zero, size: frame.size))
        let config = SCStreamConfiguration()
        config.sourceRect = rect
        config.width = max(1, Int(rect.width))
        config.height = max(1, Int(rect.height))
        config.showsCursor = false
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let image = try await access.withCaptureAccess {
            try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        }
        var result = try await HelixBrowserSafety.png(image, rect: rect)
        guard active(), try target(focus.bundle) == focus,
              try self.frame(of: focus.window) == frame else { throw focusError }
        observed = focus
        result["window_width"] = frame.width
        result["window_height"] = frame.height
        return result
    }
}
