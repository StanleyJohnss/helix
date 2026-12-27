import AppKit
import CoreText
import SwiftUI

/// A theme is one value: colors, faces, shapes, strokes, texture and a few
/// effects. Views read it through the `Color.helix…` tokens, `HelixShape` and
/// the type environment, and never test which theme is chosen. `instrument`
/// is the default look: change its values to change the default.
struct HelixStyle: Identifiable, Equatable {
    enum Modes: String { case both, light, dark }
    enum Corner: String, CaseIterable { case round, painted, cut }
    enum Texture: String, CaseIterable { case none, grain, scanlines, grid, halftone, dots, fiber, fineGrain }
    /// What marks the composer and code blocks.
    enum Mark: String, CaseIterable { case none, stripe, ticks, brackets, doubleRule, bar }
    /// Paint or light laid over the canvas, away from text.
    enum Decor: String { case none, swatches, glow, vignette }

    var id: String
    var name: String
    /// Preferences use the stable ID. A file edit also invalidates native views
    /// and text layout caches, even if its ID hasn't changed.
    fileprivate(set) var revision: String?
    private var accentID = ""
    var renderID: String { (revision ?? id) + accentID }
    private(set) var overridesAccent = false
    /// Primary actions and decorative marks keep the theme's original pair
    /// even when the owner tints Send in the composer and Quick Entry.
    private var originalSend: (fill: Color, ink: Color)?
    var primary: (fill: Color, ink: Color) { originalSend ?? (colors.send, colors.sendInk) }
    var modes = Modes.both
    private(set) var palette: HelixColors
    var colors: HelixColors.Display { .init(palette: palette) }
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

    init(id: String, name: String, colors: HelixColors) {
        self.id = id
        self.name = name
        palette = colors
        twist = [colors.mint.color, colors.azure.color, colors.iris.color]
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.id == rhs.id && lhs.revision == rhs.revision && lhs.accentID == rhs.accentID
    }

    /// Install a display-only override. The catalog and on-disk palettes
    /// remain the source for the editor, exports and Theme Default.
    func accented(_ accent: HelixAccent, tintSend: Bool) -> Self {
        guard accent != .theme || tintSend else { return self }
        let day = palette.accent(accent, in: .aqua)
        let night = palette.accent(accent, in: .darkAqua)
        let highDay = palette.accent(accent, in: .accessibilityHighContrastAqua)
        let highNight = palette.accent(accent, in: .accessibilityHighContrastDarkAqua)
        let modes = [day, night, highDay, highNight]
        func tone(_ key: KeyPath<HelixColors.Accent, Int>) -> HelixTone {
            HelixTone(day[keyPath: key], night[keyPath: key],
                      contrast: highNight[keyPath: key], lightContrast: highDay[keyPath: key])
        }
        var result = self
        result.accentID = ":\(accent.rawValue):\(tintSend)"
        if accent == .system {
            result.accentID += modes.map { ":\($0.canvas):\($0.sidebar):\($0.surface)" }.joined()
        }
        if accent != .theme {
            let primaryAccent = tone(\.canvas)
            result.overridesAccent = true
            result.palette.mint = primaryAccent
            result.palette.accentText = primaryAccent
            result.palette.toggle = primaryAccent
            result.twist[0] = primaryAccent.color
            if modes.contains(where: { $0.sidebar != $0.canvas }) { result.palette.sidebarAccent = tone(\.sidebar) }
            if modes.contains(where: { $0.surface != $0.canvas }) { result.palette.surfaceAccent = tone(\.surface) }
        }
        if tintSend {
            result.originalSend = (colors.send, colors.sendInk)
            result.palette.send = result.palette.surfaceAccent ?? result.palette.mint
            result.palette.sendInk = tone(\.ink)
        }
        return result
    }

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
    var canvas, sidebar, surface, popover, well: HelixTone
    var ink, output, muted, faint: HelixTone
    var line, frame, composerLine: HelixTone
    var hover, press, selection, tint: HelixTone
    var rowSelection, rowSelectionInk, rowSelectionMark, bubble, send, sendInk, knob: HelixTone
    var mint, azure, iris, rose, moss, machine: HelixTone
    var bad, amber, accentText, toggle: HelixTone
    var syntaxString, syntaxLiteral, syntaxKeyword, syntaxName, syntaxRemoved: HelixTone

    /// Views read dynamic colors by role. Each role owns one cached Color.
    @dynamicMemberLookup
    struct Display {
        let palette: HelixColors
        subscript(dynamicMember role: KeyPath<HelixColors, HelixTone>) -> Color {
            palette[keyPath: role].color
        }

        subscript(dynamicMember role: KeyPath<HelixColors, HelixTone?>) -> Color? {
            palette[keyPath: role]?.color
        }
    }

    /// These exist only when a custom palette mixes backgrounds that
    /// cannot share the canvas accent. They never enter a theme file.
    var sidebarAccent, surfaceAccent: HelixTone?

    fileprivate struct Accent {
        let canvas, sidebar, surface, ink: Int

        init(_ base: HelixRGB, sidebar: HelixRGB? = nil, surface: HelixRGB? = nil) {
            canvas = base.hex
            self.sidebar = (sidebar ?? base).hex
            self.surface = (surface ?? base).hex
            ink = (surface ?? base).contrastingInk
        }
    }

    fileprivate func accent(_ accent: HelixAccent, in mode: NSAppearance.Name) -> Accent {
        let base = canvas.sample(mode)
        let composer = surface.sample(mode).over(base)
        guard let source = accent.sample(mode) else { return Accent(mint.sample(mode).over(composer)) }
        let high = mode == .accessibilityHighContrastAqua || mode == .accessibilityHighContrastDarkAqua
        let side = sidebar.sample(mode).over(base)
        let surfaces = [base, side, composer]
        // A custom theme can have a dark code well on an otherwise light page.
        for backgrounds in [surfaces + [well.sample(mode).over(base)], surfaces] {
            let shared = source.legible(on: backgrounds, increased: high)
            if backgrounds.allSatisfy({ shared.contrast(on: $0) >= 4.5 }) { return Accent(shared) }
        }
        return Accent(source.legible(on: [base], increased: high),
                      sidebar: source.legible(on: [side], increased: high),
                      surface: source.legible(on: [composer], increased: high))
    }
}

/// A named Increase Contrast appearance can resolve to ordinary Aqua or be
/// unavailable. Keep all four sRGB samples for calibration, previews and JSON.
final class HelixTone: Sendable {
    private struct Variants: Sendable {
        let light, dark: HelixRGB
        let highLight, highDark: Int?

        func sample(_ night: Bool, contrast: Bool) -> HelixRGB {
            if contrast, let high = night ? highDark : highLight { return HelixRGB(hex: high, alpha: 1) }
            return night ? dark : light
        }

        func sample(_ name: NSAppearance.Name) -> HelixRGB {
            let night = name == .darkAqua || name == .accessibilityHighContrastDarkAqua
            let high = name == .accessibilityHighContrastAqua || name == .accessibilityHighContrastDarkAqua
            return sample(night, contrast: high)
        }
    }

    private let variants: Variants
    let color: Color

    init(_ light: Int, _ dark: Int, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1,
         contrast: Int? = nil, lightContrast: Int? = nil) {
        let values = Variants(light: HelixRGB(hex: light, alpha: lightAlpha), dark: HelixRGB(hex: dark, alpha: darkAlpha),
                              highLight: lightContrast, highDark: contrast)
        variants = values
        color = Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.accessibilityHighContrastDarkAqua, .accessibilityHighContrastAqua,
                                                    .darkAqua, .aqua])
            return values.sample(match ?? .aqua).color
        })
    }

    func sample(_ dark: Bool, contrast: Bool = false) -> HelixRGB {
        variants.sample(dark, contrast: contrast)
    }

    func sample(_ name: NSAppearance.Name) -> HelixRGB { variants.sample(name) }

    /// Standard headroom keeps SwiftUI and AppKit layers consistent on XDR displays.
    static func srgb(_ hex: Int, alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
                green: CGFloat((hex >> 8) & 255) / 255,
                blue: CGFloat(hex & 255) / 255, alpha: alpha)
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
        func c(_ key: KeyPath<HelixSwatch, Int>) -> HelixTone { HelixTone(l[keyPath: key], d[keyPath: key]) }
        func raised(_ key: KeyPath<HelixSwatch, Int>, to target: KeyPath<HelixSwatch, Int>) -> HelixTone {
            HelixTone(l[keyPath: key], d[keyPath: key],
                           contrast: d[keyPath: target], lightContrast: l[keyPath: target])
        }
        func wash(_ alphaLight: CGFloat, _ alphaDark: CGFloat) -> HelixTone {
            HelixTone(l.ink, d.ink, alphaLight, alphaDark)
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
        syntaxString = HelixTone(day.string, night.string)
        syntaxLiteral = HelixTone(day.literal, night.literal)
        syntaxKeyword = HelixTone(day.keyword, night.keyword)
        syntaxName = HelixTone(day.name, night.name)
        syntaxRemoved = HelixTone(day.removed, night.removed)
    }

    static let instrument: HelixColors = {
        func t(_ light: Int, _ dark: Int, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1,
               contrast: Int? = nil) -> HelixTone {
            HelixTone(light, dark, lightAlpha, darkAlpha, contrast: contrast)
        }
        // Surfaces: one cool neutral ramp.
        let canvas = t(0xFFFFFF, 0x131417), sidebar = t(0xF5F6F8, 0x1B1D21), surface = t(0xFFFFFF, 0x212328)
        // Text has three roles. Faint is for marks and never carries words.
        let ink = t(0x17191D, 0xEEEFF2, contrast: 0xFFFFFF)
        let output = t(0x4A4E57, 0xB4B7BF, contrast: 0xE2E4E9)
        let muted = t(0x656A74, 0x9195A0, contrast: 0xC4C7D0)
        // Hover must stay weaker than a selection.
        let line = HelixTone(0x141A28, 0xFFFFFF, 0.08, 0.07, contrast: 0x6B6F79, lightContrast: 0x808591)
        let selection = t(0x141A28, 0xFFFFFF, 0.085, 0.11)
        let tint = t(0x141A28, 0xFFFFFF, 0.05, 0.06)
        let skyBlue = t(0x00749B, 0x54D4FF)
        let cobalt = t(0x275DE1, 0x639BFF)
        let iris = t(0x6552DC, 0xAA9DFF)
        func ink2(_ light: Int, _ dark: Int) -> HelixTone { t(light, dark) }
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

extension HelixStyle {
    static let instrument: HelixStyle = {
        var style = HelixStyle(id: "instrument", name: "Instrument", colors: .instrument)
        style.sectionColorNames = ["mint": "Sky Blue", "azure": "Cobalt"]
        return style
    }()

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
        style.lift = HelixLift(color: HelixTone(0x5A4628, 0x000000, 0.26, 0.4).color, x: 4, y: 5)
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

    /// A reading lamp against plum velvet, with a rose-colored switch.
    static let nightShift: HelixStyle = {
        let night = HelixSwatch(
            canvas: 0x150D19, side: 0x201625, surface: 0x2B1E32, well: 0x100B15,
            ink: 0xF7EAF4, output: 0xDCC7DB, muted: 0xB49EBF, line: 0x392A43, frame: 0x584361, hover: 0x30213A,
            row: 0x4E3457, rowInk: 0xFFEAF2, bubble: 0x42273F, send: 0xFF8FA3, sendInk: 0x260D1B,
            mint: 0xFF8FA3, azure: 0x99C7FF, iris: 0xC9A2FF, rose: 0xFFB876, moss: 0x94DCBD,
            bad: 0xFF8E79, amber: 0xF7C978,
            syntax: HelixSyntaxPalette(string: 0xA7DFC6, literal: 0xFFC79B, keyword: 0xE1A4FF, name: 0xA8C9FF, removed: 0xFF8F9E))
        var style = HelixStyle(id: "night-shift", name: "Night Shift", colors: HelixColors(light: night, dark: night))
        style.modes = .dark
        style.textFace = "Avenir Next"
        style.headFace = "Palatino"
        style.monoFace = "Menlo"
        style.radius = 1.25
        style.turn = 3.5
        style.twist = [style.colors.azure, style.colors.iris, style.colors.mint]
        style.decor = .vignette
        style.inks = true
        return style
    }()

    /// Warm phosphor on the glass of a laboratory terminal.
    static let phosphor: HelixStyle = {
        let glass = HelixSwatch(
            canvas: 0x0D0B08, side: 0x17130D, surface: 0x211B12, well: 0x090805,
            ink: 0xFFEBC3, output: 0xE2C69A, muted: 0xBAA47E, line: 0x3E301D, frame: 0x795A2B, hover: 0x302512,
            row: 0xF2B449, rowInk: 0x1A1103, bubble: 0x362813, send: 0xF2B449, sendInk: 0x1A1103,
            mint: 0xF2B449, azure: 0x88CBDC, iris: 0xCFADFF, rose: 0xFF9684, moss: 0xABCD7E,
            bad: 0xFF8B72, amber: 0xFFD680,
            syntax: HelixSyntaxPalette(string: 0xBAD790, literal: 0xFFAA6F, keyword: 0xF2B449, name: 0xFFDF99, removed: 0xFF8B72))
        var style = HelixStyle(id: "phosphor", name: "Phosphor", colors: HelixColors(light: glass, dark: glass))
        style.modes = .dark
        style.textFace = "PT Sans"
        style.headFace = "PT Mono"
        style.monoFace = "PT Mono"
        style.capitals = true
        style.radius = 0.2
        style.strand = 1.6
        style.twist = [style.colors.amber, style.colors.mint, style.colors.rose]
        style.texture = .scanlines
        style.decor = .vignette
        style.mark = .brackets
        style.glow = true
        style.inks = true
        return style
    }()

    /// Sumi ink, long paper fibers and a vermilion seal.
    static let washi: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF6F1E6, side: 0xEBE6D8, surface: 0xFCF9F1, well: 0xEEE9DD,
            ink: 0x242823, output: 0x44463E, muted: 0x626257, line: 0xDAD2C1, frame: 0xB4AB96, hover: 0xE1DBCB,
            row: 0x333B34, rowInk: 0xFAF5E8, bubble: 0xE8DFCB, send: 0xAB3220, sendInk: 0xFFF8EC,
            mint: 0xA3301D, azure: 0x255982, iris: 0x69438E, rose: 0x913865, moss: 0x35613F,
            bad: 0xA21B30, amber: 0x7B4D06)
        let dark = HelixSwatch(
            canvas: 0x161914, side: 0x1E221D, surface: 0x272A22, well: 0x10130F,
            ink: 0xF1ECDD, output: 0xD1CDBE, muted: 0xAAA99B, line: 0x363C33, frame: 0x615F4E, hover: 0x2B3027,
            row: 0xDDD4BC, rowInk: 0x20231C, bubble: 0x363A2F, send: 0xE45F42, sendInk: 0x130B06,
            mint: 0xFF8B66, azure: 0x8AC3E7, iris: 0xC5A9EA, rose: 0xF796BA, moss: 0x92D1A3,
            bad: 0xFF8688, amber: 0xF1C276)
        var style = HelixStyle(id: "washi", name: "Washi", colors: HelixColors(light: light, dark: dark))
        style.textFace = "Charter"
        style.headFace = "Athelas"
        style.monoFace = "PT Mono"
        style.headScale = 1.08
        style.radius = 0.55
        style.strand = 1.25
        style.turn = 4
        style.texture = .fiber
        style.mark = .doubleRule
        style.twist = [style.colors.moss, style.colors.amber, style.colors.mint]
        style.inks = true
        return style
    }()

    /// Indigo and teal ink on a dotted sketchbook page.
    static let notebook: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xFEF9ED, side: 0xF0EDE2, surface: 0xFFFDF6, well: 0xF1EDE2,
            ink: 0x202D46, output: 0x38476A, muted: 0x58647A, line: 0xD4D5CE, frame: 0x92A4AC, hover: 0xE3E5DF,
            row: 0x364587, rowInk: 0xFFFDF7, bubble: 0xDCEBE4, send: 0x07665F, sendInk: 0xF7FFF8,
            mint: 0x354397, azure: 0x006964, iris: 0x744198, rose: 0xA22758, moss: 0x4E611A,
            bad: 0xA92B25, amber: 0x784A0D)
        let dark = HelixSwatch(
            canvas: 0x19212E, side: 0x141B26, surface: 0x232E3E, well: 0x111825,
            ink: 0xF3F4EF, output: 0xCCDAE6, muted: 0xA8B6CD, line: 0x344256, frame: 0x617693, hover: 0x27354A,
            row: 0xAEBEFF, rowInk: 0x151C34, bubble: 0x223F47, send: 0x6DE0CB, sendInk: 0x0C292E,
            mint: 0xADBCFF, azure: 0x6DE0CB, iris: 0xD8A1FF, rose: 0xFF9DB4, moss: 0xBFD780,
            bad: 0xFF9488, amber: 0xF2BF6F)
        var style = HelixStyle(id: "notebook", name: "Notebook", colors: HelixColors(light: light, dark: dark))
        style.textFace = "PT Sans"
        style.headFace = "American Typewriter"
        style.monoFace = "PT Mono"
        style.radius = 0.4
        style.texture = .dots
        style.inks = true
        return style
    }()

    /// A herbarium label on eucalyptus vellum, set in brass.
    static let botanical: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF2F5E9, side: 0xDFEADB, surface: 0xFAFCF1, well: 0xE3EBDD,
            ink: 0x18372C, output: 0x385344, muted: 0x526556, line: 0xC0D0BF, frame: 0x91A58C, hover: 0xD2E1CE,
            row: 0xE4CD92, rowInk: 0x2A331C, bubble: 0xDFEBD5, send: 0x775315, sendInk: 0xFFFAE7,
            mint: 0x146049, azure: 0x1F587E, iris: 0x69418B, rose: 0x90344B, moss: 0x51600B,
            bad: 0xA42E22, amber: 0x745013)
        let dark = HelixSwatch(
            canvas: 0x0A201C, side: 0x0F2A22, surface: 0x16352C, well: 0x071A16,
            ink: 0xEAF2DD, output: 0xBFD7C4, muted: 0xA6BFA8, line: 0x29463B, frame: 0x597962, hover: 0x1D4035,
            row: 0xD8BB73, rowInk: 0x12271E, bubble: 0x254638, send: 0xDCBD70, sendInk: 0x12271E,
            mint: 0x71DDB7, azure: 0x8FC8F3, iris: 0xCEA7F9, rose: 0xFFA0AA, moss: 0xBDDC76,
            bad: 0xFF9989, amber: 0xE8C97D)
        var style = HelixStyle(id: "botanical", name: "Botanical", colors: HelixColors(light: light, dark: dark))
        style.textFace = "Avenir Next"
        style.headFace = "Baskerville"
        style.headScale = 1.1
        style.monoFace = "PT Mono"
        style.radius = 0.75
        style.turn = 3
        style.texture = .fineGrain
        style.mark = .doubleRule
        style.twist = [style.colors.moss, style.colors.mint, style.colors.amber]
        style.inks = true
        return style
    }()

    /// Square type blocks, flat primaries and an offset press shadow.
    static let bauhaus: HelixStyle = {
        let light = HelixSwatch(
            canvas: 0xF7F6F0, side: 0xECEBE6, surface: 0xFFFFFF, well: 0xE7E7E2,
            ink: 0x17181B, output: 0x373A3F, muted: 0x595A5F, line: 0xC4C4BF, frame: 0x212226, hover: 0xDDDEDD,
            row: 0xFFD437, rowInk: 0x131415, bubble: 0xDBE4F9, send: 0xC32316, sendInk: 0xFFFFFF,
            mint: 0x1242C5, azure: 0x00685B, iris: 0x66329B, rose: 0xB31D10, moss: 0x546000,
            bad: 0xAC1718, amber: 0x784900)
        let dark = HelixSwatch(
            canvas: 0x17181A, side: 0x202124, surface: 0x2A2B2E, well: 0x101113,
            ink: 0xFAF9F2, output: 0xD6D7DC, muted: 0xACAEB5, line: 0x494B50, frame: 0xEBEAE2, hover: 0x35363C,
            row: 0xFAD336, rowInk: 0x131415, bubble: 0x243A69, send: 0xFF6649, sendInk: 0x120D0B,
            mint: 0x80ABFF, azure: 0x49DCBC, iris: 0xD3A0FF, rose: 0xFF8063, moss: 0xC6DF50,
            bad: 0xFF887F, amber: 0xFFCD30)
        var style = HelixStyle(id: "bauhaus", name: "Bauhaus", colors: HelixColors(light: light, dark: dark))
        style.textFace = "Helvetica Neue"
        // Futura on macOS lacks Cyrillic. Keep the geometry across both alphabets.
        style.headFace = "Avenir Next"
        style.monoFace = "Menlo"
        style.capitals = true
        style.radius = 0
        style.frame = 1.5
        style.strand = 2
        style.twist = [style.colors.mint, style.colors.rowSelection, style.colors.send]
        style.lift = HelixLift(color: HelixTone(0x202124, 0x426CD6).color, x: 4, y: 4)
        style.mark = .bar
        style.inks = true
        return style
    }()

    static let builtIn = [instrument, gouache, cyberpunk, blueprint, zine, ledger,
                          nightShift, phosphor, washi, notebook, botanical, bauhaus]
    @MainActor static var all = builtIn
    @MainActor static func named(_ id: String?) -> HelixStyle { all.first { $0.id == id } ?? instrument }
}

// MARK: - Theme files

/// A JSON document contains values only. All color creation still goes
/// through HelixTone, including on a Mac with an XDR display.
struct HelixThemeFile: Codable {
    struct Problem: LocalizedError {
        let message: String
        init(_ message: String) { self.message = message }
        var errorDescription: String? { message }
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, modes, light, dark, textFace, headFace, monoFace, capitals, headScale
        case corner, radius, frame, strand, strandDash, twist, turn, glow, texture, decor, mark
        case lift, echo, underline, inks
    }
    var id, name, modes: String?
    private var light, dark: Palette?
    var textFace, headFace, monoFace: String?
    private var capitals: Bool?
    var radius: CGFloat?
    var corner, texture, mark: String?
    private var headScale, frame, strand: CGFloat?
    private var decor: String?
    private var strandDash: [CGFloat]?
    private var twist: [String]?
    private var turn: Double?
    private var glow, underline, inks: Bool?
    private var lift: Offset?
    private var echo: [Offset]?

    private struct Offset: Codable {
        var color: String
        var darkColor: String?
        var alpha, darkAlpha: CGFloat?
        var x, y: CGFloat
    }

    /// Keys mirror HelixSwatch. Extra fields preserve Instrument's translucent
    /// layers and independent accessibility colors when it is duplicated.
    private struct Palette: Codable {
        var canvas, side, surface, well, ink, output, muted, line, frame, hover: String?
        var row, rowInk, bubble, send, sendInk, mint, azure, iris, rose, moss, bad, amber: String?
        var syntax: [String: String]?
        var alpha: [String: CGFloat]?
        var contrast: [String: String]?
        var extra: [String: String]?
        var twist: [String]?

        typealias ColorPath = WritableKeyPath<HelixColors, HelixTone> & Sendable
        static let fields: [(String, WritableKeyPath<Self, String?> & Sendable, ColorPath)] = [
            ("canvas", \.canvas, \.canvas), ("side", \.side, \.sidebar), ("surface", \.surface, \.surface),
            ("well", \.well, \.well), ("ink", \.ink, \.ink), ("output", \.output, \.output), ("muted", \.muted, \.muted),
            ("line", \.line, \.line), ("frame", \.frame, \.frame), ("hover", \.hover, \.hover),
            ("row", \.row, \.rowSelection), ("rowInk", \.rowInk, \.rowSelectionInk), ("bubble", \.bubble, \.bubble),
            ("send", \.send, \.send), ("sendInk", \.sendInk, \.sendInk), ("mint", \.mint, \.mint),
            ("azure", \.azure, \.azure), ("iris", \.iris, \.iris), ("rose", \.rose, \.rose), ("moss", \.moss, \.moss),
            ("bad", \.bad, \.bad), ("amber", \.amber, \.amber)
        ]
        static let additional: [String: ColorPath] = [
            "popover": \.popover, "faint": \.faint, "composerLine": \.composerLine, "press": \.press,
            "selection": \.selection, "tint": \.tint, "rowMark": \.rowSelectionMark, "knob": \.knob,
            "machine": \.machine, "accentText": \.accentText, "toggle": \.toggle
        ]
        static let code: [String: ColorPath] = [
            "string": \.syntaxString, "literal": \.syntaxLiteral, "keyword": \.syntaxKeyword,
            "name": \.syntaxName, "removed": \.syntaxRemoved
        ]

        func swatch(_ dark: Bool) throws -> HelixSwatch {
            func value(_ text: String?, _ fallback: HelixTone) throws -> Int {
                try text.map(hex) ?? fallback.sample(dark).hex
            }
            let c = HelixColors.instrument
            var result = try HelixSwatch(
                canvas: value(canvas, c.canvas), side: value(side, c.sidebar), surface: value(surface, c.surface),
                well: value(well, c.well), ink: value(ink, c.ink), output: value(output, c.output),
                muted: value(muted, c.muted), line: value(line, c.line), frame: value(frame, c.frame),
                hover: value(hover, c.hover), row: value(row, c.rowSelection), rowInk: value(rowInk, c.rowSelectionInk),
                bubble: value(bubble, c.bubble), send: value(send, c.send), sendInk: value(sendInk, c.sendInk),
                mint: value(mint, c.mint), azure: value(azure, c.azure), iris: value(iris, c.iris),
                rose: value(rose, c.rose), moss: value(moss, c.moss), bad: value(bad, c.bad), amber: value(amber, c.amber))
            if let syntax {
                let base = result.code
                result.syntax = try HelixSyntaxPalette(
                    string: syntax["string"].map(hex) ?? base.string, literal: syntax["literal"].map(hex) ?? base.literal,
                    keyword: syntax["keyword"].map(hex) ?? base.keyword, name: syntax["name"].map(hex) ?? base.name,
                    removed: syntax["removed"].map(hex) ?? base.removed)
            }
            return result
        }
    }

    private static func hex(_ text: String) throws -> Int {
        guard let value = HelixTone.hex(text) else { throw Problem("Use #RRGGBB for colors.") }
        return value
    }

    /// Shadows and the effort gradient have no separate contrast setting.
    private static func rgba(_ color: Color, _ dark: Bool) -> HelixRGB {
        let name: NSAppearance.Name = dark ? .darkAqua : .aqua
        guard let appearance = NSAppearance(named: name) else { return HelixRGB(color) }
        var result: HelixRGB?
        appearance.performAsCurrentDrawingAppearance { result = HelixRGB(color) }
        return result ?? HelixRGB(color)
    }

    /// Color wells show the palette being edited, independent of the host window's appearance.
    static func swatch(_ key: String, in style: HelixStyle, dark: Bool) -> Color {
        guard let field = Palette.code[key] ?? Palette.fields.first(where: { $0.0 == key })?.2 else { return .clear }
        return Color(nsColor: style.palette[keyPath: field].sample(dark).color)
    }

    mutating func setSwatch(_ color: Color, key: String, dark night: Bool) {
        var palette = (night ? dark : light) ?? Palette()
        let value = HelixRGB(color)
        if let field = Palette.fields.first(where: { $0.0 == key })?.1 {
            palette[keyPath: field] = value.text
            if value.alpha < 1 || palette.alpha?[key] != nil {
                var alpha = palette.alpha ?? [:]
                alpha[key] = value.alpha
                palette.alpha = alpha
            }
        } else if Palette.code[key] != nil {
            var syntax = palette.syntax ?? [:]
            syntax[key] = value.text
            palette.syntax = syntax
        }
        if night { dark = palette } else { light = palette }
    }

    private static func opacity(_ alpha: CGFloat?) throws -> CGFloat {
        let value = alpha ?? 1
        guard (0...1).contains(value) else { throw Problem("Opacity must be between 0 and 1.") }
        return value
    }

    private static func palette(_ style: HelixStyle, dark: Bool) -> Palette {
        let colors = style.palette
        var palette = Palette()
        var alpha: [String: CGFloat] = [:], contrast: [String: String] = [:]
        func swatch(_ key: String, _ color: HelixTone) -> String {
            let normal = color.sample(dark), high = color.sample(dark, contrast: true)
            if normal.alpha != 1 { alpha[key] = normal.alpha }
            // Equal colors can be an explicit override of the raised ink.
            if normal.hex != high.hex || normal.alpha != high.alpha || ["output", "muted", "line", "frame"].contains(key) {
                contrast[key] = high.text
            }
            return normal.text
        }
        for (name, field, color) in Palette.fields { palette[keyPath: field] = swatch(name, colors[keyPath: color]) }
        palette.syntax = Palette.code.mapValues { colors[keyPath: $0].sample(dark).text }
        // Only write extended roles when normal swatch derivation would differ.
        if let base = try? palette.swatch(dark) {
            let derived = HelixColors(light: base, dark: base)
            var extra: [String: String] = [:]
            for (name, field) in Palette.additional {
                let actual = colors[keyPath: field], standard = derived[keyPath: field]
                if [false, true].contains(where: { high in
                    actual.sample(dark, contrast: high) != standard.sample(dark, contrast: high)
                }) { extra[name] = swatch(name, actual) }
            }
            if !extra.isEmpty { palette.extra = extra }
        }
        if !alpha.isEmpty { palette.alpha = alpha }
        if !contrast.isEmpty { palette.contrast = contrast }
        palette.twist = style.twist.map { rgba($0, dark).text }
        return palette
    }

    init(_ style: HelixStyle, id: String, name: String) {
        self.id = id
        self.name = name
        modes = style.modes.rawValue
        if style.modes != .dark { light = Self.palette(style, dark: false) }
        if style.modes != .light { dark = Self.palette(style, dark: true) }
        textFace = style.textFace
        headFace = style.headFace
        monoFace = style.monoFace
        capitals = style.capitals
        headScale = style.headScale
        corner = style.corner.rawValue
        radius = style.radius
        frame = style.frame
        strand = style.strand
        strandDash = style.strandDash
        turn = style.turn
        glow = style.glow
        texture = style.texture.rawValue
        decor = style.decor.rawValue
        mark = style.mark.rawValue
        underline = style.underline
        inks = style.inks
        func offset(_ color: Color, _ x: CGFloat, _ y: CGFloat) -> Offset {
            let l = Self.rgba(color, false), d = Self.rgba(color, true)
            return Offset(color: l.text, darkColor: d.hex == l.hex ? nil : d.text,
                          alpha: l.alpha == 1 ? nil : l.alpha, darkAlpha: d.alpha == l.alpha ? nil : d.alpha, x: x, y: y)
        }
        lift = style.lift.map { offset($0.color, $0.x, $0.y) }
        echo = style.echo.map { offset($0.color, $0.x, $0.y) }
    }

    func data() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        var data = try encoder.encode(self)
        data.append(10)
        return data
    }

    /// Only replace fields the editor changed. An older Helix must leave newer
    /// JSON keys intact, including inside syntax dictionaries and shadow arrays.
    func data(updating source: Data, from original: Self) throws -> Data {
        typealias Object = [String: Any]
        func object(_ data: Data) throws -> Object {
            guard let value = try JSONSerialization.jsonObject(with: data) as? Object
            else { throw Problem("Expected one theme object in JSON format.") }
            return value
        }
        func apply(_ after: Object, from before: Object, to source: Object) -> Object {
            var result = source
            for key in Set(before.keys).union(after.keys) {
                if let old = before[key] as? Object, let new = after[key] as? Object {
                    result[key] = apply(new, from: old, to: source[key] as? Object ?? [:])
                } else if (before[key] as? NSObject)?.isEqual(after[key]) != true {
                    result[key] = after[key]
                }
            }
            return result
        }
        let updated = try apply(object(data()), from: object(original.data()), to: object(source))
        var bytes = try JSONSerialization.data(withJSONObject: updated, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        bytes.append(10)
        return bytes
    }

    private static func colors(_ l: Palette, _ d: Palette) throws -> HelixColors {
        var result = try HelixColors(light: l.swatch(false), dark: d.swatch(true))
        func override(_ key: String, _ field: WritableKeyPath<HelixColors, HelixTone>,
                      defaultLight: Bool = false, defaultDark: Bool = false) throws {
            let custom = result[keyPath: field], inherited = HelixColors.instrument[keyPath: field]
            let light = (defaultLight ? inherited : custom).sample(false)
            let dark = (defaultDark ? inherited : custom).sample(true)
            let day = try l.extra?[key].map(hex) ?? light.hex
            let night = try d.extra?[key].map(hex) ?? dark.hex
            result[keyPath: field] = try HelixTone(day, night,
                opacity(l.alpha?[key] ?? light.alpha), opacity(d.alpha?[key] ?? dark.alpha),
                contrast: d.contrast?[key].map(hex), lightContrast: l.contrast?[key].map(hex))
        }
        for (name, input, field) in Palette.fields {
            // A missing Instrument overlay inherits its transparency too.
            var lightAlpha = l.alpha?[name], darkAlpha = d.alpha?[name]
            if l[keyPath: input] == nil { lightAlpha = lightAlpha ?? HelixColors.instrument[keyPath: field].sample(false).alpha }
            if d[keyPath: input] == nil { darkAlpha = darkAlpha ?? HelixColors.instrument[keyPath: field].sample(true).alpha }
            if lightAlpha != nil || darkAlpha != nil || l.contrast?[name] != nil || d.contrast?[name] != nil {
                let color = result[keyPath: field]
                let day = color.sample(false), night = color.sample(true)
                let highDay = color.sample(false, contrast: true), highNight = color.sample(true, contrast: true)
                result[keyPath: field] = try HelixTone(day.hex, night.hex, opacity(lightAlpha), opacity(darkAlpha),
                    contrast: d.contrast?[name].map(hex) ?? (night.hex == highNight.hex ? nil : highNight.hex),
                    lightContrast: l.contrast?[name].map(hex) ?? (day.hex == highDay.hex ? nil : highDay.hex))
            }
        }
        for (name, field) in Palette.additional {
            // The built-in hairline is translucent. A partial palette must
            // not turn it into an opaque white border in dark mode.
            let inheritedLine = name == "composerLine" && (l.frame == nil || d.frame == nil)
            guard inheritedLine || l.extra?[name] != nil || d.extra?[name] != nil ||
                  l.alpha?[name] != nil || d.alpha?[name] != nil ||
                  l.contrast?[name] != nil || d.contrast?[name] != nil else { continue }
            try override(name, field, defaultLight: inheritedLine && l.frame == nil, defaultDark: inheritedLine && d.frame == nil)
        }
        return result
    }

    static func read(_ data: Data, filename: String, requireThemeFields: Bool = false) throws
        -> (file: Self, style: HelixStyle, warnings: [String]) {
        guard var object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { throw Problem("Expected one theme object in JSON format.") }
        if requireThemeFields, !object.contains(where: { CodingKeys(rawValue: $0.key) != nil && !($0.value is NSNull) }) {
            throw Problem("The clipboard JSON has no theme fields. Include a name or a light or dark palette.")
        }
        let ignored = unknownFields(&object)
        var warnings: [String] = []
        if !ignored.isEmpty { warnings.append("Ignored \(ignored.sorted().joined(separator: ", ")).") }
        let file: HelixThemeFile
        do {
            let source = try ignored.isEmpty ? data : JSONSerialization.data(withJSONObject: object)
            file = try JSONDecoder().decode(Self.self, from: source)
        } catch let DecodingError.typeMismatch(_, context) {
            let field = context.codingPath.map(\.stringValue).joined(separator: ".")
            throw Problem("Check the value of \(field).")
        } catch { throw Problem("Check the JSON format.") }
        let style = try file.resolve(filename: filename, warnings: &warnings)
        return (file, style, warnings + style.readabilityWarnings)
    }

    private static func unknownFields(_ object: inout [String: Any]) -> [String] {
        var skipped = object.keys.filter { CodingKeys(rawValue: $0) == nil }
        let names = Set(Palette.fields.map { $0.0 })
        for mode in ["light", "dark"] {
            guard var palette = object[mode] as? [String: Any] else { continue }
            let sections: [String: Set<String>] = ["syntax": Set(Palette.code.keys), "extra": Set(Palette.additional.keys),
                                                    "alpha": names.union(Palette.additional.keys),
                                                    "contrast": names.union(Palette.additional.keys)]
            for key in palette.keys where !names.contains(key) && key != "twist" {
                if let allowed = sections[key] {
                    if let fields = palette[key] as? [String: Any] {
                        // Codable ignores extra object properties, but a dictionary
                        // would otherwise decode values of unknown keys as well.
                        let unknown = fields.keys.filter { !allowed.contains($0) }
                        if !unknown.isEmpty {
                            skipped += unknown.map { "\(mode).\(key).\($0)" }
                            palette[key] = fields.filter { allowed.contains($0.key) }
                        }
                    }
                } else { skipped.append("\(mode).\(key)") }
            }
            object[mode] = palette
        }
        for key in ["lift", "echo"] {
            let offsets = object[key] as? [[String: Any]] ?? [object[key] as? [String: Any] ?? [:]]
            for offset in offsets {
                skipped += offset.keys.filter { !["x", "y", "color", "darkColor", "alpha", "darkAlpha"].contains($0) }
                    .map { "\(key).\($0)" }
            }
        }
        return skipped
    }

    func resolve(filename: String, warnings: inout [String]) throws -> HelixStyle {
        func option<T: RawRepresentable>(_ key: String, _ value: String?, _ fallback: T) -> T where T.RawValue == String {
            guard let value else { return fallback }
            if let result = T(rawValue: value) { return result }
            warnings.append("Unknown \(key). Using \(fallback.rawValue).")
            return fallback
        }
        let key = (id ?? filename).trimmingCharacters(in: .whitespacesAndNewlines)
        let title = (name ?? key).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty, !title.isEmpty, !key.contains("/"), !key.contains(":"),
              !key.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
              !title.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
        else { throw Problem("Use a name and an ID without line breaks or path separators.") }
        let inferred: HelixStyle.Modes = light == nil && dark != nil ? .dark : dark == nil && light != nil ? .light : .both
        let mode = option("modes", modes, inferred)
        let l = mode == .dark ? dark ?? Palette() : light ?? Palette()
        let d = mode == .light ? l : dark ?? Palette()
        var style = HelixStyle(id: key, name: title, colors: try Self.colors(l, d))
        style.modes = mode
        style.revision = key + ":" + UUID().uuidString
        func face(_ name: String?) -> String? {
            guard let name else { return nil }
            let font = CTFontCreateWithName(name as CFString, 14, nil)
            let letters = Array("АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдеёжзийклмнопрстуфхцчшщъыьэюя".utf16)
            var glyphs = [CGGlyph](repeating: 0, count: letters.count)
            guard CTFontCopyFamilyName(font) as String == name,
                  CTFontGetGlyphsForCharacters(font, letters, &glyphs, letters.count)
            else {
                warnings.append("“\(name)” is unavailable or lacks Cyrillic. Using the default font.")
                return nil
            }
            return name
        }
        style.textFace = face(textFace)
        style.headFace = face(headFace)
        style.monoFace = face(monoFace)
        style.capitals = capitals ?? false
        style.headScale = headScale ?? 1
        style.corner = option("corner", corner, .round)
        style.radius = radius ?? 1
        style.frame = frame ?? 1
        style.strand = strand ?? 1.5
        style.strandDash = strandDash ?? []
        style.turn = turn ?? 2
        // Avoid invalid font sizes and non-finite Core Graphics geometry.
        guard style.headScale > 0, style.headScale <= 10, style.radius >= 0, style.frame >= 0, style.strand > 0,
              style.turn.isFinite, style.turn > 0, style.strandDash.allSatisfy({ $0 > 0 }),
              ([style.radius, style.frame, style.strand] + style.strandDash).allSatisfy({ $0 <= 10_000 })
        else { throw Problem("Check the type scale, line widths, radius, dashes and rotation time.") }
        style.glow = glow ?? false
        style.texture = option("texture", texture, .none)
        style.decor = option("decor", decor, .none)
        style.mark = option("mark", mark, .none)
        style.underline = underline ?? false
        style.inks = inks ?? true
        let day = l.twist ?? twist, night = d.twist ?? twist
        if let first = day ?? night {
            let day = day ?? first, night = night ?? first
            guard !day.isEmpty, day.count == night.count
            else { throw Problem("Use the same number of twist colors in both modes.") }
            style.twist = try zip(day, night).map { try HelixTone(Self.hex($0), Self.hex($1)).color }
        }
        func color(_ offset: Offset) throws -> Color {
            guard abs(offset.x) <= 10_000, abs(offset.y) <= 10_000 else { throw Problem("Check the shadow offsets.") }
            return try HelixTone(Self.hex(offset.color), Self.hex(offset.darkColor ?? offset.color),
                                 Self.opacity(offset.alpha), Self.opacity(offset.darkAlpha ?? offset.alpha)).color
        }
        style.lift = try lift.map { HelixLift(color: try color($0), x: $0.x, y: $0.y) }
        if let echo {
            if echo.count > 2 { warnings.append("Titles use the first two echoes.") }
            style.echo = try echo.prefix(2).map { HelixEcho(color: try color($0), x: $0.x, y: $0.y) }
        }
        return style
    }
}

extension HelixStyle {
    /// Diagnose the same text, code and selection pairs as the built-in checks.
    /// The owner can still choose a deliberately low-contrast theme.
    fileprivate var readabilityWarnings: [String] {
        [false, true].compactMap { dark in
            guard modes == .both || (modes == .dark) == dark else { return nil }
            let weakest = minimumContrast(dark: dark)
            guard weakest.ratio < 4.5 else { return nil }
            let ratio = String(format: "%.2f", weakest.ratio)
            return "\(dark ? "Dark" : "Light") contrast is \(ratio):1 for \(weakest.pair). Aim for 4.5:1."
        }
    }

    func minimumContrast(dark: Bool) -> (ratio: Double, pair: String) {
        let c = palette
        let texts = [("ink", c.ink), ("output", c.output), ("muted text", c.muted), ("Astra", c.mint),
                     ("azure", c.azure), ("iris", c.iris), ("rose", c.rose), ("moss", c.moss),
                     ("links", c.accentText), ("error text", c.bad), ("warning text", c.amber)]
        let syntax = [("string", c.syntaxString), ("literal", c.syntaxLiteral), ("keyword", c.syntaxKeyword),
                      ("name", c.syntaxName), ("removed", c.syntaxRemoved)]
        var worst = Double.infinity, pair = ""
        for high in [false, true] {
            func sample(_ tone: HelixTone) -> HelixRGB { tone.sample(dark, contrast: high) }
            func check(_ text: HelixRGB, _ base: HelixRGB, _ label: String) {
                let ratio = text.contrast(on: base)
                if ratio < worst { worst = ratio; pair = label + (high ? " with Increase Contrast" : "") }
            }
            let canvas = sample(c.canvas), side = sample(c.sidebar).over(canvas)
            let surface = sample(c.surface).over(canvas), well = sample(c.well).over(canvas)
            let backgrounds = [("canvas", canvas), ("sidebar", side), ("composer", surface), ("code well", well)]
            for (key, color) in texts {
                let text = sample(color)
                for (target, background) in backgrounds { check(text, background, "\(key) on \(target)") }
            }
            for (key, color) in syntax { check(sample(color), well, "\(key) on code well") }
            let row = sample(c.rowSelection).over(side)
            check(sample(c.rowSelectionInk), row, "selected text")
            check(sample(c.rowSelectionMark), row, "selected icons")
            check(sample(c.sendInk), sample(c.send).over(surface), "Send button")
            check(sample(c.ink), sample(c.bubble).over(canvas), "message bubble")
        }
        return (worst, pair)
    }
}
