import AppKit
import SwiftUI

extension Color {
    // Keep every surface in explicit sRGB with standard 1.0 headroom so XDR displays
    // never show brightness seams between SwiftUI layers and AppKit backing views.
    private static func srgb(_ hex: Int, alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
                green: CGFloat((hex >> 8) & 255) / 255,
                blue: CGFloat(hex & 255) / 255, alpha: alpha)
    }

    private static func tone(_ light: Int, _ dark: Int, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1,
                             contrast: Int? = nil) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.accessibilityHighContrastDarkAqua, .darkAqua, .aqua])
            guard match != .aqua else { return srgb(light, alpha: lightAlpha) }
            if match == .accessibilityHighContrastDarkAqua, let contrast { return srgb(contrast) }
            return srgb(dark, alpha: darkAlpha)
        })
    }

    // Surfaces: one cool neutral ramp.
    static let helixCanvas = tone(0xFFFFFF, 0x131417)
    static let helixSidebar = tone(0xF5F6F8, 0x1B1D21)
    static let helixSurface = tone(0xFFFFFF, 0x212328)
    static let helixPopover = tone(0xFDFDFE, 0x25272D)
    static let helixWell = tone(0xEEF0F3, 0x0E0F11)
    static let helixComposer = helixSurface
    static let helixProjectStrip = helixSidebar

    // Text has three roles. Faint is for marks and never carries words.
    static let helixConversation = tone(0x17191D, 0xEEEFF2, contrast: 0xFFFFFF)
    static let helixOutput = tone(0x4A4E57, 0xB4B7BF, contrast: 0xE2E4E9)
    static let helixMuted = tone(0x656A74, 0x9195A0, contrast: 0xC4C7D0)
    static let helixFaint = tone(0xA3A8B1, 0x5D616B, contrast: 0x9195A0)
    static let helixControl = helixMuted
    static let helixPlaceholder = helixMuted
    static let helixChipText = helixOutput

    // Hover must stay weaker than a selection.
    static let helixLine = tone(0x141A28, 0xFFFFFF, 0.08, 0.07, contrast: 0x6B6F79)
    static let helixComposerLine = tone(0x141A28, 0xFFFFFF, 0.14, 0.12, contrast: 0x8A8E98)
    static let helixHover = tone(0x141A28, 0xFFFFFF, 0.04, 0.045)
    static let helixPress = tone(0x141A28, 0xFFFFFF, 0.08, 0.09)
    static let helixSelection = tone(0x141A28, 0xFFFFFF, 0.085, 0.11)
    static let helixTint = tone(0x141A28, 0xFFFFFF, 0.05, 0.06)
    static let helixPanel = helixTint
    static let helixPanelLine = helixLine
    static let helixGuide = helixLine
    static let helixChip = helixTint

    // Color says who is working: Astra is mint, each agent takes the next hue.
    static let helixMint = tone(0x00846A, 0x4FE0BF)
    static let helixAzure = tone(0x1F6FD6, 0x6DB3FF)
    static let helixIris = tone(0x6552DC, 0xAA9DFF)
    static let helixRose = tone(0xBF3A82, 0xFF8FC6)
    static let helixMoss = tone(0x527D12, 0xB6D968)
    static let helixMachine = tone(0x6D727C, 0x9A9EAA)

    // Meaning, always next to a shape or a word.
    static let helixBad = tone(0xC23A32, 0xFF837A)
    static let helixAmber = tone(0x855600, 0xF2B632)
    static let helixAccentText = tone(0x006B56, 0x6CE8CB)
    static let helixPersistent = helixIris
    static let helixSwitch = tone(0x6F63F0, 0x6F63F0)
}
