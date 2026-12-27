#if HELIX_UI_TESTING
import AppKit

/// Ask the system about the fixture's own window. SwiftUI creates many of
/// these elements only when queried through the accessibility API.
struct HelixAccessibilityProbe: Sendable {
    var labels: [String] = []
    var controls: [[String: String]] = []

    static func read(in title: String, controls: Bool) async -> Self {
        await withCheckedContinuation { done in
            // macOS 27 can answer in process on the calling thread. SwiftUI
            // needs the main queue there. Older systems dispatch to it themselves.
            let queue: DispatchQueue
            if #available(macOS 27, *) { queue = .main } else { queue = .global() }
            queue.async {
                func read(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
                    var value: CFTypeRef?
                    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
                }
                var result = Self()
                func visit(_ element: AXUIElement, depth: Int) {
                    guard depth < 24 else { return }
                    let label = read(element, kAXDescriptionAttribute) as? String ?? ""
                    if !label.isEmpty { result.labels.append(label) }
                    if controls, let identifier = read(element, kAXIdentifierAttribute) as? String,
                       identifier.hasPrefix("helix.") {
                        var entry = ["id": identifier, "label": label]
                        for (key, name) in [("role", kAXRoleAttribute), ("title", kAXTitleAttribute),
                                            ("value", kAXValueAttribute), ("help", kAXHelpAttribute),
                                            ("selected", kAXSelectedAttribute), ("focused", kAXFocusedAttribute),
                                            ("enabled", kAXEnabledAttribute)] {
                            if let value = read(element, name) {
                                if let text = value as? String { entry[key] = text }
                                if let number = value as? NSNumber { entry[key] = number.stringValue }
                            }
                        }
                        result.controls.append(entry)
                    }
                    for child in read(element, kAXChildrenAttribute) as? [AXUIElement] ?? [] {
                        visit(child, depth: depth + 1)
                    }
                }
                let windows = read(AXUIElementCreateApplication(getpid()), kAXWindowsAttribute) as? [AXUIElement] ?? []
                for window in windows where read(window, kAXTitleAttribute) as? String == title {
                    visit(window, depth: 0)
                }
                done.resume(returning: result)
            }
        }
    }
}
#endif
