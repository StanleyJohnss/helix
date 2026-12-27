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
            offered["slug"] = "gpt-6.2-astra"
            offered["display_name"] = "GPT-6.2 Astra"
            offered["speed_tiers"] = tiers.map { ["id": $0, "name": $0.capitalized, "note": ""] as HelixObject }
            offered["persistent_available"] = persistent
            let picker = HelixEffortPicker(model: offered, models: [offered], selection: .constant("low"), speed: .constant(speed)) { _ in }
            return NSHostingView(rootView: picker).fittingSize.height
        }
        let bare = height([], persistent: false), one = height(["fast"], persistent: false)
        precondition(bare < one && one < height(["fast", "ultrafast"], persistent: false), "A speed row is missing")
        precondition(bare < height([]), "A model without Persistent keeps its row")
        precondition(height(["fast", "ultrafast"]) == height(["fast", "ultrafast"], speed: "ultrafast"), "A speed moved the track")
        let speeds = HelixSpeed.offered(by: ["speed_tiers": [
            ["id": "ultrafast", "name": "Ultrafast"], ["id": "priority", "name": "Fast"]
        ]])
        precondition(speeds.map(\.ultrafast) == [true, false], "The two bolts must follow Ultrafast even when listed first")
        precondition(speeds[0].detail(model: "gpt-6.2-astra").contains("4.5×") &&
                     speeds[1].detail(model: "gpt-6.2-astra").contains("1.5×") &&
                     !speeds[1].detail(model: "gpt-6.3-astra").contains("1.5×"), "Speeds belong to one model and tier")
        let initial = sizes("low")
        for effort in levels + ["persistent"] {
            let size = sizes(effort)
            precondition(size[1] == initial[1], "Changing effort to \(effort) moved the track")
            precondition(size[0].height == initial[0].height && size[0].width >= HelixEffortLabel.anchorWidth,
                         "The \(effort) button is too small for the popover's anchor")
        }
        precondition(sizes("persistent")[0].width > initial[0].width + 20, "The button keeps room for a longer effort")
        // The minimum split leaves 176 pt for the model with both meters,
        // Attach, Stop, Send and its menu. Keep the names ahead of the twist.
        let narrow = NSSize(width: 176, height: 30)
        func fit(_ choices: [String]) -> NSSize {
            let label = HelixEffortLabel(model: model.string("display_name"), effort: "xhigh",
                                         levels: choices, presented: false, speed: speeds[0])
            return NSHostingController(rootView: label).sizeThatFits(in: narrow)
        }
        let plain = fit([])
        precondition(plain.width < narrow.width && fit(levels) == plain, "The twist displaced the model name, expected \(plain), got \(fit(levels))")
        winding()
    }

    /// A drag turns the strands, and the track must fall asleep after it.
    static func winding() {
        let motion = HelixWindingMotion()
        var now = Date(timeIntervalSinceReferenceDate: 0)
        func step(_ x: CGFloat, _ stop: String, held: Bool, still: Bool = false) -> HelixWinding {
            now += 1.0 / 60
            return motion.step(now, target: x, width: 258, stop: stop, held: held, turning: false, still: still)
        }
        precondition(step(0, "low", held: false).x == 0 && motion.settled, "The knob does not open at its stop")
        var coil = step(0, "low", held: true)
        for index in 1...20 { coil = step(CGFloat(index) * 10, index < 10 ? "low" : "high", held: true) }
        precondition(coil.x > 180 && coil.energy > 0.5 && coil.phase != 0 && coil.waves.count == 1, "A drag does not move the strands")
        var frames = 0
        while !motion.settled && frames < 300 { coil = step(129, "high", held: false); frames += 1 }
        precondition(motion.settled && coil.x == 129 && coil.waves.isEmpty, "The track never falls asleep")
        for index in 0...6 { coil = step(CGFloat(6 - index) * 40, "low", held: true) }
        var lowest: CGFloat = 0
        for _ in 0..<60 { coil = step(0, "low", held: false); lowest = min(lowest, coil.x) }
        precondition(lowest >= -4 && lowest < 0, "A flick throws the knob off the track")
        coil = step(20, "low", held: true, still: true)
        precondition(coil.x == 20 && coil.waves.isEmpty && coil.energy == 0 && motion.settled, "Reduce Motion still animates")
    }
}
