import AppKit
import Combine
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
    static let accentKey = "HelixAccent"
    static let accentSendKey = "HelixAccentSend"
    static let pairKey = "HelixMatchSystemThemes"
    static let lightKey = "HelixLightStyle"
    static let darkKey = "HelixDarkStyle"

    /// Publish the mode and both sides together. A direct choice leaves the
    /// pair intact for the next time the user turns matching on.
    struct Selection: Equatable {
        var mode = HelixTheme.system
        var accent = HelixAccent.theme
        var accentSend = false
        var single = HelixStyle.instrument.id
        var paired = false
        var light = HelixStyle.instrument.id
        var dark = HelixStyle.instrument.id
        var systemDark = false
        var libraryRevision = 0

        @MainActor var style: HelixStyle {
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
            defaults.set(accent.rawValue, forKey: HelixAppearance.accentKey)
            defaults.set(accentSend, forKey: HelixAppearance.accentSendKey)
            defaults.set(single, forKey: HelixAppearance.styleKey)
            defaults.set(paired, forKey: HelixAppearance.pairKey)
            defaults.set(light, forKey: HelixAppearance.lightKey)
            defaults.set(dark, forKey: HelixAppearance.darkKey)
        }
    }

    /// Freeze the style itself. The catalog can change while an editor is open.
    struct Display: Equatable {
        var source = HelixStyle.instrument
        var style = HelixStyle.instrument
        var mode = HelixTheme.system
        var paired = false

        /// Even a dark-only member must leave the app following macOS.
        var appearance: NSAppearance? { paired ? mode.appearance : mode.appearance(in: style) }
    }

    private var themeFolder: URL?
    private var files: [URL: ThemeSource] = [:]
    private var fileIDs = Set<String>()
    private var watches: [ThemeWatch] = []
    private var pendingReload: Task<Void, Never>?
    @Published private(set) var themeNotes: [ThemeNote] = []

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
    private var systemColors: AnyCancellable?

    init() {
        systemColors = NotificationCenter.default.publisher(for: NSColor.systemColorsDidChangeNotification)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self, self.selection.accent == .system else { return }
                self.applySelection()
            }
    }

    func resumeIfNeeded() {
        // Window updates continue while a sheet is open. Wait for it to
        // close before recalculating all four contrast variants.
        if pending && !unsavedForm && !editing() { applySelection() }
    }

    private func applySelection() {
        let source = selection.style
        let next = Display(source: source, style: source.accented(selection.accent, tintSend: selection.accentSend),
                           mode: selection.mode, paired: selection.paired)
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
        get { displayed.source }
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
            accent: HelixAccent(rawValue: defaults.string(forKey: Self.accentKey) ?? "") ?? .theme,
            accentSend: defaults.bool(forKey: Self.accentSendKey),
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

/// A directory source sees renames and atomic saves. A source on each file
/// also sees editors that write through an existing descriptor.
private final class ThemeWatch {
    private let source: DispatchSourceFileSystemObject

    init?(_ url: URL, changed: @escaping @MainActor () -> Void) {
        let descriptor = open(url.path, O_EVTONLY | O_CLOEXEC)
        guard descriptor >= 0 else { return nil }
        source = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: descriptor, eventMask: [.write, .extend, .rename, .delete, .revoke, .attrib], queue: .main)
        source.setEventHandler { MainActor.assumeIsolated { changed() } }
        source.setCancelHandler { close(descriptor) }
        source.resume()
    }

    deinit { source.cancel() }
}

extension HelixAppearance {
    struct ThemeNote: Equatable, Identifiable {
        let url: URL
        let message: String
        var id: URL { url }
    }

    /// A sheet keeps its own source and target even if the agent changes the
    /// selection, or a watched file is replaced, while the sheet is open.
    struct ThemeSource {
        let url: URL
        let data: Data
        let file: HelixThemeFile
        let style: HelixStyle
        let warnings: [String]

        func verify() throws {
            guard try Data(contentsOf: url) == data else {
                throw HelixThemeFile.Problem("The theme changed on disk. Reopen it to use the latest version.")
            }
        }
    }

    /// The application supplies a separate folder for smoke tests. Standalone
    /// panels and the other Swift checks never look in the user's home folder.
    func openThemes(in directory: URL) {
        themeFolder = directory
        reloadThemes()
    }

    private func scheduleReload() {
        pendingReload?.cancel()
        pendingReload = Task { [weak self] in
            // Coalesce a save's create, write and rename notifications.
            do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
            self?.reloadThemes()
        }
    }

    func reloadThemes() {
        guard let folder = themeFolder else { return }
        let manager = FileManager.default
        var notes: [ThemeNote] = []
        var observed: [ThemeWatch] = []
        func watch(_ url: URL) {
            if let watch = ThemeWatch(url, changed: { [weak self] in self?.scheduleReload() }) {
                observed.append(watch)
            } else {
                notes.append(.init(url: url, message: "Reopen Appearance to reload changes to this file."))
            }
        }
        var urls: [URL] = []
        if manager.fileExists(atPath: folder.path) {
            watch(folder)
            do {
                urls = try manager.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)
                    .filter { $0.pathExtension.lowercased() == "json" }
                    .sorted { $0.lastPathComponent < $1.lastPathComponent }
            } catch {
                // An inaccessible folder is not the same thing as a deletion.
                themeNotes = [.init(url: folder, message: error.localizedDescription)]
                watches = observed
                return
            }
        } else {
            // Do not create a directory just for opening the app. Reattach
            // when the folder (or its parent) appears again.
            var parent = folder.deletingLastPathComponent()
            while !manager.fileExists(atPath: parent.path), parent.path != "/" { parent.deleteLastPathComponent() }
            let next = folder.pathComponents.dropFirst(parent.pathComponents.count).first
            if let next, let watch = ThemeWatch(parent, changed: { [weak self] in
                if manager.fileExists(atPath: parent.appendingPathComponent(next).path)
                    || !manager.fileExists(atPath: parent.path) { self?.scheduleReload() }
            }) { observed.append(watch) }
        }

        var loaded: [URL: ThemeSource] = [:]
        for url in urls {
            let previous = files[url]
            let item: ThemeSource
            do {
                guard try url.resolvingSymlinksInPath().resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true
                else { continue }
                watch(url)
                let data = try Data(contentsOf: url)
                if let previous, previous.data == data {
                    item = previous
                } else {
                    let read = try HelixThemeFile.read(data, filename: url.deletingPathExtension().lastPathComponent)
                    item = ThemeSource(url: url, data: data, file: read.file, style: read.style, warnings: read.warnings)
                }
            } catch {
                // A partial write keeps the last good theme and its selection.
                let kept = previous == nil ? "" : " The last working version is still in use."
                notes.append(.init(url: url, message: error.localizedDescription + kept))
                guard let previous else { continue }
                item = previous
            }
            loaded[url] = item
            if !item.warnings.isEmpty, notes.last?.url != url {
                notes.append(.init(url: url, message: item.warnings.joined(separator: " ")))
            }
        }
        // An ambiguous ID must resolve the same way after a restart.
        let reserved = Set(HelixStyle.builtIn.map { $0.id.lowercased() })
        let groups = Dictionary(grouping: loaded.values) { $0.style.id.lowercased() }
        fileIDs = reserved.union(groups.keys)
        for url in urls {
            guard let id = loaded[url]?.style.id else { continue }
            let key = id.lowercased()
            if reserved.contains(key) || groups[key]?.count != 1 {
                notes.append(.init(url: url, message: "The ID “\(id)” is already in use. Choose a different ID."))
                loaded.removeValue(forKey: url)
            }
        }
        watches = observed
        files = loaded
        if themeNotes != notes { themeNotes = notes }
        let catalog = HelixStyle.builtIn + urls.compactMap { loaded[$0]?.style }
        guard catalog != HelixStyle.all else { return }
        HelixStyle.all = catalog
        var next = selection
        next.single = HelixStyle.named(next.single).id
        let day = HelixStyle.named(next.light), night = HelixStyle.named(next.dark)
        next.light = day.modes == .dark ? HelixStyle.instrument.id : day.id
        next.dark = night.modes == .light ? HelixStyle.instrument.id : night.id
        next.libraryRevision += 1
        selection = next
    }

    func themesDirectory() throws -> URL {
        guard let folder = themeFolder else { throw HelixThemeFile.Problem("The themes folder is unavailable.") }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    private func available(_ id: String) -> Bool {
        guard !fileIDs.contains(id.lowercased()) else { return false }
        guard let folder = themeFolder else { return true }
        let file = folder.appendingPathComponent(Self.visibleName(id + ".json"))
        return !FileManager.default.fileExists(atPath: file.path)
    }

    private func copyIdentity(_ style: HelixStyle) -> (id: String, name: String) {
        var n = 1
        while true {
            let id = style.id + "-copy" + (n == 1 ? "" : "-\(n)")
            if available(id) {
                return (id, style.name + " Copy" + (n == 1 ? "" : " \(n)"))
            }
            n += 1
        }
    }

    func duplicateTheme() throws -> URL {
        let style = selection.style
        let copy = copyIdentity(style)
        let file = try themesDirectory().appendingPathComponent(Self.visibleName(copy.id + ".json"))
        try HelixThemeFile(style, id: copy.id, name: copy.name).data().write(to: file, options: .withoutOverwriting)
        reloadThemes()
        return file
    }

    func exportedTheme() throws -> Data {
        // Built-in IDs are reserved on any other Mac as well.
        let style = selection.style
        let target = style.revision == nil ? copyIdentity(style) : (id: style.id, name: style.name)
        return try HelixThemeFile(style, id: target.id, name: target.name).data()
    }

    private static func visibleName(_ name: String) -> String {
        name.hasPrefix(".") ? "theme" + name : name
    }

    func currentThemeSource() throws -> ThemeSource {
        let id = selection.style.id
        guard let source = files.values.first(where: { $0.style.id == id }) else {
            throw HelixThemeFile.Problem("Select a custom theme first.")
        }
        return source
    }

    func newThemeID(for name: String) -> String {
        let words = name.lowercased().components(separatedBy: CharacterSet.alphanumerics.inverted)
        let slug = words.filter { !$0.isEmpty }.joined(separator: "-")
        let stem = slug.isEmpty ? "custom" : slug
        var id = stem, n = 1
        while !available(id) {
            n += 1
            id = "\(stem)-\(n)"
        }
        return id
    }

    func pasteTheme(_ data: Data) throws {
        let read = try HelixThemeFile.read(data, filename: "pasted-theme", requireThemeFields: true)
        var file = read.file
        if file.id == nil {
            file.id = newThemeID(for: read.style.name)
        } else if !available(read.style.id) {
            let copy = copyIdentity(read.style)
            file.id = copy.id
            file.name = copy.name
        }
        try installTheme(file.data(updating: data, from: read.file))
    }

    func saveTheme(_ file: HelixThemeFile, editing source: ThemeSource?) throws {
        guard let source else { return try installTheme(file.data()) }
        let data = try file.data(updating: source.data, from: source.file)
        let read = try HelixThemeFile.read(data, filename: source.style.id)
        guard read.style.id == source.style.id else { throw HelixThemeFile.Problem("Keep the original theme ID when editing.") }
        try source.verify()
        try data.write(to: source.url.resolvingSymlinksInPath(), options: .atomic)
        reloadThemes()
    }

    private func installTheme(_ data: Data) throws {
        let read = try HelixThemeFile.read(data, filename: "")
        let id = read.style.id
        guard !fileIDs.contains(id.lowercased()) else {
            throw HelixThemeFile.Problem("The ID “\(id)” is already in use. Choose a different ID.")
        }
        let url = try themesDirectory().appendingPathComponent(Self.visibleName(id + ".json"))
        try data.write(to: url, options: .withoutOverwriting)
        reloadThemes()
        guard let installed = files.values.first(where: { $0.style.id == id }) else {
            throw HelixThemeFile.Problem("Saved \(url.lastPathComponent). Check the file before using it.")
        }
        style = installed.style
    }

    func deleteTheme(_ source: ThemeSource) throws {
        try source.verify()
        try FileManager.default.trashItem(at: source.url, resultingItemURL: nil)
        reloadThemes()
    }

    func importTheme(from source: URL) throws {
        let folder = try themesDirectory()
        let data = try Data(contentsOf: source)
        let item = try HelixThemeFile.read(data, filename: source.deletingPathExtension().lastPathComponent)
        guard !HelixStyle.all.contains(where: { $0.id.lowercased() == item.style.id.lowercased() }) else {
            throw HelixThemeFile.Problem("The ID “\(item.style.id)” is already in use. Choose a different ID in the JSON file.")
        }
        try data.write(to: folder.appendingPathComponent(Self.visibleName(source.lastPathComponent)), options: .withoutOverwriting)
        reloadThemes()
    }
}
