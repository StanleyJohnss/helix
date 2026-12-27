import AppKit
import CoreText
import SwiftUI

/// Readability and persistence of the built-in themes.
@main
struct ThemeCheck {
    static var failures: [String] = []

    static func rgba(_ color: HelixTone, _ name: NSAppearance.Name) -> [Double] {
        let value = color.sample(name).color
        return [value.redComponent, value.greenComponent, value.blueComponent, value.alphaComponent].map(Double.init)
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

    @MainActor static func accents(_ defaults: UserDefaults) throws -> Int {
        let exported = try HelixThemeFile(.instrument, id: "sample", name: "Sample").data()
        let object = try JSONSerialization.jsonObject(with: exported) as? [String: Any]
        let dark = object?["dark"] as? [String: Any]
        let contrast = dark?["contrast"] as? [String: String]
        expect(contrast?["ink"] == "#FFFFFF", "the export lost Instrument’s high-contrast white ink")
        let choices: [HelixAccent] = [.theme, .system] + HelixAccent.Preset.allCases.map(HelixAccent.preset)
            + [0xFFFFFF, 0x000000, 0xFFFF00, 0x757575, 0xB4076D].map(HelixAccent.custom)
        let modes: [NSAppearance.Name] = [.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua]
        var checked = 0
        func fixed(_ c: HelixColors.Display) -> [Color] {
            [c.syntaxString, c.syntaxLiteral, c.syntaxKeyword, c.syntaxName, c.syntaxRemoved,
             c.bad, c.amber, c.azure, c.iris, c.rose, c.moss, c.machine]
        }
        for accent in choices {
            let appearance = HelixAppearance()
            appearance.selection.accent = accent
            appearance.selection.accentSend = true
            appearance.save(to: defaults)
            let restored = HelixAppearance()
            restored.load(from: defaults)
            expect(restored.selection.accent == accent && restored.selection.accentSend, "\(accent) did not persist")
            for source in HelixStyle.builtIn {
                let tag = "\(source.id) \(accent.rawValue)"
                let plain = source.accented(accent, tintSend: false)
                let tinted = source.accented(accent, tintSend: true)
                let c = tinted.colors
                expect(plain.colors.send == source.colors.send && plain.colors.sendInk == source.colors.sendInk,
                       "\(tag) changed Send without permission")
                expect(tinted.primary.fill == source.colors.send && tinted.primary.ink == source.colors.sendInk,
                       "\(tag) tinted other primary actions")
                expect(fixed(c) == fixed(source.colors) && tinted.twist.dropFirst() == source.twist.dropFirst(),
                       "\(tag) altered syntax, status, agent or other effort colors")
                expect(c.send == c.mint && plain.renderID != tinted.renderID, "\(tag) did not repaint Send")
                if accent == .theme {
                    expect(plain == source && c.mint == source.colors.mint && tinted.twist == source.twist,
                           "\(tag) replaced the authored accent")
                } else {
                    expect(c.toggle == c.mint && c.accentText == c.mint && tinted.twist[0] == c.mint,
                           "\(tag) missed an accent token")
                }
                for name in modes {
                    let c = tinted.palette
                    func value(_ tone: HelixTone) -> [Double] { rgba(tone, name) }
                    let canvas = value(c.canvas), surface = over(value(c.surface), canvas)
                    let send = over(value(c.send), surface)
                    expect(ratio(over(value(c.sendInk), send), send) >= 4.5, "\(tag) \(name) unreadable Send")
                    checked += 1
                    if accent == .theme { continue }
                    for base in [canvas, over(value(c.sidebar), canvas), surface, over(value(c.well), canvas)] {
                        expect(ratio(over(value(c.accentText), base), base) >= 4.5, "\(tag) \(name) unreadable accent")
                        checked += 1
                    }
                }
            }
        }
        let custom = try HelixThemeFile.read(Data(##"""
            {"light":{"canvas":"#F6F6F6","side":"#DCDCDC","surface":"#DFDFDF","well":"#111111",
                      "alpha":{"side":0.7,"surface":0.5},
                      "contrast":{"canvas":"#080808","side":"#141414","surface":"#222222","well":"#F4F4F4"}}}
            """##.utf8), filename: "opposite-well").style
        let palette = custom.accented(.custom(0xFFFF00), tintSend: true).palette
        for name in [NSAppearance.Name.aqua, .accessibilityHighContrastAqua] {
            let canvas = rgba(palette.canvas, name)
            let backgrounds = [canvas, over(rgba(palette.surface, name), canvas), over(rgba(palette.sidebar, name), canvas)]
            for base in backgrounds {
                expect(ratio(rgba(palette.accentText, name), base) >= 4.5, "an opposite-mode well weakened link contrast")
                checked += 1
            }
        }

        let mixed = try HelixThemeFile.read(Data(##"""
            {"light":{"canvas":"#000000","side":"#FFFFFF","surface":"#767676","well":"#111111"}}
            """##.utf8), filename: "mixed").style
        let c = mixed.accented(.custom(0xFFFF00), tintSend: true).palette
        for name in [NSAppearance.Name.aqua, .accessibilityHighContrastAqua] {
            func check(_ ink: HelixTone, on base: HelixTone, _ label: String) {
                expect(ratio(rgba(ink, name), rgba(base, name)) >= 4.5, "mixed theme has unreadable \(label)")
                checked += 1
            }
            check(c.accentText, on: c.canvas, "chat links")
            check(c.sidebarAccent ?? c.accentText, on: c.sidebar, "sidebar links")
            check(c.surfaceAccent ?? c.accentText, on: c.surface, "composer links")
            check(c.send, on: c.surface, "Send fill")
            check(c.sendInk, on: c.send, "Send")
        }

        let held = HelixAppearance()
        held.style = .gouache
        held.editing = { true }
        held.selection.accent = .preset(.purple)
        held.selection.accentSend = true
        expect(HelixStyle.current == .gouache, "an accent change dismissed an active sheet")
        held.unsavedForm = true
        held.editing = { false }
        held.selection.accent = .custom(0xFEDCBA)
        expect(HelixStyle.current == .gouache, "an accent change discarded an unsaved edit")
        held.unsavedForm = false
        expect(HelixStyle.current == HelixStyle.gouache.accented(.custom(0xFEDCBA), tintSend: true),
               "the latest accent did not apply after the edit")
        expect(held.style == .gouache && held.style.colors.send == HelixStyle.gouache.colors.send,
               "accent overrides leaked into the authored theme")
        defaults.set("#FF0", forKey: HelixAppearance.accentKey)
        held.load(from: defaults)
        expect(held.selection.accent == .theme, "an invalid accent must fall back to Theme Default")
        defaults.removeObject(forKey: HelixAppearance.accentSendKey)
        defaults.removeObject(forKey: HelixAppearance.accentKey)
        return checked
    }

    @MainActor static func files(_ defaults: UserDefaults) throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("helix-themes-\(UUID().uuidString)")
        let folder = root.appendingPathComponent("themes")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        let appearance = HelixAppearance()
        appearance.openThemes(in: folder)
        defer {
            HelixStyle.all = HelixStyle.builtIn
            HelixStyle.current = .instrument
        }
        func write(_ name: String, _ contents: String) throws {
            try Data(contents.utf8).write(to: folder.appendingPathComponent(name + ".json"), options: .atomic)
        }
        try write("day", ##"{ "id":"earl-grey", "name":"Чай", "light":{"canvas":"#FFF1E2","syntax":{"name":"#001122","future":{"key":2}},"twist":["#012345","#FEDCBA"]}, "monoFace":"PT Mono", "texture":"fiber" }"##)
        try write("night", ##"{ "id":"after-dark", "modes":"dark", "dark":{"ink":"#131417","unexpected":"#123456"}, "textFace":"Missing99999", "unsupported":true }"##)
        try write("broken", "{")
        try write("collision", ##"{ "id":"instrument" }"##)
        try write("bad-color", ##"{ "light":{"canvas":"#ZZZZZZ"} }"##)
        appearance.reloadThemes()
        let day = HelixStyle.named("earl-grey"), night = HelixStyle.named("after-dark")
        expect(HelixStyle.all.count == HelixStyle.builtIn.count + 2, "invalid files must not enter the catalog")
        expect(HelixStyle.named("instrument") == .instrument, "custom IDs cannot replace a built-in")
        expect(day.name == "Чай" && day.modes == .light && day.texture == .fiber && day.monoFace == "PT Mono",
               "partial theme properties or Cyrillic name were lost")
        let light = NSAppearance(named: .aqua)!
        expect(abs(rgba(day.palette.syntaxName, .aqua)[1] - 17.0 / 255) < 0.001, "custom syntax color was lost")
        expect(day.twist.count == 2 && appearance.themeNotes.contains { $0.message.contains("syntax.future") },
               "an unknown nested field hid a valid custom palette")
        let dark = NSAppearance(named: .darkAqua)!
        expect(night.palette.composerLine.sample(true) == HelixStyle.instrument.palette.composerLine.sample(true),
               "a missing frame turned an inherited translucent border opaque")
        expect(night.modes == .dark && night.textFace == nil, "missing font should fall back")
        let note = appearance.themeNotes.first { $0.url.lastPathComponent == "night.json" }?.message ?? ""
        for warning in ["4.5:1", "unexpected", "unsupported", "Missing99999"] {
            expect(note.contains(warning), "no warning for \(warning)")
        }
        appearance.selection.light = day.id
        appearance.selection.dark = night.id
        appearance.selection.paired = true
        appearance.save(to: defaults)
        let restored = HelixAppearance()
        restored.load(from: defaults)
        restored.follow(dark)
        expect(restored.style == night, "low-contrast theme cannot be selected in a saved pair")
        restored.follow(light)
        expect(restored.style == day, "custom daytime theme was not restored")
        try write("day", "{")
        appearance.reloadThemes()
        expect(appearance.style == day, "intermediate save replaced the last valid palette")
        appearance.unsavedForm = true
        try write("day", ##"{ "id":"earl-grey", "name":"Чай", "light":{"canvas":"#FFFFFF"} }"##)
        appearance.reloadThemes()
        expect(appearance.style == day, "a same-ID reload replaced a form being edited")
        appearance.unsavedForm = false
        expect(appearance.style.id == day.id && appearance.style.renderID != day.renderID,
               "an edit with the same ID did not invalidate the rendered theme")
        let same = appearance.style.renderID
        appearance.reloadThemes()
        expect(appearance.style.renderID == same, "a no-op reload invalidated the active theme")
        try fm.removeItem(at: folder.appendingPathComponent("day.json"))
        appearance.reloadThemes()
        expect(appearance.style == .instrument && appearance.selection.dark == night.id,
               "deleting a custom theme invalidated the other half of the pair")
        let imported = root.appendingPathComponent("ocean.json")
        try Data(##"{ "id":"ocean", "name":"Ocean", "corner":"cut", "mark":"bar" }"##.utf8).write(to: imported)
        try appearance.importTheme(from: imported)
        expect(HelixStyle.named("ocean").corner == .cut, "import did not add the theme")
        do {
            try appearance.importTheme(from: imported)
            failures.append("a second import overwrote the original")
        } catch { }
        let one = try appearance.duplicateTheme(), two = try appearance.duplicateTheme()
        expect(one != two && fm.fileExists(atPath: one.path), "duplicate overwrote an existing theme")
        let hidden = root.appendingPathComponent(".sea.json")
        try Data(##"{ "id":".sea", "name":"Sea" }"##.utf8).write(to: hidden)
        try appearance.importTheme(from: hidden)
        expect(HelixStyle.named(".sea").name == "Sea", "an imported hidden file stayed invisible")
        try write("visible", ##"{ "id":".marine", "name":"Marine" }"##)
        appearance.reloadThemes()
        appearance.style = .named(".marine")
        let duplicated = try appearance.duplicateTheme()
        expect(!duplicated.lastPathComponent.hasPrefix(".") && HelixStyle.all.contains { $0.name == "Marine Copy" },
               "a dot-prefixed ID produced a hidden duplicate")
        try write("z", ##"{ "id":"mine", "name":"Original" }"##)
        appearance.reloadThemes()
        try write("a", ##"{ "id":"mine", "name":"Later Copy" }"##)
        appearance.reloadThemes()
        let firstChoice = HelixStyle.named("mine").name
        HelixAppearance().openThemes(in: folder)
        expect(HelixStyle.named("mine").name == firstChoice && firstChoice == "Instrument",
               "an ambiguous ID selected a different file after restarting")
        let pinned = try HelixThemeFile.read(Data(##"""
            { "light": { "output":"#444444", "contrast":{"output":"#444444"}, "alpha":{"machine":0.6} } }
            """##.utf8), filename: "pinned").style
        let exported = try HelixThemeFile(pinned, id: "copy", name: "Copy").data()
        let copy = try HelixThemeFile.read(exported, filename: "copy").style
        expect(pinned.palette.output.sample(false, contrast: true) == copy.palette.output.sample(false, contrast: true),
               "duplicating a theme changed its explicit high-contrast color")
        expect(abs(pinned.palette.machine.sample(false).alpha - 0.6) < 0.001, "a secondary color lost its opacity")
        for original in HelixStyle.builtIn {
            let file = HelixThemeFile(original, id: original.id + "-copy", name: original.name)
            let copy = try HelixThemeFile.read(file.data(), filename: "copy")
            let style = copy.style
            expect(copy.warnings.isEmpty, "\(original.id) copy: \(copy.warnings)")
            expect(style.modes == original.modes && style.headFace == original.headFace &&
                style.textFace == original.textFace && style.monoFace == original.monoFace &&
                style.mark == original.mark && style.decor == original.decor && style.texture == original.texture &&
                style.lift?.x == original.lift?.x && style.echo.count == original.echo.count &&
                style.corner == original.corner && style.strandDash == original.strandDash &&
                style.strand == original.strand && style.turn == original.turn, "\(original.id) lost style information")
            for dark in [false, true] where style.modes == .both || (style.modes == .dark) == dark {
                for high in [false, true] {
                    let name: NSAppearance.Name = dark ? (high ? .accessibilityHighContrastDarkAqua : .darkAqua)
                        : (high ? .accessibilityHighContrastAqua : .aqua)
                    let tokens = zip(Mirror(reflecting: original.palette).children, Mirror(reflecting: style.palette).children)
                    for (a, b) in tokens {
                        if a.label == "sidebarAccent" || a.label == "surfaceAccent" { continue }
                        guard let expected = a.value as? HelixTone, let actual = b.value as? HelixTone else {
                            failures.append("A palette role has no sample")
                            continue
                        }
                        let equal = expected.sample(name) == actual.sample(name)
                        expect(equal, "\(style.id) changed \(a.label ?? "color") in \(name.rawValue)")
                    }
                }
            }
        }
    }

    @MainActor static func main() throws {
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
                let colors = style.palette
                func value(_ color: HelixTone) -> [Double] { rgba(color, name) }
                func check(_ label: String, _ text: HelixTone, on surface: [Double]) {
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
        expect(fresh.selection.accent == .theme && !fresh.selection.accentSend, "accent overrides must be opt-in")
        checked += try accents(defaults)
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
            let dark = name == .darkAqua || name == .accessibilityHighContrastDarkAqua
            pair.follow(NSAppearance(named: name) ?? NSAppearance(named: dark ? .darkAqua : .aqua)!)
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
        try files(defaults)
        sync(defaults)
        defaults.removePersistentDomain(forName: suite)

        guard failures.isEmpty else {
            print(failures.joined(separator: "\n"))
            exit(1)
        }
        print("themes: \(checked) contrast pairs, Cyrillic glyphs, persistence and theme files passed")
    }

    @MainActor static func sync(_ defaults: UserDefaults) {
        let app = HelixAppearance()
        app.selection = .init(paired: true, light: "washi", dark: "phosphor")
        let sync = HelixAppearanceSync(app, defaults: defaults)
        sync.receive(["revision": 0])
        var value = sync.nextUpdate() ?? [:]
        expect(value["theme"] as? String == "washi" && value["paired"] as? Bool == true,
               "an old config did not adopt the active system pair")
        value["revision"] = 1
        sync.receive(value)
        expect(sync.nextUpdate() == nil, "the interface echoed a saved preference")

        app.selection.accent = .preset(.pink)
        let local = sync.nextUpdate() ?? [:]
        expect(Set(local.keys) == ["revision", "accent"], "an accent choice overwrote other settings")
        value["revision"] = 2
        value["mode"] = "dark"
        sync.receive(value)
        let retry = sync.nextUpdate() ?? [:]
        expect(app.selection.paired && app.style == .phosphor && retry["theme"] as? String == "phosphor"
               && retry["accent"] as? String == "pink" && retry["mode"] == nil,
               "a simultaneous mode change dropped the local accent or the pair")
        value.merge(retry) { _, new in new }
        value["revision"] = 3
        sync.receive(value, replyTo: 2)
        expect(sync.nextUpdate() == nil, "the second half of the pair did not settle")

        app.selection.accentSend = true
        let restored = HelixAppearance()
        restored.load(from: defaults)
        let resumed = HelixAppearanceSync(restored, defaults: defaults)
        resumed.receive(value)
        expect(resumed.nextUpdate()?["accent_send"] as? Bool == true, "quit lost a pending Send change")
        restored.unsavedForm = true
        value.merge(["revision": 4, "theme": "ledger", "paired": false,
                     "accent": "#FFFF00", "accent_send": true]) { _, new in new }
        resumed.receive(value)
        expect(restored.style.id == "phosphor" && !restored.selection.paired,
               "the service dismissed a form or left a direct theme paired")
        restored.unsavedForm = false
        expect(restored.style == .ledger && restored.selection.accent == .custom(0xFFFF00)
               && restored.selection.dark == "phosphor" && resumed.nextUpdate() == nil,
               "the service selection did not apply or lost the saved pair")
    }
}
