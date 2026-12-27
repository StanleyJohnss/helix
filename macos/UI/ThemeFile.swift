import AppKit
import CoreText
import SwiftUI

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
    private var textFace, headFace, monoFace: String?
    private var capitals: Bool?
    private var headScale, radius, frame, strand: CGFloat?
    private var corner, texture, decor, mark: String?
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

        typealias ColorPath = WritableKeyPath<HelixColors, Color> & Sendable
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
            func value(_ text: String?, _ fallback: Color) throws -> Int {
                try text.map(hex) ?? rgba(fallback, dark).hex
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
        guard text.utf8.count == 7, text.first == "#", text.dropFirst().allSatisfy(\.isHexDigit),
              let value = Int(text.dropFirst(), radix: 16) else { throw Problem("Use #RRGGBB for colors.") }
        return value
    }

    private struct RGBA {
        var hex: Int
        var alpha: CGFloat
        var text: String { String(format: "#%06X", hex) }
    }

    private static func rgba(_ color: Color, _ dark: Bool, contrast: Bool = false) -> RGBA {
        let name: NSAppearance.Name = dark ? (contrast ? .accessibilityHighContrastDarkAqua : .darkAqua)
            : (contrast ? .accessibilityHighContrastAqua : .aqua)
        var result = RGBA(hex: 0, alpha: 1)
        NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
            guard let value = NSColor(color).usingColorSpace(.sRGB) else { return }
            let bytes = [value.redComponent, value.greenComponent, value.blueComponent].map { Int(($0 * 255).rounded()) }
            result.hex = bytes[0] << 16 | bytes[1] << 8 | bytes[2]
            result.alpha = value.alphaComponent
        }
        return result
    }

    private static func opacity(_ alpha: CGFloat?) throws -> CGFloat {
        let value = alpha ?? 1
        guard (0...1).contains(value) else { throw Problem("Opacity must be between 0 and 1.") }
        return value
    }

    private static func palette(_ style: HelixStyle, dark: Bool) -> Palette {
        let colors = style.colors
        var palette = Palette()
        var alpha: [String: CGFloat] = [:], contrast: [String: String] = [:]
        func swatch(_ key: String, _ color: Color) -> String {
            let normal = rgba(color, dark), high = rgba(color, dark, contrast: true)
            if normal.alpha != 1 { alpha[key] = normal.alpha }
            // Equal colors can be an explicit override of the raised ink.
            if normal.hex != high.hex || normal.alpha != high.alpha || ["output", "muted", "line", "frame"].contains(key) {
                contrast[key] = high.text
            }
            return normal.text
        }
        for (name, field, color) in Palette.fields { palette[keyPath: field] = swatch(name, colors[keyPath: color]) }
        palette.syntax = Palette.code.mapValues { rgba(colors[keyPath: $0], dark).text }
        // Only write extended roles when normal swatch derivation would differ.
        if let base = try? palette.swatch(dark) {
            let derived = HelixColors(light: base, dark: base)
            var extra: [String: String] = [:]
            for (name, field) in Palette.additional {
                let actual = colors[keyPath: field], standard = derived[keyPath: field]
                if [false, true].contains(where: { high in
                    let a = rgba(actual, dark, contrast: high), b = rgba(standard, dark, contrast: high)
                    return a.hex != b.hex || a.alpha != b.alpha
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

    private static func colors(_ l: Palette, _ d: Palette) throws -> HelixColors {
        var result = try HelixColors(light: l.swatch(false), dark: d.swatch(true))
        func override(_ key: String, _ field: WritableKeyPath<HelixColors, Color>,
                      defaultLight: Bool = false, defaultDark: Bool = false) throws {
            let custom = result[keyPath: field], inherited = HelixColors.instrument[keyPath: field]
            let light = rgba(defaultLight ? inherited : custom, false)
            let dark = rgba(defaultDark ? inherited : custom, true)
            let day = try l.extra?[key].map(hex) ?? light.hex
            let night = try d.extra?[key].map(hex) ?? dark.hex
            result[keyPath: field] = try HelixTone.tone(day, night,
                opacity(l.alpha?[key] ?? light.alpha), opacity(d.alpha?[key] ?? dark.alpha),
                contrast: d.contrast?[key].map(hex), lightContrast: l.contrast?[key].map(hex))
        }
        for (name, input, field) in Palette.fields {
            // A missing Instrument overlay inherits its transparency too.
            var lightAlpha = l.alpha?[name], darkAlpha = d.alpha?[name]
            if l[keyPath: input] == nil { lightAlpha = lightAlpha ?? rgba(HelixColors.instrument[keyPath: field], false).alpha }
            if d[keyPath: input] == nil { darkAlpha = darkAlpha ?? rgba(HelixColors.instrument[keyPath: field], true).alpha }
            if lightAlpha != nil || darkAlpha != nil || l.contrast?[name] != nil || d.contrast?[name] != nil {
                let color = result[keyPath: field]
                let day = rgba(color, false), night = rgba(color, true)
                let highDay = rgba(color, false, contrast: true), highNight = rgba(color, true, contrast: true)
                result[keyPath: field] = try HelixTone.tone(day.hex, night.hex, opacity(lightAlpha), opacity(darkAlpha),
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

    static func read(_ data: Data, filename: String) throws -> (style: HelixStyle, warnings: [String]) {
        guard var object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { throw Problem("Expected one theme object in the JSON file.") }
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
        return (style, warnings + style.readabilityWarnings)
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

    private func resolve(filename: String, warnings: inout [String]) throws -> HelixStyle {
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
        var style = HelixStyle(id: key, name: title, colors: try Self.colors(l, d),
                               revision: key + ":" + UUID().uuidString)
        style.modes = mode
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
            style.twist = try zip(day, night).map { try HelixTone.tone(Self.hex($0), Self.hex($1)) }
        }
        func color(_ offset: Offset) throws -> Color {
            guard abs(offset.x) <= 10_000, abs(offset.y) <= 10_000 else { throw Problem("Check the shadow offsets.") }
            return try HelixTone.tone(Self.hex(offset.color), Self.hex(offset.darkColor ?? offset.color),
                                      Self.opacity(offset.alpha), Self.opacity(offset.darkAlpha ?? offset.alpha))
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
        typealias RGB = [Double]
        let c = colors
        let texts = [("ink", c.ink), ("output", c.output), ("muted", c.muted), ("mint", c.mint),
                     ("azure", c.azure), ("iris", c.iris), ("rose", c.rose), ("moss", c.moss),
                     ("accent", c.accentText), ("bad", c.bad), ("amber", c.amber)]
        let syntax = [("string", c.syntaxString), ("literal", c.syntaxLiteral), ("keyword", c.syntaxKeyword),
                      ("name", c.syntaxName), ("removed", c.syntaxRemoved)]
        var warnings: [String] = []
        for dark in [false, true] where modes == .both || (modes == .dark) == dark {
            var worst = 4.5, pair = ""
            for high in [false, true] {
                let name: NSAppearance.Name = dark ? (high ? .accessibilityHighContrastDarkAqua : .darkAqua)
                    : (high ? .accessibilityHighContrastAqua : .aqua)
                NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
                    func rgba(_ color: Color) -> RGB {
                        guard let value = NSColor(color).usingColorSpace(.sRGB) else { return [0, 0, 0, 1] }
                        return [value.redComponent, value.greenComponent, value.blueComponent, value.alphaComponent].map(Double.init)
                    }
                    func over(_ paint: RGB, _ base: RGB) -> RGB {
                        (0..<3).map { paint[$0] * paint[3] + base[$0] * (1 - paint[3]) }
                    }
                    func luminance(_ color: RGB) -> Double {
                        let linear = color.prefix(3).map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
                        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
                    }
                    func check(_ text: RGB, _ base: RGB, _ label: String) {
                        let top = luminance(over(text, base)), bottom = luminance(base)
                        let ratio = (max(top, bottom) + 0.05) / (min(top, bottom) + 0.05)
                        if ratio < worst { worst = ratio; pair = label + (high ? " with Increase Contrast" : "") }
                    }
                    let canvas = rgba(c.canvas), side = over(rgba(c.sidebar), canvas)
                    let surface = over(rgba(c.surface), canvas), well = over(rgba(c.well), canvas)
                    let backgrounds = [("canvas", canvas), ("side", side), ("surface", surface), ("well", well)]
                    for (key, color) in texts {
                        let text = rgba(color)
                        for (target, background) in backgrounds { check(text, background, "\(key) on \(target)") }
                    }
                    for (key, color) in syntax { check(rgba(color), well, "syntax.\(key) on well") }
                    let row = over(rgba(c.rowSelection), side)
                    check(rgba(c.rowSelectionInk), row, "selected text")
                    check(rgba(c.rowSelectionMark), row, "selected icons")
                    check(rgba(c.sendInk), over(rgba(c.send), surface), "Send button")
                    check(rgba(c.ink), over(rgba(c.bubble), canvas), "message bubble")
                }
            }
            if !pair.isEmpty {
                let ratio = String(format: "%.2f", worst)
                warnings.append("\(dark ? "Dark" : "Light") contrast is \(ratio):1 for \(pair). Aim for 4.5:1.")
            }
        }
        return warnings
    }
}
