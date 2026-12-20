import AppKit
import SwiftUI

/// The popover follows the center of its button. Changing its own height
/// also moves the track under the pointer. Measure both without opening a window.
@main @MainActor private struct EffortCheck {
    static func main() {
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.prohibited)
        let levels = ["low", "medium", "high", "xhigh", "max"]
        // A new account has no Persistent verdict until a request confirms it.
        let provider: HelixObject = [
            "account": "sample", "connected": true, "plan_enabled": true,
            "effort_levels": levels, "default_effort": "high"
        ]
        func sizes(_ effort: String) -> [NSSize] {
            let label = HelixEffortLabel(effort: effort, presented: true)
            let picker = HelixEffortPicker(provider: provider, selection: .constant(effort))
            return [NSHostingView(rootView: label).fittingSize, NSHostingView(rootView: picker).fittingSize]
        }
        let initial = sizes("")
        for effort in levels + ["persistent"] {
            precondition(sizes(effort) == initial, "Changing effort to \(effort) moved the popover or its track")
        }
    }
}
