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
        let model: HelixObject = [
            "slug": "gpt-6.3-astra", "display_name": "GPT-6.3 Astra",
            "effort_levels": levels, "default_effort": "high"
        ]
        func sizes(_ effort: String) -> [NSSize] {
            let label = HelixEffortLabel(model: model.string("display_name"), effort: effort, presented: true)
            let picker = HelixEffortPicker(model: model, models: [model], selection: .constant(effort)) { _ in }
            return [NSHostingView(rootView: label).fittingSize, NSHostingView(rootView: picker).fittingSize]
        }
        let initial = sizes("")
        for effort in levels + ["persistent"] {
            precondition(sizes(effort) == initial, "Changing effort to \(effort) moved the popover or its track")
        }
    }
}
