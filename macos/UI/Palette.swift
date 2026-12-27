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
struct HelixRGB: Equatable, Sendable {
    private let red, green, blue: Double
    let alpha: CGFloat

    init(hex: Int, alpha: CGFloat = 1) {
        red = Double((hex >> 16) & 255) / 255
        green = Double((hex >> 8) & 255) / 255
        blue = Double(hex & 255) / 255
        self.alpha = alpha
    }

    var color: NSColor { HelixTone.srgb(hex, alpha: alpha) }

    init(_ color: Color) {
        let value = NSColor(color).usingColorSpace(.sRGB) ?? HelixTone.srgb(0)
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

    private static func contrast(_ a: Double, _ b: Double) -> Double {
        (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    func contrast(on background: Self) -> Double {
        Self.contrast(over(background).luminance, background.luminance)
    }

    /// Find the nearest tint or shade that works on the whole palette.
    /// Check quantized channels so rounding to sRGB cannot undo a pass.
    func legible(on surfaces: [Self], increased: Bool) -> Self {
        let backgrounds = surfaces.map(\.luminance)
        let target = increased ? 7.0 : 4.5
        var best = self, score = 0.0
        for step in 0...255 {
            let weight = Double(step) / 255
            for end in [0.0, 1.0] {
                func channel(_ value: Double) -> Double {
                    ((value + (end - value) * weight) * 255).rounded() / 255
                }
                let color = Self(channel(red), channel(green), channel(blue))
                let a = color.luminance
                let minimum = backgrounds.reduce(21.0) { min($0, Self.contrast(a, $1)) }
                if minimum >= target { return color }
                if minimum > score { best = color; score = minimum }
            }
        }
        // A custom theme may mix light and dark backgrounds that cannot
        // share a 4.5:1 foreground. Preserve the best attainable contrast.
        return best
    }

    var contrastingInk: Int {
        let value = luminance
        return Self.contrast(value, 0) >= Self.contrast(value, 1) ? 0x000000 : 0xFFFFFF
    }
}

/// The same compact identifier is used in defaults and by the service.
enum HelixAccent: RawRepresentable, Hashable {
    case theme, system, preset(Preset), custom(Int)

    enum Preset: String, CaseIterable {
        case blue, purple, pink, red, orange, yellow, green, teal

        var color: Color { tone.color }

        var tone: HelixTone {
            switch self {
            case .blue:   HelixTone(0x1063CB, 0x78B7FF, contrast: 0xADD4FF, lightContrast: 0x003D91)
            case .purple: HelixTone(0x7540C5, 0xC09BFF, contrast: 0xDEC9FF, lightContrast: 0x512396)
            case .pink:   HelixTone(0xBC246F, 0xFF8DC8, contrast: 0xFFC4E1, lightContrast: 0x88104F)
            case .red:    HelixTone(0xC12F37, 0xFF8C87, contrast: 0xFFBDBA, lightContrast: 0x8F141B)
            case .orange: HelixTone(0xAB4800, 0xFFA768, contrast: 0xFFD0A9, lightContrast: 0x7F3000)
            case .yellow: HelixTone(0x886600, 0xFCD456, contrast: 0xFFEA97, lightContrast: 0x5D4400)
            case .green:  HelixTone(0x18733D, 0x6CDE91, contrast: 0xA8F4BE, lightContrast: 0x005027)
            case .teal:   HelixTone(0x007371, 0x5AD8CF, contrast: 0xA2F4EB, lightContrast: 0x00514F)
            }
        }
    }

    init?(rawValue: String) {
        if rawValue == "theme" { self = .theme }
        else if rawValue == "system" { self = .system }
        else if let preset = Preset(rawValue: rawValue) { self = .preset(preset) }
        else if let hex = HelixTone.hex(rawValue) { self = .custom(hex) }
        else { return nil }
    }

    var rawValue: String {
        switch self {
        case .theme: "theme"
        case .system: "system"
        case .preset(let preset): preset.rawValue
        case .custom(let hex): String(format: "#%06X", hex)
        }
    }

    func sample(_ mode: NSAppearance.Name) -> HelixRGB? {
        switch self {
        case .theme: return nil
        case .preset(let preset): return preset.tone.sample(mode)
        case .custom(let hex): return HelixRGB(hex: hex)
        case .system:
            let dark = mode == .darkAqua || mode == .accessibilityHighContrastDarkAqua
            let appearance = NSAppearance(named: mode) ?? NSAppearance(named: dark ? .darkAqua : .aqua)
            let accent = Color(nsColor: .controlAccentColor)
            var value = HelixRGB(accent)
            appearance?.performAsCurrentDrawingAppearance { value = HelixRGB(accent) }
            return value
        }
    }

    var color: Color? {
        switch self {
        case .theme: nil
        case .system: Color(nsColor: .controlAccentColor)
        case .preset(let preset): preset.color
        case .custom(let hex): Color(nsColor: HelixTone.srgb(hex))
        }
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
    static var helixSidebarMint: Color { HelixStyle.current.colors.sidebarAccent ?? .helixMint }
    static var helixSidebarAccentText: Color { HelixStyle.current.colors.sidebarAccent ?? .helixAccentText }
    static var helixSurfaceMint: Color { HelixStyle.current.colors.surfaceAccent ?? .helixMint }
    static var helixSurfaceAccentText: Color { HelixStyle.current.colors.surfaceAccent ?? .helixAccentText }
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
