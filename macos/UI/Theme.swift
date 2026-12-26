import AppKit
import SwiftUI

/// A theme is one value: colors, faces, shapes, strokes, texture and a few
/// effects. Views read it through the `Color.helix…` tokens, `HelixShape` and
/// the type environment, and never test which theme is chosen. `instrument`
/// is the default look: change its values to change the default.
struct HelixStyle: Identifiable, Equatable {
    enum Modes { case both, light, dark }
    enum Corner { case round, painted, cut }
    enum Texture { case none, grain, scanlines, grid, halftone, dots, fiber, fineGrain }
    /// What marks the composer and code blocks.
    enum Mark { case none, stripe, ticks, brackets, doubleRule, bar }
    /// Paint or light laid over the canvas, away from text.
    enum Decor { case none, swatches, glow, vignette }

    var id: String
    var name: String
    var modes = Modes.both
    var colors: HelixColors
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

    init(id: String, name: String, colors: HelixColors) {
        self.id = id
        self.name = name
        self.colors = colors
        twist = [colors.mint, colors.azure, colors.iris]
    }

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.id == rhs.id }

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
        // Color says who is working: Astra is mint, each agent takes the next hue.
        let mint = t(0x007B63, 0x4FE0BF)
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
            mint: mint, azure: t(0x1E6ACD, 0x6DB3FF), iris: iris, rose: t(0xBB3980, 0xFF8FC6),
            moss: t(0x4E7811, 0xB6D968), machine: t(0x6D727C, 0x9A9EAA),
            bad: t(0xC23A32, 0xFF837A), amber: t(0x855600, 0xF2B632), accentText: t(0x006B56, 0x6CE8CB),
            toggle: t(0x6F63F0, 0x6F63F0),
            syntaxString: ink2(0x187143, 0xADDCA4), syntaxLiteral: ink2(0x924111, 0xF7B786),
            syntaxKeyword: ink2(0x7840A3, 0xD6AFF6), syntaxName: ink2(0x135D9C, 0x8CCAF8),
            syntaxRemoved: ink2(0xAA2B38, 0xFF9A9F))
    }()
}

extension HelixStyle {
    static let instrument = HelixStyle(id: "instrument", name: "Instrument", colors: .instrument)

    /// Opaque matte paint on cold-press paper.
    static let gouache: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF4ECDC, side: 0xC9D7C3, surface: 0xFBF6EA, well: 0xEADFC8,
            ink: 0x2A2320, output: 0x433A33, muted: 0x544940, line: 0xC9BB9D, frame: 0xC9BB9D, hover: 0xBCCBB7,
            row: 0x2F4A9C, rowInk: 0xFDF7E8, bubble: 0xF0C9B4, send: 0xA83D2A, sendInk: 0xFDF7E8,
            mint: 0x0D5747, azure: 0x2F4A9C, iris: 0x6B3F8F, rose: 0x902238, moss: 0x40520C,
            bad: 0x9E2A1E, amber: 0x7A4A00)
        let dark = HelixSwatch(
            canvas: 0x1D1B22, side: 0x262A3D, surface: 0x2A2730, well: 0x15141A,
            ink: 0xF1E7D3, output: 0xD3C8B3, muted: 0xB0A590, line: 0x423E4D, frame: 0x4D4859, hover: 0x30354C,
            row: 0xE9C46A, rowInk: 0x1D1B22, bubble: 0x5B3A4A, send: 0xE9C46A, sendInk: 0x1D1B22,
            mint: 0x6FD3B0, azure: 0x8FB1FF, iris: 0xC3A3EE, rose: 0xFF9AA8, moss: 0xB9D36A,
            bad: 0xFF8A75, amber: 0xF0B44C)
        var style = HelixStyle(id: "gouache", name: "Gouache", colors: HelixColors(light: light, dark: dark))
        style.textFace = "PT Serif"
        style.headFace = "Iowan Old Style"
        style.corner = .painted
        style.frame = 0
        style.strand = 2.4
        style.twist = [style.colors.mint, style.colors.amber, style.colors.rose]
        style.texture = .grain
        style.decor = .swatches
        style.lift = HelixLift(color: HelixTone.tone(0x5A4628, 0x000000, 0.26, 0.4), x: 4, y: 5)
        style.underline = true
        style.inks = true
        return style
    }()

    /// Cut corners and two neon channels. Dark only.
    static let cyberpunk: HelixStyle = {
        let night = HelixSwatch(
            canvas: 0x090A12, side: 0x10121F, surface: 0x121422, well: 0x05060B,
            ink: 0xEAF6FF, output: 0xB8C4DD, muted: 0x8E9ABB, line: 0x26304F, frame: 0x2B8CA8, hover: 0x171B2E,
            row: 0xF7E93D, rowInk: 0x090A12, bubble: 0x2A1030, send: 0xF7E93D, sendInk: 0x090A12,
            mint: 0x3CF5C4, azure: 0x38C6FF, iris: 0xB58CFF, rose: 0xFF4D9D, moss: 0xC4F53C,
            bad: 0xFF5C6C, amber: 0xFFB020)
        var style = HelixStyle(id: "cyberpunk", name: "Cyberpunk", colors: HelixColors(light: night, dark: night))
        style.modes = .dark
        style.headFace = "DIN Condensed"
        style.headScale = 1.2
        style.monoFace = "Menlo"
        style.capitals = true
        style.corner = .cut
        style.strand = 1.8
        style.twist = [style.colors.azure, style.colors.iris, style.colors.rose]
        style.glow = true
        style.texture = .scanlines
        style.decor = .glow
        style.mark = .stripe
        style.echo = [HelixEcho(color: Color(nsColor: HelixTone.srgb(0xFF4D9D, alpha: 0.6)), x: -1.5, y: 0),
                      HelixEcho(color: Color(nsColor: HelixTone.srgb(0x2BD9F0, alpha: 0.7)), x: 2, y: 0)]
        style.inks = true
        return style
    }()

    /// A drafting sheet: grid, dashed lines, square corners.
    static let blueprint: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF3F7FB, side: 0xE7EFF8, surface: 0xFBFDFF, well: 0xE9F0F9,
            ink: 0x0F3461, output: 0x294A73, muted: 0x4A6489, line: 0xA9BFDC, frame: 0x6E8DB8, hover: 0xDBE7F5,
            row: 0x12427C, rowInk: 0xF3F7FB, bubble: 0xDFE9F6, send: 0x12427C, sendInk: 0xF3F7FB,
            mint: 0x00665A, azure: 0x1257A8, iris: 0x4F3FB0, rose: 0x9C2866, moss: 0x42630C,
            bad: 0xAE2A24, amber: 0x7A4F00)
        let dark = HelixSwatch(
            canvas: 0x10335C, side: 0x0D2B4F, surface: 0x123A67, well: 0x0B2747,
            ink: 0xEEF6FF, output: 0xCFE0F5, muted: 0xA9C2E0, line: 0x3A618F, frame: 0x7397C2, hover: 0x153D6B,
            row: 0xDCECFF, rowInk: 0x0D2B4F, bubble: 0x1A4474, send: 0xEEF6FF, sendInk: 0x10335C,
            mint: 0x66F0D0, azure: 0x8FD0FF, iris: 0xC6BBFF, rose: 0xFFB0D3, moss: 0xD2EE85,
            bad: 0xFFA59C, amber: 0xFFC65C)
        var style = HelixStyle(id: "blueprint", name: "Blueprint", colors: HelixColors(light: light, dark: dark))
        style.textFace = "DIN Alternate"
        style.headFace = "DIN Alternate"
        style.monoFace = "Menlo"
        style.capitals = true
        style.radius = 0.15
        style.strand = 1.2
        style.strandDash = [4, 2]
        style.texture = .grid
        style.mark = .ticks
        style.inks = true
        return style
    }()

    /// Two inks on newsprint. Light only.
    static let zine: HelixStyle = {
        let paper = HelixSwatch(
            canvas: 0xF7F4EA, side: 0xFFE4EF, surface: 0xFFFDF6, well: 0xEBE8DC,
            ink: 0x17216B, output: 0x2C367C, muted: 0x49528C, line: 0xC3C4DA, frame: 0x17216B, hover: 0xFFD3E6,
            row: 0x17216B, rowInk: 0xFFFDF6, bubble: 0xFFCBE1, send: 0x17216B, sendInk: 0xFFFDF6,
            mint: 0x006358, azure: 0x1B4FD1, iris: 0x6D32B5, rose: 0xB01858, moss: 0x466000,
            bad: 0xB3231C, amber: 0x7F4F00)
        var style = HelixStyle(id: "zine", name: "Zine", colors: HelixColors(light: paper, dark: paper))
        style.modes = .light
        style.textFace = "Avenir Next"
        style.headFace = "Superclarendon"
        style.radius = 0.45
        style.frame = 2
        style.strand = 2.2
        style.twist = [style.colors.azure, style.colors.iris, style.colors.rose]
        style.texture = .halftone
        style.lift = HelixLift(color: Color(nsColor: HelixTone.srgb(0xFF5AA5)), x: 4, y: 4)
        style.echo = [HelixEcho(color: Color(nsColor: HelixTone.srgb(0xFF5AA5)), x: 2, y: 2)]
        style.inks = true
        return style
    }()

    /// An edited page: serif, hairlines, a slow strand.
    static let ledger: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF7F5EF, side: 0xF3F1EA, surface: 0xFBFAF6, well: 0xEEEBE2,
            ink: 0x181711, output: 0x3F3D35, muted: 0x5E5A50, line: 0xD6D1C4, frame: 0xB9B3A2, hover: 0xEBE8DF,
            row: 0xE0DCCD, rowInk: 0x181711, bubble: 0xEEEBE2, send: 0x181711, sendInk: 0xF7F5EF,
            mint: 0x14604A, azure: 0x2B4FAE, iris: 0x5C479C, rose: 0x8E2F58, moss: 0x4E5A16,
            bad: 0xA5281A, amber: 0x764C00)
        let dark = HelixSwatch(
            canvas: 0x141412, side: 0x171715, surface: 0x1B1B18, well: 0x1E1E1A,
            ink: 0xECE8DD, output: 0xC6C2B6, muted: 0xA29E93, line: 0x31302A, frame: 0x4C4A42, hover: 0x21211D,
            row: 0x302F28, rowInk: 0xECE8DD, bubble: 0x22221D, send: 0xECE8DD, sendInk: 0x141412,
            mint: 0x7CCFB2, azure: 0x9DB8F5, iris: 0xC9A8EE, rose: 0xEEA0BF, moss: 0xBCCD7E,
            bad: 0xFF8D7C, amber: 0xE8B65A)
        var style = HelixStyle(id: "ledger", name: "Ledger", colors: HelixColors(light: light, dark: dark))
        style.textFace = "Iowan Old Style"
        style.headFace = "Iowan Old Style"
        style.monoFace = "PT Mono"
        style.radius = 0.15
        style.strand = 1
        style.turn = 6
        style.inks = true
        return style
    }()

    static let all = [instrument, gouache, cyberpunk, blueprint, zine, ledger]
    static func named(_ id: String?) -> HelixStyle { all.first { $0.id == id } ?? instrument }
}
