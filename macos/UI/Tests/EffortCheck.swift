import AppKit
import SwiftUI

/// The popover hangs from a fixed strip at the button's trailing edge, and a
/// change of its own size moves the track under the pointer. The button itself
/// is as wide as its text. Measure both without opening a window.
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
            let label = HelixEffortLabel(model: model.string("display_name"), effort: effort, levels: levels, presented: true)
            let picker = HelixEffortPicker(model: model, models: [model], selection: .constant(effort)) { _ in }
            return [NSHostingView(rootView: label).fittingSize, NSHostingView(rootView: picker).fittingSize]
        }
        // Rows follow the catalog, and a speed never resizes the popover.
        func height(_ tiers: [String], persistent: Bool? = nil, speed: String = "") -> CGFloat {
            var offered = model
            offered["speed_tiers"] = tiers.map { ["id": $0, "name": $0.capitalized, "note": ""] as HelixObject }
            offered["persistent_available"] = persistent
            let picker = HelixEffortPicker(model: offered, models: [offered], selection: .constant("low"), speed: .constant(speed)) { _ in }
            return NSHostingView(rootView: picker).fittingSize.height
        }
        let bare = height([], persistent: false), one = height(["fast"], persistent: false)
        precondition(bare < one && one < height(["fast", "ultrafast"], persistent: false), "A speed row is missing")
        precondition(bare < height([]), "A model without Persistent keeps its row")
        precondition(height(["fast", "ultrafast"]) == height(["fast", "ultrafast"], speed: "ultrafast"), "A speed moved the track")
        let initial = sizes("low")
        for effort in levels + ["persistent"] {
            let size = sizes(effort)
            precondition(size[1] == initial[1], "Changing effort to \(effort) moved the track")
            precondition(size[0].height == initial[0].height && size[0].width >= HelixEffortLabel.anchorWidth,
                         "The \(effort) button is too small for the popover's anchor")
        }
        precondition(sizes("persistent")[0].width > initial[0].width + 20, "The button keeps room for a longer effort")
    }
}
