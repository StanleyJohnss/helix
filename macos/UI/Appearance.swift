import AppKit
import SwiftUI

/// Light, dark or following the Mac. A theme with one mode overrides it
/// without changing the stored choice.
enum HelixTheme: String, CaseIterable {
    case system, light, dark

    var appearance: NSAppearance? { named(nil) }

    func appearance(in style: HelixStyle) -> NSAppearance? { named(style.forced) }

    private func named(_ forced: NSAppearance.Name?) -> NSAppearance? {
        let highContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
        let light: NSAppearance.Name = highContrast ? .accessibilityHighContrastAqua : .aqua
        let dark: NSAppearance.Name = highContrast ? .accessibilityHighContrastDarkAqua : .darkAqua
        if let forced { return NSAppearance(named: forced == .aqua ? light : dark) }
        switch self {
        case .system: return nil
        case .light: return NSAppearance(named: light)
        case .dark: return NSAppearance(named: dark)
        }
    }
}

enum HelixDockIcon: String, CaseIterable {
    case white, black

    private static let original = Bundle.main.url(forResource: "Helix", withExtension: "icns")
        .flatMap { NSImage(contentsOf: $0) }
    private static let dark = Bundle.main.url(forResource: "helixCoilBlack", withExtension: "png")
        .flatMap { NSImage(contentsOf: $0) }

    var image: NSImage? { self == .white ? Self.original : Self.dark }
}

/// The View menu and Settings edit the same in-process preferences. The
/// application decides when to read and write them, which keeps fixture builds
/// isolated.
@MainActor
final class HelixAppearance: ObservableObject {
    static let themeKey = "HelixTheme"
    static let iconKey = "HelixDockIcon"
    static let styleKey = "HelixStyle"

    @Published var icon = HelixDockIcon.white
    @Published var typography = HelixTypography()
    @Published var theme = HelixTheme.system
    @Published var style = HelixStyle.instrument {
        didSet { HelixStyle.current = style }
    }

    func load(from defaults: UserDefaults) {
        icon = HelixDockIcon(rawValue: defaults.string(forKey: Self.iconKey) ?? "") ?? .white
        theme = HelixTheme(rawValue: defaults.string(forKey: Self.themeKey) ?? "") ?? .system
        style = HelixStyle.named(defaults.string(forKey: Self.styleKey))
    }

    func save(to defaults: UserDefaults) {
        defaults.set(icon.rawValue, forKey: Self.iconKey)
        defaults.set(theme.rawValue, forKey: Self.themeKey)
        defaults.set(style.id, forKey: Self.styleKey)
    }
}
