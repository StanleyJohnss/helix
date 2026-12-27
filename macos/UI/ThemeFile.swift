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
              key.rangeOfCharacter(from: .controlCharacters) == nil,
              title.rangeOfCharacter(from: .controlCharacters) == nil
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
        if let turn { style.turn = turn }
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
