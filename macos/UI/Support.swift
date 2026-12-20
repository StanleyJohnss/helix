import AppKit
import SwiftUI

typealias HelixObject = [String: Any]

extension Dictionary where Key == String, Value == Any {
    func string(_ key: String, _ fallback: String = "") -> String { self[key] as? String ?? fallback }
    func flag(_ key: String) -> Bool { self[key] as? Bool == true }
    func number(_ key: String) -> Int64 { (self[key] as? NSNumber)?.int64Value ?? 0 }
    func object(_ key: String) -> HelixObject { self[key] as? HelixObject ?? [:] }
    func rows(_ key: String) -> [HelixObject] { self[key] as? [HelixObject] ?? [] }
    func strings(_ key: String) -> [String] { self[key] as? [String] ?? [] }
    var recordID: String { string("id") }
    var isActive: Bool { ["ready", "running", "waiting", "paused"].contains(string("status")) }
}

enum HelixFormat {
    static func elapsed(_ seconds: Int64) -> String {
        let seconds = max(0, seconds)
        if seconds == 0 { return "<1s" }
        if seconds >= 86400 { return "\(seconds / 86400)d \((seconds / 3600) % 24)h" }
        if seconds >= 3600 { return "\(seconds / 3600)h \((seconds / 60) % 60)m" }
        if seconds >= 60 { return "\(seconds / 60)m \(seconds % 60)s" }
        return "\(seconds)s"
    }

    static func date(_ stamp: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(stamp)).formatted(date: .abbreviated, time: .standard)
    }

    static func json(_ value: Any) -> String {
        if let value = value as? String { return value }
        guard let data = try? JSONSerialization.data(
            withJSONObject: value, options: [.prettyPrinted, .fragmentsAllowed, .sortedKeys, .withoutEscapingSlashes]
        ) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    static func webURL(_ string: String) -> URL? {
        guard let url = URL(string: string), let scheme = url.scheme?.lowercased(),
              ["http", "https"].contains(scheme), url.host?.isEmpty == false,
              url.user == nil, url.password == nil else { return nil }
        return url
    }

    @MainActor static func manageUsage() {
        NSWorkspace.shared.open(URL(string: "https://chatgpt.com/settings/usage")!)
    }

    @MainActor static func copy(_ string: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(string, forType: .string)
    }

    static func icon(_ event: HelixObject) -> String {
        let tool = event.object("data").string("tool", event.string("kind")).lowercased()
        if tool.contains("search") || tool == "source" { return "magnifyingglass" }
        if tool.contains("browser") || tool == "personal" { return "globe" }
        if tool.contains("mail") { return "envelope" }
        if tool.contains("agent") { return "person.2" }
        if tool.contains("image") { return "photo" }
        if tool == "workspace" {
            let title = event.string("text").lowercased()
            if title.contains("image") { return "photo" }
            if title.contains("file") || title.contains("patch") { return "doc.text" }
            return "terminal"
        }
        if tool == "screen" { return event.string("text").contains("Mac") ? "macwindow" : "globe" }
        if tool.contains("file") || tool.contains("patch") { return "doc.text" }
        if tool.contains("wait") || tool == "status" { return "clock" }
        if tool.contains("memory") { return "books.vertical" }
        switch tool {
        case "help": return "book"
        case "schedule": return "calendar"
        case "jobs": return "list.bullet"
        case "extensions": return "puzzlepiece.extension"
        case "commentary": return "text.bubble"
        case "error": return "exclamationmark.triangle"
        case "result": return "checkmark.circle"
        case "ask": return "questionmark.bubble"
        case "artifact": return "chart.xyaxis.line"
        default: return "terminal"
        }
    }
}

extension Color {
    private static func adaptive(_ light: NSColor, _ dark: Int, highContrast: Int? = nil) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.accessibilityHighContrastDarkAqua, .darkAqua, .aqua])
            guard match != .aqua else { return light }
            let rgb = match == .accessibilityHighContrastDarkAqua ? highContrast ?? dark : dark
            return NSColor(srgbRed: CGFloat(rgb >> 16) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }

    static let helixComposer = adaptive(.textBackgroundColor, 0x182D3E)
    static let helixProjectStrip = adaptive(NSColor(white: 0.95, alpha: 1), 0x0F2232)
    static let helixComposerLine = adaptive(.separatorColor, 0x263848, highContrast: 0x718392)
    static let helixPlaceholder = adaptive(.secondaryLabelColor, 0x465666, highContrast: 0xB4C2D2)
    static let helixPersistent = adaptive(NSColor(srgbRed: 0.54, green: 0.24, blue: 0.60, alpha: 1), 0xE4C8F4)
    static let helixControl = adaptive(.secondaryLabelColor, 0x798997, highContrast: 0xB4C2D2)
    static let helixCanvas = adaptive(.textBackgroundColor, 0x011627)
    static let helixSurface = adaptive(.textBackgroundColor, 0x102434)
    static let helixConversation = adaptive(.labelColor, 0xD5DEEB, highContrast: 0xFFFFFF)
    static let helixMuted = adaptive(.secondaryLabelColor, 0x657483, highContrast: 0xBBCAD8)
    static let helixPanel = adaptive(.black.withAlphaComponent(0.036), 0x102434)
    static let helixPanelLine = adaptive(.separatorColor, 0x2B3F4E, highContrast: 0x708291)
    static let helixGuide = adaptive(.black.withAlphaComponent(0.09), 0x112636, highContrast: 0x536677)
    static let helixChip = adaptive(.black.withAlphaComponent(0.045), 0x0B1F30)
    static let helixChipText = adaptive(.black.withAlphaComponent(0.72), 0x909CAA, highContrast: 0xD5DEEB)
    static let helixOutput = adaptive(.black.withAlphaComponent(0.76), 0x9AA6B4, highContrast: 0xD5DEEB)
    static let helixSidebar = adaptive(NSColor(white: 0.965, alpha: 1), 0x081D2D)
    static let helixLine = Color.primary.opacity(0.10)
    static let helixTint = Color.primary.opacity(0.055)
}

/// One consistent hit area for icon buttons, including the keyboard focus ring.
struct HelixIconButton: View {
    let icon: String
    let label: String
    var size: CGFloat = 29
    var action: () -> Void
    @State private var hover = false

    init(_ icon: String, _ label: String, size: CGFloat = 29, action: @escaping () -> Void) {
        self.icon = icon
        self.label = label
        self.size = size
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: size < 26 ? 12 : 14, weight: .medium))
                .frame(width: size, height: size)
                .background(hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
        .onHover { hover = $0 }
    }
}

/// No window captures or browser data are used for the app artwork.
struct HelixMark: View {
    static let template: NSImage? = {
        guard let url = Bundle.main.url(forResource: "helixTemplate", withExtension: "png"),
           let icon = NSImage(contentsOf: url) else { return nil }
        if let large = Bundle.main.url(forResource: "helixTemplate@2x", withExtension: "png"),
           let rep = NSImageRep(contentsOf: large) {
            rep.size = NSSize(width: 18, height: 18)
            icon.addRepresentation(rep)
        }
        icon.size = NSSize(width: 18, height: 18)
        icon.isTemplate = true
        return icon
    }()

    let size: CGFloat

    var body: some View {
        Image(nsImage: NSApplication.shared.applicationIconImage)
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}
