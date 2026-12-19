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
    let created: TimeInterval

    func permits(_ action: String, in current: HelixMacFocus<Element>, window: Element?,
                 signature: [String], now: TimeInterval) -> Bool {
        focus == current && current.window == window && signature == self.signature &&
            now >= created && now - created < 60 && (action != "type" || current.focused == element)
    }
}

@MainActor
final class HelixMacControl {
    private typealias Target = HelixMacFocus<AXUIElement>
    private let access: HelixMacAccess
    init(access: HelixMacAccess? = nil) { self.access = access ?? .shared }

    private var selections: [String: HelixMacSelection<AXUIElement>] = [:]
    private let focusError = HelixBrowserError("The app, window or field changed. Read the foreground window again.")

    func reset() { selections.removeAll() }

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
        let protected = attributes[1] == kAXSecureTextFieldSubrole ||
            attributes.joined(separator: " ").range(of: "password|passcode|securetext|one.time|verification.?code|credit.?card|secret|otp",
                                                    options: [.regularExpression, .caseInsensitive]) != nil
        let enabled = fields[5] as? Bool ?? true
        let readable = [kAXStaticTextRole, kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole, kAXCheckBoxRole].contains(role)
        let value = (protected || !readable) ? "" : String((attribute(element, kAXValueAttribute) as? String ?? "").prefix(8193))
        return Field(role: role, title: title, protected: protected, enabled: enabled, value: value,
                     signature: attributes + [value, String(enabled)])
    }

    private func scan(_ focus: Target, active: () -> Bool) async throws -> (result: [String: Any], safe: Bool) {
        var queue = [focus.window], index = 0
        var elements: [[String: Any]] = [], safe = true, truncated = false
        var saved: [String: HelixMacSelection<AXUIElement>] = [:]
        let start = ProcessInfo.processInfo.systemUptime
        while index < queue.count {
            if index.isMultiple(of: 12) { await Task.yield() }
            guard active() else { throw focusError }
            if ProcessInfo.processInfo.systemUptime - start > 2 { truncated = true; break }
            let element = queue[index]
            index += 1
            _ = AXUIElementSetMessagingTimeout(element, 0.15)
            guard let entry = field(element) else { safe = false; continue }
            if entry.protected {
                safe = false
                elements.append(["role": "protected", "label": "User input required"])
                continue
            }
            let id = UUID().uuidString
            let interactive = ![kAXWindowRole, kAXStaticTextRole, kAXGroupRole].contains(entry.role)
            if !entry.title.isEmpty || !entry.value.isEmpty || interactive {
                var row: [String: Any] = ["role": entry.role, "label": entry.title,
                    "focused": focus.focused == element, "enabled": entry.enabled]
                if !entry.value.isEmpty { row["value"] = String(entry.value.prefix(1024)) }
                if entry.enabled && interactive && entry.value.count <= 8192 {
                    row["id"] = id
                    saved[id] = HelixMacSelection(focus: focus, element: element, signature: entry.signature, created: start)
                }
                elements.append(row)
            }
            var raw: CFArray?
            let space = 320 - queue.count
            let status = AXUIElementCopyAttributeValues(element, kAXChildrenAttribute as CFString, 0, space + 1, &raw)
            if status == .success, let children = raw as? [AXUIElement] {
                if children.count > space { truncated = true }
                queue.append(contentsOf: children.prefix(space))
            } else if status == .illegalArgument {
                // An empty AXChildren array has no valid index zero. Confirm it
                // really is a leaf before allowing a window snapshot.
                var count: CFIndex = -1
                let code = AXUIElementGetAttributeValueCount(element, kAXChildrenAttribute as CFString, &count)
                if code != .success || count != 0 { safe = false }
            } else if status != .attributeUnsupported && status != .noValue { safe = false }
        }
        guard active(), try target(focus.bundle) == focus else { throw focusError }
        selections = saved
        return (["ok": true, "bundle": focus.bundle, "elements": elements, "truncated": truncated], safe && !truncated)
    }

    func run(_ action: String, request: [String: Any], active: () -> Bool) async throws -> [String: Any] {
        if action == "status" { return access.status() }
        guard let bundle = request["bundle"] as? String, !bundle.isEmpty else { throw HelixBrowserError("Specify the app bundle identifier.") }
        let focus = try target(bundle)
        let selected = (request["element"] as? String).flatMap { selections[$0] }
        reset()
        if action == "read" { return try await scan(focus, active: active).result }
        if action == "snapshot" { return try await snapshot(focus, request: request, active: active) }
        guard let selected, selected.focus == focus, let entry = field(selected.element), !entry.protected, entry.enabled,
              selected.permits(action, in: focus, window: linked(selected.element, kAXWindowAttribute),
                               signature: entry.signature, now: ProcessInfo.processInfo.systemUptime),
              active(), try target(bundle) == focus else { throw focusError }
        let element = selected.element
        let status: AXError
        switch action {
        case "click":
            status = AXUIElementPerformAction(element, kAXPressAction as CFString)
        case "type":
            guard [kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole].contains(entry.role),
                  let text = request["text"] as? String, text.count <= 8192,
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
        guard try await scan(focus, active: active).safe else { throw HelixBrowserError("This window may contain protected fields.") }
        let content = try await access.withCaptureAccess {
            try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        }
        guard active(), try target(focus.bundle) == focus else { throw focusError }
        let frame = try frame(of: focus.window)
        let windows = content.windows.filter { $0.owningApplication?.processID == focus.pid && $0.frame == frame }
        guard windows.count == 1, let window = windows.first else { throw focusError }
        let rect = try HelixBrowserSafety.crop(for: request, bounds: CGRect(origin: .zero, size: frame.size))
        let config = SCStreamConfiguration()
        let scale = min(1, 1440 / max(rect.width, rect.height))
        config.sourceRect = rect
        config.width = max(1, Int(rect.width * scale))
        config.height = max(1, Int(rect.height * scale))
        config.showsCursor = false
        let filter = SCContentFilter(desktopIndependentWindow: window)
        guard try await scan(focus, active: active).safe else { throw HelixBrowserError("This window may contain protected fields.") }
        let image = try await access.withCaptureAccess {
            try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        }
        guard active(), try self.frame(of: focus.window) == frame,
              try await scan(focus, active: active).safe else { throw focusError }
        return try HelixBrowserSafety.png(image)
    }
}
