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

    static func modelName(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        return trimmed.replacingOccurrences(
            of: #"^(GPT-\d+(?:\.\d+)?)-([A-Za-z])"#,
            with: "$1 $2",
            options: .regularExpression
        )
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
    // Keep every surface in explicit sRGB with standard 1.0 headroom so XDR displays
    // never show brightness seams between SwiftUI layers and AppKit backing views.
    private static func srgb(_ hex: Int, alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
                green: CGFloat((hex >> 8) & 255) / 255,
                blue: CGFloat(hex & 255) / 255, alpha: alpha)
    }

    private static func adaptive(_ light: NSColor, _ dark: Int, darkAlpha: CGFloat = 1, highContrast: Int? = nil) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.accessibilityHighContrastDarkAqua, .darkAqua, .aqua])
            guard match != .aqua else { return light }
            let rgb = match == .accessibilityHighContrastDarkAqua ? highContrast ?? dark : dark
            return srgb(rgb, alpha: darkAlpha)
        })
    }

    static let helixAccent = adaptive(.controlAccentColor, 0x3183D8, highContrast: 0x75BFFF)
    static let helixComposer = adaptive(srgb(0xFFFFFF), 0x2D2D2D)
    static let helixProjectStrip = adaptive(srgb(0xF2F2F2), 0x252525)
    static let helixComposerLine = adaptive(srgb(0x000000, alpha: 0.12), 0x414141, highContrast: 0x858585)
    static let helixPlaceholder = adaptive(srgb(0x000000, alpha: 0.42), 0xA0A0A0, highContrast: 0xCACACA)
    static let helixPersistent = adaptive(NSColor(srgbRed: 0.54, green: 0.24, blue: 0.60, alpha: 1), 0xE4C8F4)
    static let helixControl = adaptive(srgb(0x000000, alpha: 0.50), 0xA3A3A3, highContrast: 0xCACACA)
    static let helixCanvas = adaptive(srgb(0xFFFFFF), 0x191919)
    static let helixSurface = adaptive(srgb(0xFFFFFF), 0x262626)
    static let helixConversation = adaptive(srgb(0x0D0D0D), 0xD9D9D8, highContrast: 0xFFFFFF)
    static let helixMuted = adaptive(srgb(0x000000, alpha: 0.52), 0x969696, highContrast: 0xD0D0D0)
    static let helixPanel = adaptive(srgb(0x000000, alpha: 0.036), 0x262626)
    static let helixPanelLine = adaptive(srgb(0x000000, alpha: 0.10), 0x404040, highContrast: 0x828282)
    static let helixGuide = adaptive(srgb(0x000000, alpha: 0.09), 0x323232, highContrast: 0x696969)
    static let helixChip = adaptive(srgb(0x000000, alpha: 0.045), 0x232323)
    static let helixChipText = adaptive(srgb(0x000000, alpha: 0.72), 0xB0B0AF, highContrast: 0xD9D9D8)
    static let helixOutput = adaptive(srgb(0x000000, alpha: 0.76), 0xA9A9A8, highContrast: 0xD9D9D8)
    static let helixSidebar = adaptive(srgb(0xF6F6F6), 0x202020)
    static let helixLine = adaptive(srgb(0x000000, alpha: 0.10), 0xFFFFFF, darkAlpha: 0.10)
    static let helixTint = adaptive(srgb(0x000000, alpha: 0.055), 0xFFFFFF, darkAlpha: 0.055)
}

private struct HelixCleanScrollModifier: ViewModifier {
    func body(content: Content) -> some View {
        let hidden = content.scrollContentBackground(.hidden)
        if #available(macOS 26.0, *) {
            hidden.scrollEdgeEffectHidden(true, for: .all)
        } else {
            hidden
        }
    }
}

extension View {
    func helixCleanScroll() -> some View {
        modifier(HelixCleanScrollModifier())
    }

    func helixStandardSurface() -> some View {
        allowedDynamicRange(.standard)
            .tint(Color.helixAccent)
    }
}

/// One consistent hit area for icon buttons, including the keyboard focus ring.
struct HelixIconButton: View {
    let icon: String
    let label: String
    var size: CGFloat = 29
    var circular = false
    var action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ icon: String, _ label: String, size: CGFloat = 29, circular: Bool = false, action: @escaping () -> Void) {
        self.icon = icon
        self.label = label
        self.size = size
        self.circular = circular
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: size < 26 ? 12 : 14, weight: .medium))
                .frame(width: size, height: size)
                .background {
                    if hover && isEnabled {
                        if circular {
                            Circle().fill(Color.helixTint)
                        } else {
                            RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.helixTint)
                        }
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
        .onHover { hover = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hover = false } }
        .onDisappear { hover = false }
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
