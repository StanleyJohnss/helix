import AppKit
import CoreText
import SwiftUI

/// Readability and persistence of the built-in themes.
@main
struct ThemeCheck {
    static var failures: [String] = []

    static func rgba(_ color: Color, _ appearance: NSAppearance) -> [Double] {
        var result: [Double] = []
        appearance.performAsCurrentDrawingAppearance {
            let value = NSColor(color).usingColorSpace(.sRGB)!
            result = [value.redComponent, value.greenComponent, value.blueComponent, value.alphaComponent].map(Double.init)
        }
        return result
    }

    static func over(_ top: [Double], _ base: [Double]) -> [Double] {
        (0..<3).map { top[$0] * top[3] + base[$0] * (1 - top[3]) } + [1]
    }

    static func luminance(_ color: [Double]) -> Double {
        let linear = color.prefix(3).map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
    }

    static func ratio(_ first: [Double], _ second: [Double]) -> Double {
        let values = [luminance(first), luminance(second)].sorted()
        return (values[1] + 0.05) / (values[0] + 0.05)
    }

    static func expect(_ condition: Bool, _ message: String) {
        if !condition { failures.append(message) }
    }

    static func checkFace(_ face: String, in style: HelixStyle) {
        let font = CTFontCreateWithName(face as CFString, 14, nil)
        // A nonexistent family silently resolves to a different font.
        expect(CTFontCopyFamilyName(font) as String == face, "\(style.id): missing font family \(face)")
        let letters = Array("АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдеёжзийклмнопрстуфхцчшщъыьэюя".utf16)
        var glyphs = [CGGlyph](repeating: 0, count: letters.count)
        expect(CTFontGetGlyphsForCharacters(font, letters, &glyphs, letters.count),
               "\(style.id): \(face) is missing Cyrillic glyphs")
    }

    @MainActor static func main() {
        for style in HelixStyle.all {
            for face in [style.textFace, style.headFace, style.monoFace].compactMap({ $0 }) {
                checkFace(face, in: style)
            }
        }
        let type = HelixTypography().themed(.ledger)
        var snippet = AttributedString("let ёж = 1")
        snippet.inlinePresentationIntent = .code
        expect(type.styled(snippet, at: 14).font == type.code(14 * 0.9), "inline code lost the theme's mono face")

        var checked = 0
        for style in HelixStyle.all {
            let names: [NSAppearance.Name] = switch style.modes {
            case .both: [.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua]
            case .light: [.aqua, .accessibilityHighContrastAqua]
            case .dark: [.darkAqua, .accessibilityHighContrastDarkAqua]
            }
            for name in names {
                let appearance = NSAppearance(named: name)!
                let colors = style.colors
                func value(_ color: Color) -> [Double] { rgba(color, appearance) }
                func check(_ label: String, _ text: Color, on surface: [Double]) {
                    let result = ratio(over(value(text), surface), surface)
                    checked += 1
                    expect(result >= 4.5, "\(style.id) \(name.rawValue): \(label) \(String(format: "%.2f", result))")
                }
                let canvas = value(colors.canvas)
                let surfaces = [("canvas", canvas), ("sidebar", over(value(colors.sidebar), canvas)),
                                ("composer", over(value(colors.surface), canvas)), ("well", over(value(colors.well), canvas))]
                let texts = [("ink", colors.ink), ("output", colors.output), ("muted", colors.muted),
                             ("mint", colors.mint), ("azure", colors.azure), ("iris", colors.iris),
                             ("rose", colors.rose), ("moss", colors.moss), ("accent", colors.accentText),
                             ("bad", colors.bad), ("amber", colors.amber)]
                for (surfaceName, surface) in surfaces {
                    for (textName, text) in texts { check("\(textName) on \(surfaceName)", text, on: surface) }
                }
                for (textName, text) in [("string", colors.syntaxString), ("literal", colors.syntaxLiteral),
                                         ("keyword", colors.syntaxKeyword), ("name", colors.syntaxName),
                                         ("removed", colors.syntaxRemoved)] {
                    check("\(textName) on well", text, on: surfaces[3].1)
                }
                check("bubble text", colors.ink, on: over(value(colors.bubble), canvas))
                check("selected Quick Open detail", colors.output, on: over(value(colors.selection), value(colors.popover)))
                check("selected row", colors.rowSelectionInk,
                      on: over(value(colors.rowSelection), surfaces[1].1))
                check("selected row marks", colors.rowSelectionMark,
                      on: over(value(colors.rowSelection), surfaces[1].1))
                check("send button", colors.sendInk, on: over(value(colors.send), surfaces[2].1))
                let hues = [colors.mint, colors.azure, colors.iris, colors.rose, colors.moss].map(value)
                for first in hues.indices {
                    for second in hues.indices where second > first {
                        let distance = (0..<3).map { pow(hues[first][$0] - hues[second][$0], 2) }.reduce(0, +).squareRoot()
                        expect(distance > 0.15, "\(style.id) \(name.rawValue): hues \(first) and \(second) too close")
                    }
                }
            }
        }

        let suite = "HelixThemeCheck.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let fresh = HelixAppearance()
        fresh.load(from: defaults)
        expect(fresh.theme == .system && fresh.style.id == "instrument", "empty defaults give the default look")
        expect(!fresh.selection.paired, "separate themes must be opt-in")
        for style in HelixStyle.all {
            let saved = HelixAppearance()
            saved.theme = .dark
            saved.style = style
            saved.save(to: defaults)
            saved.style = .instrument
            let loaded = HelixAppearance()
            loaded.load(from: defaults)
            expect(loaded.theme == .dark && loaded.style.id == style.id, "\(style.id) does not persist")
            expect(HelixStyle.current.id == style.id, "\(style.id) does not become current")
            let forced = loaded.theme.appearance(in: style)?.bestMatch(from: [.aqua, .darkAqua])
            expect(forced == (style.modes == .light ? .aqua : .darkAqua), "\(style.id) forced mode")
        }
        defaults.set("gone", forKey: HelixAppearance.styleKey)
        fresh.load(from: defaults)
        expect(fresh.style.id == "instrument", "an unknown theme falls back to the default")
        fresh.theme = .system
        fresh.selection.light = HelixStyle.zine.id
        fresh.selection.dark = HelixStyle.nightShift.id
        fresh.selection.paired = true
        fresh.save(to: defaults)
        let pair = HelixAppearance()
        pair.load(from: defaults)
        for name in [NSAppearance.Name.aqua, .accessibilityHighContrastDarkAqua, .accessibilityHighContrastAqua, .darkAqua] {
            pair.follow(NSAppearance(named: name)!)
            let dark = name == .darkAqua || name == .accessibilityHighContrastDarkAqua
            expect(pair.style == (dark ? .nightShift : .zine) && HelixStyle.current == pair.style, "wrong theme for \(name)")
            expect(pair.displayed.appearance == nil && pair.availableModes == .both, "a one-mode member locked the system pair")
        }
        pair.theme = .light
        expect(pair.style == .zine && pair.displayed.appearance?.bestMatch(from: [.aqua, .darkAqua]) == .aqua,
               "Light did not pin the daytime theme")
        pair.theme = .system
        expect(pair.style == .nightShift, "System did not resume following macOS")
        pair.editing = { true }
        pair.follow(NSAppearance(named: .aqua)!)
        expect(pair.style == .nightShift && HelixStyle.current == .nightShift, "matching replaced an active sheet")
        pair.selection.light = HelixStyle.notebook.id
        pair.unsavedForm = true
        pair.editing = { false }
        pair.resumeIfNeeded()
        expect(pair.style == .nightShift, "releasing the sheet replaced a form that still held unsaved text")
        pair.unsavedForm = false
        expect(pair.style == .notebook && HelixStyle.current == .notebook, "the latest pending theme was not applied")
        pair.theme = .light
        pair.style = .phosphor
        pair.selection.matchSystem(true)
        expect(pair.theme == .system && pair.style == .notebook, "a fixed theme prevented enabling the system pair")
        pair.selection.light = HelixStyle.zine.id
        pair.style = .washi
        pair.save(to: defaults)
        fresh.load(from: defaults)
        expect(!fresh.selection.paired && fresh.style == .washi, "a direct theme change did not persist")
        fresh.selection.paired = true
        expect(fresh.style == .zine, "a manual theme change erased the pair")
        defaults.set("phosphor", forKey: HelixAppearance.lightKey)
        defaults.set("zine", forKey: HelixAppearance.darkKey)
        pair.load(from: defaults)
        expect(pair.selection.dark == "instrument" && pair.selection.light == "instrument", "incompatible modes are unsafe")
        defaults.removePersistentDomain(forName: suite)

        guard failures.isEmpty else {
            print(failures.joined(separator: "\n"))
            exit(1)
        }
        print("themes: \(checked) contrast pairs, Cyrillic glyphs and persistence passed")
    }
}
