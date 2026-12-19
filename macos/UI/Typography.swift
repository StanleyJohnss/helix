import AppKit
import CoreText
import SwiftUI

/// Chat text size is independent of the layout of sidebars and controls.
struct HelixTypography: Equatable {
    static let normal = 15
    static let sizes = 13...22
    var size = CGFloat(normal)
    var system = false
    var soften = false

    /// These process-local faces also cover the native AppKit message editor.
    static func register(in directory: URL?) {
        guard let directory else { return }
        for file in ["InterVariable.ttf", "InterVariable-Italic.ttf"] {
            CTFontManagerRegisterFontsForURL(directory.appendingPathComponent(file) as CFURL, .process, nil)
        }
    }

    static let available = NSFont(name: "InterVariable", size: 15) != nil
    private var inter: Bool { !system && Self.available }
    private var lighter: Bool { inter && soften && size >= 15 }

    var editor: NSFont {
        guard inter, let regular = NSFont(name: "InterVariable", size: size) else {
            return NSFont.systemFont(ofSize: size)
        }
        guard lighter else { return regular }
        // The OpenType 'wght' axis is expressed as a four-byte tag.
        let descriptor = regular.fontDescriptor.addingAttributes([
            .variation: [NSNumber(value: 0x77676874): NSNumber(value: 365)]
        ])
        return NSFont(descriptor: descriptor, size: size) ?? regular
    }

    var body: Font { lighter ? Font(editor) : regular(size) }
    var leading: CGFloat { (size * 0.3).rounded(.toNearestOrAwayFromZero) }
    var tableSize: CGFloat { max(13, size - 1) }
    var monoSize: CGFloat { max(12, size - 1.5) }

    func regular(_ points: CGFloat) -> Font {
        inter ? .custom("InterVariable", fixedSize: points) : .system(size: points)
    }

    func medium(_ points: CGFloat) -> Font {
        inter ? .custom("InterVariable-Medium", fixedSize: points) : .system(size: points, weight: .medium)
    }

    func heading(_ points: CGFloat) -> Font {
        inter ? .custom("InterVariable-SemiBold", fixedSize: points) : .system(size: points, weight: .semibold)
    }

    func tableFont(header: Bool) -> NSFont {
        if inter, let font = NSFont(name: header ? "InterVariable-Medium" : "InterVariable", size: tableSize) {
            return font
        }
        return NSFont.systemFont(ofSize: tableSize, weight: header ? .medium : .regular)
    }

    /// SwiftUI cannot derive bold and italic descriptors reliably from an
    /// arbitrary variable weight. Preserve links, inline code and citation runs.
    func styled(_ content: AttributedString, at points: CGFloat) -> AttributedString {
        guard inter else { return content }
        var result = content
        for run in content.runs {
            guard var intent = run.inlinePresentationIntent, !intent.contains(.code) else { continue }
            let strong = intent.contains(.stronglyEmphasized)
            let italic = intent.contains(.emphasized)
            guard strong || italic else { continue }
            let face = (italic ? "InterVariableItalic" : "InterVariable") + (strong ? "-SemiBold" : "")
            intent.remove([.stronglyEmphasized, .emphasized])
            result[run.range].inlinePresentationIntent = intent
            result[run.range].font = .custom(face, fixedSize: points)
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
