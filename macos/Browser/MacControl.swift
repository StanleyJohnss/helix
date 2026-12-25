import AppKit
import ApplicationServices
import CryptoKit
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
    var inspectedPoint: CGPoint?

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
    typealias CaptureImage = @MainActor (ScreenWindow, CGRect, @MainActor () -> Bool) async throws -> CGImage?
    private let requestActivation: @MainActor (NSRunningApplication) -> Bool
    private let access: HelixMacAccess
    private let frontWindow: @MainActor (String) -> ScreenWindow?
    private let captureImage: CaptureImage

    init(access: HelixMacAccess? = nil,
         requestActivation: @escaping @MainActor (NSRunningApplication) -> Bool = { $0.activate(options: []) },
         frontWindow: (@MainActor (String) -> ScreenWindow?)? = nil,
         captureImage: CaptureImage? = nil) {
        let access = access ?? .shared
        self.requestActivation = requestActivation
        self.access = access
        self.frontWindow = frontWindow ?? Self.foregroundWindow
        self.captureImage = captureImage ?? { window, rect, active in
            try await Self.capture(window, rect: rect, access: access, active: active)
        }
    }

    private var selections: [String: HelixMacSelection<AXUIElement>] = [:]
    private var observed: Target?
    private var captured: ScreenWindow?
    private var pointer: HelixMacPointerPanel?
    // Keep one comparison token per control session. No pixels or capture
    // resources survive the request. A missing baseline always gives a PNG.
    private struct Comparison: Equatable {
        let window: ScreenWindow
        let area: CGRect
        let format: CGBitmapInfo
        let space: CGColorSpace
        let pixels: SHA256.Digest

        @concurrent static func make(_ image: CGImage, window: ScreenWindow, area: CGRect) async -> Self? {
            guard !Task.isCancelled, image.bitsPerPixel == 32, image.bitsPerComponent == 8,
                  image.width == Int(area.width), image.height == Int(area.height),
                  image.decode == nil, let space = image.colorSpace, space.model == .rgb,
                  let bytes = image.dataProvider?.data, CFDataGetLength(bytes) >= image.height * image.bytesPerRow
                else { return nil }
            // ScreenCaptureKit pads both the rows and the end of an IOSurface.
            // Only visible pixels should affect this comparison.
            let width = image.width * 4
            let data = Data(referencing: bytes as NSData)
            var hash = SHA256()
            if width == image.bytesPerRow {
                hash.update(data: data.prefix(width * image.height))
            } else {
                for y in 0..<image.height {
                    let offset = y * image.bytesPerRow
                    hash.update(data: data[offset..<(offset + width)])
                }
            }
            return Self(window: window, area: area, format: image.bitmapInfo, space: space, pixels: hash.finalize())
        }
    }
    private var comparison: (id: String, frame: Comparison)?
    /// Set when the app did not answer an Accessibility request in time.
    private var unanswered = false
    private let inactiveApp = HelixBrowserError("The requested app is not in front. Check status, then focus the intended app before reading it again.")
    private let focusError = HelixBrowserError("The app, window or field changed. Read the foreground window again.")

    func reset() {
        pointer?.dismiss()
        selections.removeAll()
        observed = nil
        captured = nil
        comparison = nil
    }

    private func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        var item: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(element, name as CFString, &item)
        if status == .cannotComplete { unanswered = true }
        return status == .success ? item : nil
    }

    private static let focusKeys = [kAXFocusedWindowAttribute, kAXFocusedUIElementAttribute] as CFArray
    private static let valueChildrenKeys = [kAXValueAttribute, kAXChildrenAttribute] as CFArray
    private static let frameKeys = [kAXPositionAttribute, kAXSizeAttribute] as CFArray
    private static let placementKeys = [kAXPositionAttribute, kAXSizeAttribute, kAXWindowAttribute] as CFArray
    private static let fieldKeys = [kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute,
                                    kAXDescriptionAttribute, kAXIdentifierAttribute, kAXEnabledAttribute]
    private static let controlKeys = fieldKeys as CFArray
    private static let scanKeys = (fieldKeys + [kAXPositionAttribute, kAXSizeAttribute, kAXVisibleChildrenAttribute]) as CFArray

    private func attributes(_ element: AXUIElement, _ keys: CFArray, allowSingleReads: Bool = false) -> [AnyObject]? {
        var raw: CFArray?
        let status = AXUIElementCopyMultipleAttributeValues(element, keys, [], &raw)
        if status == .cannotComplete { unanswered = true }
        // Some apps only implement single reads.
        if allowSingleReads, status == .notImplemented || status == .attributeUnsupported,
           let names = keys as? [String] {
            return names.map { attribute(element, $0) ?? NSNull() }
        }
        guard status == .success, let values = raw as? [AnyObject],
              values.count == CFArrayGetCount(keys) else { return nil }
        return values
    }

    private func linked(_ value: CFTypeRef?) -> AXUIElement? {
        guard let value, CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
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
                if !requestActivation(app) {
                    // A background controller can lose AppKit activation. Only
                    // an explicit focus/activate may bring the app forward.
                    guard active() else { throw CancellationError() }
                    guard !app.isTerminated else { throw HelixBrowserError("The app quit before it took focus.") }
                    let declined = HelixBrowserError("macOS declined focus. Bring the app forward and check status.")
                    guard AXIsProcessTrusted() else { throw declined }
                    let handle = AXUIElementCreateApplication(app.processIdentifier)
                    _ = AXUIElementSetMessagingTimeout(handle, 0.25)
                    let status = AXUIElementSetAttributeValue(handle, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
                    guard status == .success || status == .cannotComplete else { throw declined }
                }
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
        guard let pid = Self.foregroundPID(bundle) else { throw inactiveApp }
        let handle = AXUIElementCreateApplication(pid)
        _ = AXUIElementSetMessagingTimeout(handle, 0.25)
        guard let fields = attributes(handle, Self.focusKeys, allowSingleReads: true),
              let window = linked(fields[0]) else { throw focusError }
        return Target(bundle: bundle, pid: pid, window: window, focused: linked(fields[1]))
    }

    private struct Field {
        let role: String
        let title: String
        let protected: Bool
        let enabled: Bool
        let value: String
        let fields: [AnyObject]
        let children: [AXUIElement]?

        var interactive: Bool { ![kAXWindowRole, kAXStaticTextRole, kAXGroupRole].contains(role) }

        func row(focused: Bool) -> [String: Any] {
            if protected { return ["role": "protected", "label": "User input required"] }
            var item: [String: Any] = ["role": role, "label": title, "focused": focused, "enabled": enabled]
            if !value.isEmpty { item["value"] = String(value.prefix(1024)) }
            // Typing into the element replaces all of the value, including the
            // part that is not shown here.
            if !value.dropFirst(1024).isEmpty {
                item["truncated"] = true
                item["length"] = value.count
            }
            return item
        }

        var signature: [String] {
            fields.prefix(5).map { String(($0 as? String ?? "").prefix(256)) } + [value, String(enabled)]
        }
    }

    private func field(_ element: AXUIElement, scanning: Bool = false) -> Field? {
        guard let fields = attributes(element, scanning ? Self.scanKeys : Self.controlKeys, allowSingleReads: true),
              let role = fields[0] as? String else { return nil }
        let title = fields[2] as? String ?? ""
        let label = title.isEmpty ? (fields[3] as? String ?? "") : title
        let protected = fields[1] as? String == kAXSecureTextFieldSubrole
        let enabled = fields[5] as? Bool ?? true
        let readable = [kAXStaticTextRole, kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole, kAXCheckBoxRole].contains(role)
        // Never request AXValue before checking the subrole. Ask for the full
        // child list only when the app provides no visible subset.
        var children = scanning && !protected ? fields[8] as? [AXUIElement] : nil
        let needsChildren = scanning && !protected && children == nil
        let rawValue: AnyObject?
        if needsChildren, readable, let extra = attributes(element, Self.valueChildrenKeys) {
            rawValue = extra[0]
            children = extra[1] as? [AXUIElement]
        } else {
            rawValue = (protected || !readable) ? nil : attribute(element, kAXValueAttribute)
            if needsChildren { children = attribute(element, kAXChildrenAttribute) as? [AXUIElement] }
        }
        // AppKit checkboxes use numbers. Include their state in stale-handle checks.
        let number = role == kAXCheckBoxRole ? rawValue as? NSNumber : nil
        let value = rawValue as? String ?? number?.stringValue ?? ""
        return Field(role: role, title: String(label.prefix(256)), protected: protected, enabled: enabled,
                     value: value, fields: fields, children: children)
    }

    private func scan(_ focus: Target, active: () -> Bool) async throws -> [String: Any] {
        let bounds = try? frame(of: focus.window)
        var queue = [focus.window], index = 0
        var elements: [[String: Any]] = [], truncated = false
        var visited = Set<AXUIElement>()
        var saved: [String: HelixMacSelection<AXUIElement>] = [:]
        // The broker checks the login session via WindowServer. Check it
        // after each yield and again before publishing any handles.
        let start = ContinuousClock.now
        var lastYield = start
        unanswered = false
        while index < queue.count {
            if index.isMultiple(of: 12) || .now - lastYield >= .milliseconds(10) {
                await Task.yield()
                guard active() else { throw focusError }
                lastYield = .now
            }
            guard !Task.isCancelled else { throw focusError }
            if .now - start > .seconds(2) { truncated = true; break }
            let element = queue[index]
            index += 1
            guard visited.insert(element).inserted else { continue }
            _ = AXUIElementSetMessagingTimeout(element, 0.15)
            guard let entry = field(element, scanning: true) else {
                if element == focus.window { throw HelixBrowserError("The app did not answer. Read the window again.") }
                continue
            }
            if entry.protected || !entry.title.isEmpty || !entry.value.isEmpty || entry.interactive {
                var row = entry.row(focused: focus.focused == element)
                if !entry.protected && entry.enabled && entry.interactive {
                    let id = UUID().uuidString
                    if let bounds, let box = frame(entry.fields[6], entry.fields[7]),
                       bounds.contains(CGPoint(x: box.midX, y: box.midY)) {
                        row["x"] = box.midX - bounds.minX
                        row["y"] = box.midY - bounds.minY
                    }
                    row["id"] = id
                    saved[id] = HelixMacSelection(focus: focus, element: element, signature: entry.signature)
                }
                elements.append(row)
            }
            if let children = entry.children { queue.append(contentsOf: children) }
        }
        // A control that did not answer is missing, with everything inside it.
        truncated = truncated || unanswered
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
        let offset = try request.screenPoint()
        guard CGRect(origin: .zero, size: frame.size).contains(offset) else {
            throw HelixBrowserError("Specify x and y in points from the top left of the window.")
        }
        return CGPoint(x: frame.minX + offset.x, y: frame.minY + offset.y)
    }

    // Hit-test the intended process. A sheet or a panel in the same app
    // can cover the window even when it has the exact same frame.
    private func hit(_ point: CGPoint, in focus: Target) throws -> AXUIElement {
        let app = AXUIElementCreateApplication(focus.pid)
        _ = AXUIElementSetMessagingTimeout(app, 0.25)
        var hit: AXUIElement?
        guard AXUIElementCopyElementAtPosition(app, Float(point.x), Float(point.y), &hit) == .success,
              let hit else { throw focusError }
        let position = placement(of: hit)
        guard position.window == focus.window, position.frame?.contains(point) == true else { throw focusError }
        return hit
    }

    private func indicateClick(_ point: CGPoint, in focus: Target, window: Int? = nil) {
        guard let primary = NSScreen.screens.first, point.x.isFinite, point.y.isFinite else { return }
        let location = CGPoint(x: point.x, y: primary.frame.maxY - point.y)
        let hit = NSWindow.windowNumber(at: location, belowWindowWithWindowNumber: 0)
        if let window {
            guard hit == window else { return }
        } else {
            // AXPress has no window number. Never mark a point now covered
            // by another app, even if the pressed app is still active.
            guard let id = CGWindowID(exactly: hit), id != kCGNullWindowID,
                  let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, id) as? [[String: Any]],
                  windows.first?[kCGWindowOwnerPID as String] as? pid_t == focus.pid else { return }
        }
        guard Self.foregroundPID(focus.bundle) == focus.pid else { return }
        if pointer == nil { pointer = HelixMacPointerPanel() }
        pointer?.show(at: location)
    }

    /// Whether neither element contains the other. False when the parents of
    /// one of them do not lead to the window, since then nothing is known.
    static func separate<Element: Hashable>(_ first: Element, _ second: Element, in window: Element,
                                            parent: (Element) -> Element?) -> Bool {
        func outside(_ outer: Element, _ inner: Element) -> Bool {
            var node = inner, visited = Set<Element>()
            while node != outer {
                guard visited.insert(node).inserted, visited.count < 200 else { return false }
                guard let next = parent(node) else { return visited.contains(window) }
                node = next
            }
            return false
        }
        return outside(first, second) && outside(second, first)
    }

    /// Whether another control or a sheet is drawn over this point of the
    /// element. A scrolled field keeps its frame under a header, for example.
    private func covered(_ element: AXUIElement, at point: CGPoint, in focus: Target) throws -> Bool {
        let app = AXUIElementCreateApplication(focus.pid)
        _ = AXUIElementSetMessagingTimeout(app, 0.25)
        var hit: AXUIElement?
        let status = AXUIElementCopyElementAtPosition(app, Float(point.x), Float(point.y), &hit)
        if status == .cannotComplete { throw HelixBrowserError("The app did not answer. Read the window again.") }
        // Some apps have no hit test. Their clicks still go to the center.
        guard status == .success, let hit else { return false }
        if let window = linked(attribute(hit, kAXWindowAttribute)), window != focus.window { return true }
        return Self.separate(hit, element, in: focus.window) { node in
            _ = AXUIElementSetMessagingTimeout(node, 0.15)
            return linked(attribute(node, kAXParentAttribute))
        }
    }

    /// The new position of a scroll bar, from 0 to 1, after moving the content
    /// by a number of points. Nil when there is nothing to scroll.
    static func scrolled(_ position: Double, by points: Double, content: Double, visible: Double) -> Double? {
        guard content > visible, visible > 0 else { return nil }
        return min(1, max(0, position + points / (content - visible)))
    }

    // A direct hit can land on a child of a secure field that scan would skip.
    private func protectedPath(_ element: AXUIElement, in focus: Target) throws -> Bool {
        var node = element
        var visited = Set<AXUIElement>()
        let start = ContinuousClock.now
        while node != focus.window {
            guard !Task.isCancelled, visited.insert(node).inserted, .now - start < .seconds(2) else { throw focusError }
            _ = AXUIElementSetMessagingTimeout(node, 0.15)
            var role: CFTypeRef?
            let status = AXUIElementCopyAttributeValue(node, kAXSubroleAttribute as CFString, &role)
            guard status == .success || status == .noValue || status == .attributeUnsupported else { throw focusError }
            if role as? String == kAXSecureTextFieldSubrole { return true }
            guard let parent = linked(attribute(node, kAXParentAttribute)) else { throw focusError }
            node = parent
        }
        return false
    }

    private func inspect(_ request: [String: Any], in focus: Target, active: () -> Bool) throws -> [String: Any] {
        let bounds = try frame(of: focus.window)
        let location = try point(request, in: bounds)
        if let observed, observed.bundle == focus.bundle,
           observed.pid != focus.pid || observed.window != focus.window { throw focusError }
        if let captured, captured.bundle == focus.bundle {
            guard captured.pid == focus.pid, captured.frame == bounds, frontWindow(focus.bundle) == captured else {
                throw focusError
            }
        }
        guard active() else { throw focusError }
        let element = try hit(location, in: focus)
        var row: [String: Any] = ["role": "protected", "label": "User input required"]
        var saved: [String: HelixMacSelection<AXUIElement>] = [:]
        if try !protectedPath(element, in: focus) {
            guard let entry = field(element) else { throw focusError }
            row = entry.row(focused: focus.focused == element)
            if !entry.protected && entry.enabled && entry.interactive {
                let id = UUID().uuidString
                row["id"] = id
                row["x"] = location.x - bounds.minX
                row["y"] = location.y - bounds.minY
                saved[id] = HelixMacSelection(focus: focus, element: element, signature: entry.signature, inspectedPoint: location)
            }
        }
        guard active(), try hit(location, in: focus) == element, try frame(of: focus.window) == bounds,
              try target(focus.bundle) == focus else { throw focusError }
        observed = focus
        selections = saved
        return ["ok": true, "bundle": focus.bundle, "window_width": bounds.width,
                "window_height": bounds.height, "elements": [row]]
    }

    private func directInput(_ action: String, request: [String: Any],
                             focus: Target, active: () -> Bool) async throws -> [String: Any] {
        if let observed, observed.bundle == focus.bundle,
           observed.pid != focus.pid || observed.window != focus.window { throw focusError }
        func current() -> Bool { active() && (try? target(focus.bundle)) == focus }
        let snapshot = captured?.bundle == focus.bundle ? captured : nil
        if let snapshot {
            guard snapshot.pid == focus.pid, try frame(of: focus.window) == snapshot.frame,
                  frontWindow(focus.bundle) == snapshot else { throw focusError }
        }
        guard current() else { throw focusError }
        // A panel can have the same bounds as the captured window. Route to
        // the exact ID we just verified, without a second WindowServer lookup.
        let events = HelixMacEvents(pid: focus.pid, windowID: snapshot?.id)
        switch action {
        case "click", "scroll":
            let bounds = try snapshot?.frame ?? frame(of: focus.window)
            let location = try point(request, in: bounds)
            if action == "click" {
                let window = try events.click(location, in: bounds, request: request)
                indicateClick(location, in: focus, window: window)
            } else {
                try events.scroll(location, in: bounds, request: request)
            }
        case "key":
            try events.press(request)
        case "type":
            guard let text = request["text"] as? String else { throw HelixBrowserError("Supply text to type.") }
            if let element = focus.focused, attribute(element, kAXSubroleAttribute) as? String == kAXSecureTextFieldSubrole {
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
        // A refused or unconfirmed click must not look like the previous one.
        // Keep the panel in place if the next click can replace the marker.
        let previous = action == "click" ? pointer?.revision : nil
        defer { if let previous, pointer?.revision == previous { pointer?.dismiss() } }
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
        // A failed foreground check must also consume the previous one-use IDs.
        let selected = (request["element"] as? String).flatMap { selections[$0] }
        selections.removeAll()
        let focus = try target(bundle)
        if action == "read" { return try await scan(focus, active: active) }
        if action == "inspect" { return try inspect(request, in: focus, active: active) }
        if request.screenOption("element") == nil {
            return try await directInput(action, request: request, focus: focus, active: active)
        }
        guard let selected, selected.focus == focus else { throw focusError }
        if let point = selected.inspectedPoint {
            guard try hit(point, in: focus) == selected.element,
                  try !protectedPath(selected.element, in: focus) else { throw focusError }
        }
        guard let entry = field(selected.element), !entry.protected, entry.enabled else { throw focusError }
        let position = placement(of: selected.element)
        guard selected.permits(action, in: focus, window: position.window, signature: entry.signature),
              active(), try target(bundle) == focus else { throw focusError }
        let element = selected.element
        let status: AXError
        switch action {
        case "click":
            let custom = ["button", "count", "modifiers"].contains { request.screenOption($0) != nil }
            status = custom ? .actionUnsupported : AXUIElementPerformAction(element, kAXPressAction as CFString)
            if status == .actionUnsupported || status == .notImplemented {
                let box = try frame(of: element)
                let center = selected.inspectedPoint ?? CGPoint(x: box.midX, y: box.midY)
                let bounds = try frame(of: focus.window)
                guard bounds.contains(center) else { throw focusError }
                if selected.inspectedPoint == nil, try covered(element, at: center, in: focus) {
                    throw HelixBrowserError("The control is covered or out of view. Scroll to it and read the window again, or click by x and y.")
                }
                guard active(), try target(bundle) == focus else { throw focusError }
                let window = try HelixMacEvents(pid: focus.pid, windowID: nil).click(center, in: bounds, request: request)
                indicateClick(center, in: focus, window: window)
                return ["ok": true, "posted": true]
            }
            let center = position.frame.flatMap { $0.isEmpty ? nil : CGPoint(x: $0.midX, y: $0.midY) }
            if status == .success, let point = selected.inspectedPoint ?? center {
                indicateClick(point, in: focus)
            }
        case "type":
            guard [kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole].contains(entry.role),
                  let text = request["text"] as? String,
                  attribute(element, kAXFocusedAttribute) as? Bool == true,
                  try target(bundle) == focus else { throw focusError }
            status = AXUIElementSetAttributeValue(element, kAXValueAttribute as CFString, text as CFString)
        case "scroll":
            guard let amount = request["dy"] as? NSNumber, amount.doubleValue.isFinite,
                  let area = position.frame else { throw focusError }
            // Several items are parts of the content. Their heights do not
            // give the height of all of it.
            let contents = attribute(element, kAXContentsAttribute) as? [AXUIElement] ?? []
            if let scrollbar = linked(attribute(element, kAXVerticalScrollBarAttribute)),
               let value = attribute(scrollbar, kAXValueAttribute) as? NSNumber,
               contents.count == 1, let height = try? frame(of: contents[0]).height,
               let next = Self.scrolled(value.doubleValue, by: amount.doubleValue, content: height, visible: area.height) {
                guard active(), try target(bundle) == focus else { throw focusError }
                status = AXUIElementSetAttributeValue(scrollbar, kAXValueAttribute as CFString, NSNumber(value: next))
            } else {
                // Without the height of the content, a wheel event still
                // scrolls by the requested distance.
                let bounds = try frame(of: focus.window)
                let center = CGPoint(x: area.midX, y: area.midY)
                guard bounds.contains(center), active(), try target(bundle) == focus else { throw focusError }
                try HelixMacEvents(pid: focus.pid, windowID: nil).scroll(center, in: bounds, request: request)
                return ["ok": true, "posted": true]
            }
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

    /// Get the window and bounds together, including for the two hit checks
    /// in inspect. AXPress still works for controls without reported bounds.
    private func placement(of element: AXUIElement) -> (window: AXUIElement?, frame: CGRect?) {
        guard let fields = attributes(element, Self.placementKeys, allowSingleReads: true) else { return (nil, nil) }
        return (linked(fields[2]), frame(fields[0], fields[1]))
    }

    private func frame(of window: AXUIElement) throws -> CGRect {
        guard let fields = attributes(window, Self.frameKeys, allowSingleReads: true),
              let result = frame(fields[0], fields[1]) else { throw focusError }
        return result
    }

    private func frame(_ origin: CFTypeRef, _ dimensions: CFTypeRef) -> CGRect? {
        var point = CGPoint.zero, size = CGSize.zero
        guard CFGetTypeID(origin) == AXValueGetTypeID(), CFGetTypeID(dimensions) == AXValueGetTypeID(),
              AXValueGetValue(origin as! AXValue, .cgPoint, &point),
              AXValueGetValue(dimensions as! AXValue, .cgSize, &size) else { return nil }
        return CGRect(origin: point, size: size)
    }

    private func snapshot(_ bundle: String, request: [String: Any], active: () -> Bool) async throws -> [String: Any] {
        guard active() else { throw CancellationError() }
        guard let target = frontWindow(bundle) else {
            if Self.foregroundPID(bundle) == nil { throw inactiveApp }
            throw HelixBrowserError("The app has no visible window to capture.")
        }
        let rect = try HelixBrowserSafety.crop(for: request, bounds: CGRect(origin: .zero, size: target.frame.size))
        func current() -> Bool { active() && frontWindow(bundle) == target }
        var shot = try await captureImage(target, rect, current)
        // WindowServer can list a new window before ScreenCaptureKit does.
        // Retry only a missing listing, never a capture failure or a new target.
        if shot == nil, current() {
            try await Task.sleep(for: .milliseconds(50))
            guard current() else { throw focusError }
            shot = try await captureImage(target, rect, current)
        }
        guard let image = shot else {
            throw HelixBrowserError("The foreground window is unavailable. Check status and request another snapshot.")
        }
        guard active() else { throw CancellationError() }
        let token = request["compare"] as? String
        let frame = token == nil ? nil : await Comparison.make(image, window: target, area: rect)
        guard active() else { throw CancellationError() }
        var result: [String: Any]
        if let frame, let comparison, token == comparison.id, comparison.frame == frame {
            result = ["ok": true, "unchanged": true, "snapshot_id": comparison.id]
        } else {
            result = try await HelixBrowserSafety.png(image, rect: rect)
        }
        guard current() else { throw focusError }
        if let frame, result["snapshot_id"] == nil {
            let id = UUID().uuidString
            comparison = (id, frame)
            result["snapshot_id"] = id
        }
        observed = nil
        captured = target
        result["window_width"] = target.frame.width
        result["window_height"] = target.frame.height
        return result
    }

    private static func capture(_ target: ScreenWindow, rect: CGRect, access: HelixMacAccess,
                                active: @MainActor () -> Bool) async throws -> CGImage? {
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
        guard active() else { throw HelixBrowserError("The foreground window changed. Request another snapshot.") }
        guard let window = content.windows.first(where: {
            $0.windowID == target.id && $0.owningApplication?.processID == target.pid
        }) else { return nil }
        let config = SCStreamConfiguration()
        config.ignoreShadowsSingleWindow = true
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
