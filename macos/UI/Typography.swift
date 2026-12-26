import AppKit
import CoreText
import os
import SwiftUI

/// Chat text size is independent of the layout of sidebars and controls.
struct HelixTypography: Hashable {
    static let normal = 14
    static let sizes = 13...22
    var size = CGFloat(normal)
    var system = false
    var soften = false
    /// The theme's faces. The System choice overrides the text face.
    var face: String?
    var head: String?
    var headScale: CGFloat = 1
    var mono: String?

    func themed(_ style: HelixStyle) -> HelixTypography {
        var type = self
        (type.face, type.head, type.mono, type.headScale) = (style.textFace, style.headFace, style.monoFace, style.headScale)
        return type
    }

    /// These process-local faces also cover the native AppKit message editor.
    static func register(in directory: URL?) {
        guard let directory else { return }
        for file in ["InterVariable.ttf", "InterVariable-Italic.ttf"] {
            CTFontManagerRegisterFontsForURL(directory.appendingPathComponent(file) as CFURL, .process, nil)
        }
    }

    static let available = NSFont(name: "InterVariable", size: CGFloat(normal)) != nil
    private var inter: Bool { !system && face == nil && Self.available }
    private var themed: String? { system ? nil : face }

    private func familyFont(_ family: String, _ points: CGFloat, strong: Bool, italic: Bool) -> NSFont? {
        NSFontManager.shared.font(withFamily: family, traits: italic ? .italicFontMask : [],
                                  weight: strong ? 9 : 5, size: points)
    }

    func code(_ points: CGFloat) -> Font {
        mono.map { .custom($0, fixedSize: points) } ?? .system(size: points, design: .monospaced)
    }

    /// Use the same optical size for prose, emphasis and the native editor.
    /// In Retina dark mode, soften only emphasis. Keep prose and table cells
    /// at Inter Regular even at small sizes.
    private func readingFont(_ points: CGFloat, strong: Bool = false, italic: Bool = false) -> NSFont {
        let key = FaceKey(type: self, points: points, strong: strong, italic: italic)
        return Self.faces.withLockUnchecked { faces in
            if let known = faces[key] { return known }
            let font = makeReadingFont(points, strong: strong, italic: italic)
            if faces.count > 256 { faces = [:] }
            faces[key] = font
            return font
        }
    }

    private struct FaceKey: Hashable {
        let type: HelixTypography
        let points: CGFloat
        let strong, italic: Bool
    }

    /// Building a variable face for every text costs more than measuring it.
    private static let faces = OSAllocatedUnfairLock<[FaceKey: NSFont]>(uncheckedState: [:])

    private func makeReadingFont(_ points: CGFloat, strong: Bool, italic: Bool) -> NSFont {
        if let themed, let font = familyFont(themed, points, strong: strong, italic: italic) { return font }
        let name = italic ? "InterVariableItalic" : "InterVariable"
        guard inter, let base = NSFont(name: name, size: points) else {
            let font = NSFont.systemFont(ofSize: points, weight: strong ? .semibold : .regular)
            return italic ? NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask) : font
        }
        let weight = strong ? (soften ? 555 : 600) : 400
        let descriptor = base.fontDescriptor.addingAttributes([
            .variation: [
                NSNumber(value: 0x77676874): NSNumber(value: weight), // wght
                NSNumber(value: 0x6F70737A): NSNumber(value: 25)      // opsz
            ]
        ])
        return NSFont(descriptor: descriptor, size: points) ?? base
    }

    /// The same faces for text that AppKit draws.
    func native(_ points: CGFloat, strong: Bool = false, italic: Bool = false) -> NSFont {
        readingFont(points, strong: strong, italic: italic)
    }

    func nativeHeading(_ points: CGFloat) -> NSFont {
        if !system, let head, let font = familyFont(head, points * headScale, strong: true, italic: false) { return font }
        return readingFont(points, strong: true)
    }

    func nativeCode(_ points: CGFloat, strong: Bool = false) -> NSFont {
        if let mono, let font = NSFont(name: mono, size: points) {
            return strong ? NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask) : font
        }
        return .monospacedSystemFont(ofSize: points, weight: strong ? .semibold : .regular)
    }

    var editor: NSFont { readingFont(size) }
    var body: Font { Font(editor) }
    var leading: CGFloat { (size * 0.4).rounded() }
    var tableSize: CGFloat { max(13, size - 0.5) }
    var monoSize: CGFloat { max(12, size - 1) }

    func regular(_ points: CGFloat) -> Font {
        if let themed { return .custom(themed, fixedSize: points) }
        return inter ? .custom("InterVariable", fixedSize: points) : .system(size: points)
    }

    func medium(_ points: CGFloat) -> Font {
        if let themed { return .custom(themed, fixedSize: points).weight(.medium) }
        return inter ? .custom("InterVariable-Medium", fixedSize: points) : .system(size: points, weight: .medium)
    }

    func heading(_ points: CGFloat) -> Font {
        if !system, let head, let font = familyFont(head, points * headScale, strong: true, italic: false) { return Font(font) }
        return Font(readingFont(points, strong: true))
    }

    func tableFont(header: Bool) -> NSFont {
        readingFont(tableSize, strong: header)
    }

    /// SwiftUI cannot derive bold and italic descriptors reliably from an
    /// arbitrary variable weight. Preserve links, inline code and citation runs.
    func styled(_ content: AttributedString, at points: CGFloat) -> AttributedString {
        var result = content
        for run in content.runs {
            guard var intent = run.inlinePresentationIntent else { continue }
            let strong = intent.contains(.stronglyEmphasized)
            let italic = intent.contains(.emphasized)
            if intent.contains(.code) {
                let font = code(max(12, points * 0.9))
                result[run.range].font = strong ? font.weight(.semibold) : font
                result[run.range].backgroundColor = .helixLine
            } else if (inter || themed != nil) && (strong || italic) {
                result[run.range].font = Font(readingFont(points, strong: strong, italic: italic))
            } else { continue }
            intent.remove([.code, .stronglyEmphasized, .emphasized])
            result[run.range].inlinePresentationIntent = intent
        }
        return result
    }
}

private enum HelixTypeKey: EnvironmentKey {
    static let defaultValue = HelixTypography()
}

extension EnvironmentValues {
    var helixType: HelixTypography {
        get { self[HelixTypeKey.self] }
        set { self[HelixTypeKey.self] = newValue }
    }
}
