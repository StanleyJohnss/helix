import AppKit
import SwiftUI

extension HelixTone {
    static func hex(_ text: String) -> Int? {
        guard text.utf8.count == 7, text.first == "#", text.dropFirst().allSatisfy(\.isHexDigit) else { return nil }
        return Int(text.dropFirst(), radix: 16)
    }
}

/// Resolve in the current drawing appearance, including Increase Contrast.
/// Color wells can supply wide-gamut colors. Theme files use 8-bit sRGB.
struct HelixRGB {
    private let red, green, blue: Double
    let alpha: CGFloat

    init(_ color: Color) {
        let value = NSColor(color).usingColorSpace(.sRGB) ?? .black
        red = max(0, min(1, Double(value.redComponent)))
        green = max(0, min(1, Double(value.greenComponent)))
        blue = max(0, min(1, Double(value.blueComponent)))
        alpha = value.alphaComponent
    }

    private init(_ red: Double, _ green: Double, _ blue: Double) {
        self.red = red
        self.green = green
        self.blue = blue
        alpha = 1
    }

    var hex: Int {
        func byte(_ value: Double) -> Int { Int((value * 255).rounded()) }
        return byte(red) << 16 | byte(green) << 8 | byte(blue)
    }

    var text: String { String(format: "#%06X", hex) }

    func over(_ background: Self) -> Self {
        let a = Double(alpha)
        return Self(red * a + background.red * (1 - a),
                    green * a + background.green * (1 - a),
                    blue * a + background.blue * (1 - a))
    }

    var luminance: Double {
        func linear(_ value: Double) -> Double {
            value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    func contrast(on background: Self) -> Double {
        let a = over(background).luminance, b = background.luminance
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }
}

/// The app's color tokens, read from the chosen theme.
extension Color {
    static var helixCanvas: Color { HelixStyle.current.colors.canvas }
    static var helixSidebar: Color { HelixStyle.current.colors.sidebar }
    static var helixSurface: Color { HelixStyle.current.colors.surface }
    static var helixPopover: Color { HelixStyle.current.colors.popover }
    static var helixWell: Color { HelixStyle.current.colors.well }
    static var helixConversation: Color { HelixStyle.current.colors.ink }
    static var helixOutput: Color { HelixStyle.current.colors.output }
    static var helixMuted: Color { HelixStyle.current.colors.muted }
    static var helixFaint: Color { HelixStyle.current.colors.faint }
    static var helixLine: Color { HelixStyle.current.colors.line }
    static var helixFrame: Color { HelixStyle.current.colors.frame }
    static var helixComposerLine: Color { HelixStyle.current.colors.composerLine }
    static var helixHover: Color { HelixStyle.current.colors.hover }
    static var helixPress: Color { HelixStyle.current.colors.press }
    static var helixSelection: Color { HelixStyle.current.colors.selection }
    static var helixTint: Color { HelixStyle.current.colors.tint }
    static var helixRowSelection: Color { HelixStyle.current.colors.rowSelection }
    static var helixRowSelectionInk: Color { HelixStyle.current.colors.rowSelectionInk }
    static var helixRowSelectionMark: Color { HelixStyle.current.colors.rowSelectionMark }
    static var helixBubble: Color { HelixStyle.current.colors.bubble }
    static var helixSend: Color { HelixStyle.current.colors.send }
    static var helixSendInk: Color { HelixStyle.current.colors.sendInk }
    static var helixKnob: Color { HelixStyle.current.colors.knob }
    static var helixMint: Color { HelixStyle.current.colors.mint }
    static var helixAzure: Color { HelixStyle.current.colors.azure }
    static var helixIris: Color { HelixStyle.current.colors.iris }
    static var helixRose: Color { HelixStyle.current.colors.rose }
    static var helixMoss: Color { HelixStyle.current.colors.moss }
    static var helixMachine: Color { HelixStyle.current.colors.machine }
    static var helixBad: Color { HelixStyle.current.colors.bad }
    static var helixAmber: Color { HelixStyle.current.colors.amber }
    static var helixAccentText: Color { HelixStyle.current.colors.accentText }
    static var helixSwitch: Color { HelixStyle.current.colors.toggle }
    static var helixComposer: Color { helixSurface }
    static var helixProjectStrip: Color { helixSidebar }
    static var helixControl: Color { helixMuted }
    static var helixPlaceholder: Color { helixMuted }
    static var helixChipText: Color { helixOutput }
    static var helixPanel: Color { helixTint }
    static var helixPanelLine: Color { helixLine }
    static var helixGuide: Color { helixLine }
    static var helixChip: Color { helixTint }
    static var helixPersistent: Color { helixIris }
}
