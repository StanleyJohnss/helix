import AppKit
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
    private(set) var revision: String?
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

    init(id: String, name: String, colors: HelixColors, revision: String? = nil) {
        self.revision = revision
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
        let muted = t(0x5F646F, 0xA7ABB5, contrast: 0xC4C7D0)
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
            line: line,
            frame: HelixTone(0x141A28, 0xFFFFFF, 0.49, 0.35, contrast: 0x9195A0, lightContrast: 0x60656E),
            composerLine: HelixTone(0x141A28, 0xFFFFFF, 0.50, 0.36, contrast: 0xA7ABB5, lightContrast: 0x4A4E57),
            hover: t(0x141A28, 0xFFFFFF, 0.04, 0.045), press: t(0x141A28, 0xFFFFFF, 0.08, 0.09),
            selection: selection, tint: tint,
            rowSelection: selection, rowSelectionInk: ink, rowSelectionMark: t(0x60656E, 0x9B9FA9, contrast: 0xC4C7D0),
            bubble: tint, send: ink, sendInk: canvas,
            knob: t(0xFFFFFF, 0xFFFFFF),
            mint: skyBlue, azure: cobalt, iris: iris, rose: t(0xB9387E, 0xFF8FC6),
            moss: t(0x4C7611, 0xB6D968), machine: t(0x6D727C, 0x9A9EAA),
            bad: t(0xBA3730, 0xFF837A), amber: t(0x855600, 0xF2B632), accentText: t(0x005F82, 0x80DFFF),
            toggle: t(0x6F63F0, 0x6F63F0),
            syntaxString: ink2(0x187143, 0xADDCA4), syntaxLiteral: ink2(0x924111, 0xF7B786),
            syntaxKeyword: ink2(0x7840A3, 0xD6AFF6), syntaxName: ink2(0x135D9C, 0x8CCAF8),
            syntaxRemoved: ink2(0xAA2B38, 0xFF9A9F))
    }()
}
