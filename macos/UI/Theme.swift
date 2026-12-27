import AppKit
import SwiftUI

/// A theme is one value: colors, faces, shapes, strokes, texture and a few
/// effects. Views read it through the `Color.helix…` tokens, `HelixShape` and
/// the type environment, and never test which theme is chosen. `instrument`
/// is the default look: change its values to change the default.
struct HelixStyle: Identifiable, Equatable {
    enum Modes: String { case both, light, dark }
    enum Corner: String { case round, painted, cut }
    enum Texture: String { case none, grain, scanlines, grid, halftone, dots, fiber, fineGrain }
    /// What marks the composer and code blocks.
    enum Mark: String { case none, stripe, ticks, brackets, doubleRule, bar }
    /// Paint or light laid over the canvas, away from text.
    enum Decor: String { case none, swatches, glow, vignette }

    var id: String
    var name: String
    /// Preferences use the stable ID. A file edit also invalidates native views
    /// and text layout caches, even if its ID hasn't changed.
    private(set) var revision: String?
    var renderID: String { revision ?? id }
    var modes = Modes.both
    var colors: HelixColors
    /// Display names for section colors whose saved keys predate this palette.
    var sectionColorNames: [String: String] = [:]
    /// Faces that macOS ships. `nil` means Inter, or the system font.
    var textFace: String?
    var headFace: String?
    var monoFace: String?
    /// Titles and section names in capitals.
    var capitals = false
    /// Condensed heading faces need more points for the same presence.
    var headScale: CGFloat = 1
    var corner = Corner.round
    /// Every corner radius in the app is multiplied by this.
    var radius: CGFloat = 1
    /// Width of the frame around panes, the composer and the shelf.
    var frame: CGFloat = 1
    var strand: CGFloat = 1.5
    var strandDash: [CGFloat] = []
    /// Colors along the effort control, from the least to the most.
    var twist: [Color]
    /// Seconds for one turn of the working strand.
    var turn: Double = 2
    var glow = false
    var texture = Texture.none
    var decor = Decor.none
    var mark = Mark.none
    /// Hard shadow under the composer. The default keeps its soft one.
    var lift: HelixLift?
    /// Copies of the title behind it: a print offset, a split channel.
    var echo: [HelixEcho] = []
    var underline = false
    /// System secondary text follows the theme.
    var inks = false

    init(id: String, name: String, colors: HelixColors, revision: String? = nil) {
        self.revision = revision
        self.id = id
        self.name = name
        self.colors = colors
        twist = [colors.mint, colors.azure, colors.iris]
    }

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.id == rhs.id && lhs.revision == rhs.revision }

    /// The appearance a one-mode theme forces, whatever the stored choice is.
    var forced: NSAppearance.Name? {
        switch modes {
        case .both: nil
        case .light: .aqua
        case .dark: .darkAqua
        }
    }

    var modeNote: String {
        switch modes {
        case .both: ""
        case .light: "light only"
        case .dark: "dark only"
        }
    }

    /// Read while SwiftUI builds views. Changed only by `HelixAppearance`.
    nonisolated(unsafe) static var current = instrument
}

struct HelixLift: Equatable {
    let color: Color
    let x: CGFloat
    let y: CGFloat
}

struct HelixEcho: Equatable {
    let color: Color
    let x: CGFloat
    let y: CGFloat
}

/// The semantic colors of one theme, each already aware of light, dark and
/// Increase Contrast.
struct HelixColors {
    var canvas, sidebar, surface, popover, well: Color
    var ink, output, muted, faint: Color
    var line, frame, composerLine: Color
    var hover, press, selection, tint: Color
    var rowSelection, rowSelectionInk, rowSelectionMark, bubble, send, sendInk, knob: Color
    var mint, azure, iris, rose, moss, machine: Color
    var bad, amber, accentText, toggle: Color
    var syntaxString, syntaxLiteral, syntaxKeyword, syntaxName, syntaxRemoved: Color
}

/// Explicit sRGB with standard 1.0 headroom, so XDR displays never show
/// brightness seams between SwiftUI layers and AppKit backing views.
enum HelixTone {
    static func srgb(_ hex: Int, alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
                green: CGFloat((hex >> 8) & 255) / 255,
                blue: CGFloat(hex & 255) / 255, alpha: alpha)
    }

    static func tone(_ light: Int, _ dark: Int, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1,
                     contrast: Int? = nil, lightContrast: Int? = nil) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.accessibilityHighContrastDarkAqua, .accessibilityHighContrastAqua,
                                                    .darkAqua, .aqua])
            switch match {
            case .accessibilityHighContrastAqua:
                if let lightContrast { return srgb(lightContrast) }
                fallthrough
            case .aqua: return srgb(light, alpha: lightAlpha)
            case .accessibilityHighContrastDarkAqua:
                if let contrast { return srgb(contrast) }
                fallthrough
            default: return srgb(dark, alpha: darkAlpha)
            }
        })
    }
}

/// Syntax colors can be tuned for the code well independently of agent colors.
struct HelixSyntaxPalette {
    var string, literal, keyword, name, removed: Int
}

/// One mode of a custom theme.
struct HelixSwatch {
    var canvas, side, surface, well: Int
    var ink, output, muted, line, frame, hover: Int
    var row, rowInk, bubble, send, sendInk: Int
    var mint, azure, iris, rose, moss: Int
    var bad, amber: Int
    var syntax: HelixSyntaxPalette?

    var code: HelixSyntaxPalette {
        syntax ?? HelixSyntaxPalette(string: moss, literal: amber, keyword: iris, name: azure, removed: bad)
    }
}

extension HelixColors {
    /// A theme with one mode passes the same swatch twice. Increase Contrast
    /// pushes secondary text and lines toward the ink.
    init(light l: HelixSwatch, dark d: HelixSwatch) {
        func c(_ key: KeyPath<HelixSwatch, Int>) -> Color { HelixTone.tone(l[keyPath: key], d[keyPath: key]) }
        func raised(_ key: KeyPath<HelixSwatch, Int>, to target: KeyPath<HelixSwatch, Int>) -> Color {
            HelixTone.tone(l[keyPath: key], d[keyPath: key],
                           contrast: d[keyPath: target], lightContrast: l[keyPath: target])
        }
        func wash(_ alphaLight: CGFloat, _ alphaDark: CGFloat) -> Color {
            HelixTone.tone(l.ink, d.ink, alphaLight, alphaDark)
        }
        canvas = c(\.canvas); sidebar = c(\.side); surface = c(\.surface); popover = c(\.surface); well = c(\.well)
        ink = c(\.ink); output = raised(\.output, to: \.ink); muted = raised(\.muted, to: \.output)
        faint = raised(\.line, to: \.muted)
        line = raised(\.line, to: \.muted); frame = raised(\.frame, to: \.muted)
        composerLine = raised(\.frame, to: \.output)
        hover = c(\.hover); press = wash(0.12, 0.14); selection = wash(0.1, 0.12); tint = wash(0.06, 0.07)
        rowSelection = c(\.row); rowSelectionInk = c(\.rowInk); rowSelectionMark = c(\.rowInk); bubble = c(\.bubble)
        send = c(\.send); sendInk = c(\.sendInk); knob = c(\.surface)
        mint = c(\.mint); azure = c(\.azure); iris = c(\.iris); rose = c(\.rose); moss = c(\.moss)
        machine = c(\.muted); bad = c(\.bad); amber = c(\.amber); accentText = c(\.mint); toggle = c(\.azure)
        let day = l.code, night = d.code
        syntaxString = HelixTone.tone(day.string, night.string)
        syntaxLiteral = HelixTone.tone(day.literal, night.literal)
        syntaxKeyword = HelixTone.tone(day.keyword, night.keyword)
        syntaxName = HelixTone.tone(day.name, night.name)
        syntaxRemoved = HelixTone.tone(day.removed, night.removed)
    }

    static let instrument: HelixColors = {
        let tone = HelixTone.tone
        func t(_ light: Int, _ dark: Int, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1,
               contrast: Int? = nil) -> Color {
            tone(light, dark, lightAlpha, darkAlpha, contrast, nil)
        }
        // Surfaces: one cool neutral ramp.
        let canvas = t(0xFFFFFF, 0x131417), sidebar = t(0xF5F6F8, 0x1B1D21), surface = t(0xFFFFFF, 0x212328)
        // Text has three roles. Faint is for marks and never carries words.
        let ink = t(0x17191D, 0xEEEFF2, contrast: 0xFFFFFF)
        let output = t(0x4A4E57, 0xB4B7BF, contrast: 0xE2E4E9)
        let muted = t(0x656A74, 0x9195A0, contrast: 0xC4C7D0)
        // Hover must stay weaker than a selection.
        let line = t(0x141A28, 0xFFFFFF, 0.08, 0.07, contrast: 0x6B6F79)
        let selection = t(0x141A28, 0xFFFFFF, 0.085, 0.11)
        let tint = t(0x141A28, 0xFFFFFF, 0.05, 0.06)
        let skyBlue = t(0x00749B, 0x54D4FF)
        let cobalt = t(0x275DE1, 0x639BFF)
        let iris = t(0x6552DC, 0xAA9DFF)
        func ink2(_ light: Int, _ dark: Int) -> Color { t(light, dark) }
        return HelixColors(
            canvas: canvas, sidebar: sidebar, surface: surface, popover: t(0xFDFDFE, 0x25272D),
            well: t(0xEEF0F3, 0x0E0F11),
            ink: ink, output: output, muted: muted, faint: t(0xA3A8B1, 0x5D616B, contrast: 0x9195A0),
            line: line, frame: line, composerLine: t(0x141A28, 0xFFFFFF, 0.14, 0.12, contrast: 0x8A8E98),
            hover: t(0x141A28, 0xFFFFFF, 0.04, 0.045), press: t(0x141A28, 0xFFFFFF, 0.08, 0.09),
            selection: selection, tint: tint,
            rowSelection: selection, rowSelectionInk: ink, rowSelectionMark: t(0x60656E, 0x9B9FA9, contrast: 0xC4C7D0),
            bubble: tint, send: ink, sendInk: canvas,
            knob: t(0xFFFFFF, 0xFFFFFF),
            mint: skyBlue, azure: cobalt, iris: iris, rose: t(0xBB3980, 0xFF8FC6),
            moss: t(0x4E7811, 0xB6D968), machine: t(0x6D727C, 0x9A9EAA),
            bad: t(0xC23A32, 0xFF837A), amber: t(0x855600, 0xF2B632), accentText: t(0x005F82, 0x80DFFF),
            toggle: t(0x6F63F0, 0x6F63F0),
            syntaxString: ink2(0x187143, 0xADDCA4), syntaxLiteral: ink2(0x924111, 0xF7B786),
            syntaxKeyword: ink2(0x7840A3, 0xD6AFF6), syntaxName: ink2(0x135D9C, 0x8CCAF8),
            syntaxRemoved: ink2(0xAA2B38, 0xFF9A9F))
    }()
}
