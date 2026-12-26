import AppKit
import SwiftUI

/// Only the presence of an unsaved inline edit crosses the view boundary.
struct HelixUnsavedForm: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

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
    static let pairKey = "HelixMatchSystemThemes"
    static let lightKey = "HelixLightStyle"
    static let darkKey = "HelixDarkStyle"

    /// Publish the mode and both sides together. A direct choice leaves the
    /// pair intact for the next time the user turns matching on.
    struct Selection: Equatable {
        var mode = HelixTheme.system
        var single = HelixStyle.instrument.id
        var paired = false
        var light = HelixStyle.instrument.id
        var dark = HelixStyle.instrument.id
        var systemDark = false

        var style: HelixStyle {
            guard paired else { return .named(single) }
            return mode == .dark || (mode == .system && systemDark) ? .named(dark) : .named(light)
        }

        mutating func matchSystem(_ enabled: Bool) {
            if enabled { mode = .system }
            paired = enabled
        }

        mutating func choose(_ choice: HelixStyle) {
            single = choice.id
            paired = false
        }

        @MainActor func save(to defaults: UserDefaults) {
            defaults.set(mode.rawValue, forKey: HelixAppearance.themeKey)
            defaults.set(single, forKey: HelixAppearance.styleKey)
            defaults.set(paired, forKey: HelixAppearance.pairKey)
            defaults.set(light, forKey: HelixAppearance.lightKey)
            defaults.set(dark, forKey: HelixAppearance.darkKey)
        }
    }

    /// Freeze the style itself. The catalog can change while an editor is open.
    struct Display: Equatable {
        var style = HelixStyle.instrument
        var mode = HelixTheme.system
        var paired = false

        /// Even a dark-only member must leave the app following macOS.
        var appearance: NSAppearance? { paired ? mode.appearance : mode.appearance(in: style) }
    }

    @Published var icon = HelixDockIcon.white
    @Published var typography = HelixTypography()
    @Published var selection = Selection() {
        didSet { applySelection() }
    }
    @Published private(set) var displayed = Display()
    var editing: () -> Bool = { false }
    var unsavedForm = false {
        didSet { if !unsavedForm { resumeIfNeeded() } }
    }
    private var pending = false

    func resumeIfNeeded() {
        if pending { applySelection() }
    }

    private func applySelection() {
        let next = Display(style: selection.style, mode: selection.mode, paired: selection.paired)
        // A new style rebuilds the AppKit views. Keep the old one mounted
        // while a sheet or input method owns text, and apply only the last choice.
        pending = next.style != displayed.style && (unsavedForm || editing())
        guard !pending else { return }
        HelixStyle.current = next.style
        if displayed != next { displayed = next }
    }

    var theme: HelixTheme {
        get { selection.mode }
        set { selection.mode = newValue }
    }
    var style: HelixStyle {
        get { displayed.style }
        set { selection.choose(newValue) }
    }
    var availableModes: HelixStyle.Modes { selection.paired ? .both : style.modes }

    func follow(_ appearance: NSAppearance) {
        let dark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        if selection.systemDark != dark { selection.systemDark = dark }
    }

    func load(from defaults: UserDefaults) {
        icon = HelixDockIcon(rawValue: defaults.string(forKey: Self.iconKey) ?? "") ?? .white
        let single = HelixStyle.named(defaults.string(forKey: Self.styleKey))
        let light = HelixStyle.named(defaults.string(forKey: Self.lightKey) ?? single.id)
        let dark = HelixStyle.named(defaults.string(forKey: Self.darkKey) ?? single.id)
        selection = Selection(
            mode: HelixTheme(rawValue: defaults.string(forKey: Self.themeKey) ?? "") ?? .system,
            single: single.id, paired: defaults.bool(forKey: Self.pairKey),
            light: light.modes == .dark ? HelixStyle.instrument.id : light.id,
            dark: dark.modes == .light ? HelixStyle.instrument.id : dark.id,
            systemDark: selection.systemDark)
    }

    func save(to defaults: UserDefaults) {
        defaults.set(icon.rawValue, forKey: Self.iconKey)
        selection.save(to: defaults)
    }
}
