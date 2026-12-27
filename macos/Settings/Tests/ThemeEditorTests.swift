import AppKit
import SwiftUI

@main @MainActor
struct ThemeEditorTests {
    static func main() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("helix-editor-\(UUID().uuidString)")
        let folder = root.appendingPathComponent("themes")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer {
            try? FileManager.default.removeItem(at: root)
            ThemeTransfer.board.releaseGlobally()
        }

        // The filename can be independent of the ID. Preserve unedited fields,
        // including those introduced by a newer version of Helix.
        let source = folder.appendingPathComponent("untitled.json")
        let json = ##"""
        {
            "id": "tide", "name": "Tide", "future": true,
            "light": {"mint": "#113355", "syntax": {"future": {"n": 3}}},
            "dark": {"mint": "#CCEEFF", "alpha": {"bubble": 0.25}},
            "echo": [{"x": 1, "y": 2, "color":"#000000", "future": "offset"}]
        }
        """##
        let target = root.appendingPathComponent("original.json")
        try Data(json.utf8).write(to: target)
        try FileManager.default.createSymbolicLink(at: source, withDestinationURL: target)
        let appearance = HelixAppearance()
        appearance.openThemes(in: folder)
        appearance.selection.light = "tide"
        appearance.selection.paired = true
        let original = try appearance.currentThemeSource()
        var draft = original.file
        draft.name = "Ocean"
        draft.setSwatch(Color(nsColor: HelixTone.srgb(0xC0FFEE)), key: "keyword", dark: false)
        draft.setSwatch(Color(nsColor: HelixTone.srgb(0x234567)), key: "mint", dark: true)
        try appearance.saveTheme(draft, editing: original)
        precondition(appearance.selection.paired && appearance.style.name == "Ocean")
        let edited = try Data(contentsOf: target)
        let destination = try FileManager.default.destinationOfSymbolicLink(atPath: source.path)
        precondition(destination == target.path)
        let object = try JSONSerialization.jsonObject(with: edited) as! [String: Any]
        let light = object["light"] as! [String: Any]
        let dark = object["dark"] as! [String: Any]
        let syntax = light["syntax"] as! [String: Any]
        precondition(object["future"] as? Bool == true && syntax["future"] as? [String: Int] == ["n": 3])
        precondition((object["echo"] as? [[String: Any]])?.first?["future"] as? String == "offset")
        precondition(light["mint"] as? String == "#113355" && syntax["keyword"] as? String == "#C0FFEE")
        precondition(dark["mint"] as? String == "#234567" && dark["alpha"] as? [String: Double] == ["bubble": 0.25])

        // An externally replaced file must survive a stale editor's Save.
        do {
            try appearance.saveTheme(original.file, editing: original)
            preconditionFailure("Stale theme edit overwrote a newer save")
        } catch is HelixThemeFile.Problem {}

        // A pasted copy activates immediately and cannot overwrite the original.
        _ = try ThemeTransfer.copy(appearance.exportedTheme())
        _ = try ThemeTransfer.paste(into: appearance)
        precondition(!appearance.selection.paired && appearance.style.id == "tide-copy")
        let reread = try Data(contentsOf: source)
        precondition(edited == reread)
        let files = try FileManager.default.contentsOfDirectory(atPath: folder.path).sorted()
        precondition(files == ["tide-copy.json", "untitled.json"])

        for invalid in [#"{"id":"../unsafe"}"#, #"{"name":"line\u0001break"}"#, #"{"unrelated":true}"#] {
            _ = try ThemeTransfer.copy(Data(invalid.utf8))
            do {
                _ = try ThemeTransfer.paste(into: appearance)
                preconditionFailure("Invalid clipboard content installed a theme")
            } catch is HelixThemeFile.Problem {}
        }
        let existing = try FileManager.default.contentsOfDirectory(atPath: folder.path).sorted()
        precondition(existing == files && appearance.style.id == "tide-copy")
        print("Theme editor preserved custom files and validated clipboard changes.")
    }
}
