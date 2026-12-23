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

extension Notification.Name {
    /// The switch for the personal daily tip changed.
    static let helixDailyTip = Notification.Name("HelixDailyTip")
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

    /// The time alone for today, with the day for anything older.
    static func moment(_ stamp: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(stamp))
        let time = date.formatted(date: .omitted, time: .shortened)
        return Calendar.current.isDateInToday(date) ? time
            : date.formatted(.dateTime.month(.abbreviated).day()) + " at " + time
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

/// The one filled button on a surface. Ink keeps color free for who is working.
struct HelixPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @Environment(\.controlSize) private var size

    func makeBody(configuration: Configuration) -> some View {
        let large = size == .large || size == .extraLarge
        configuration.label
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(Color.helixSendInk)
            .padding(.horizontal, large ? 16 : 12)
            .frame(height: large ? 32 : size == .small ? 24 : 28)
            .background(Color.helixSend.opacity(configuration.isPressed ? 0.8 : 1),
                        in: RoundedRectangle(cornerRadius: large ? 10 : 8, style: .continuous))
            .opacity(enabled ? 1 : 0.45)
            .contentShape(Rectangle())
    }
}

extension ButtonStyle where Self == HelixPrimaryButtonStyle {
    static var helixPrimary: HelixPrimaryButtonStyle { .init() }
}

/// An icon button that gives a little under the finger.
struct HelixPressStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.94 : 1)
            .animation(reduceMotion ? nil : HelixMotion.quick, value: configuration.isPressed)
    }
}

/// A quiet filled button for the secondary action in a row or a card.
struct HelixSoftButtonStyle: ButtonStyle {
    var ink = Color.helixConversation
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(ink)
            .padding(.horizontal, 11)
            .frame(height: 26)
            .background(configuration.isPressed ? Color.helixPress : .helixTint,
                        in: HelixShape(9, .continuous))
            .opacity(enabled ? 1 : 0.45)
            .contentShape(Rectangle())
    }
}

extension ButtonStyle where Self == HelixSoftButtonStyle {
    static var helixSoft: HelixSoftButtonStyle { .init() }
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
    }
}

/// One consistent hit area for icon buttons, including the keyboard focus ring.
struct HelixIconButton: View {
    let icon: String
    let label: String
    var size: CGFloat = 29
    let glyphSize: CGFloat
    var circular = false
    var selected = false
    var action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ icon: String, _ label: String, size: CGFloat = 29, glyphSize: CGFloat? = nil,
         circular: Bool = false, selected: Bool = false, action: @escaping () -> Void) {
        self.icon = icon
        self.label = label
        self.size = size
        self.glyphSize = glyphSize ?? (size < 26 ? 14 : 16)
        self.circular = circular
        self.selected = selected
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HelixGlyph(icon, size: glyphSize)
                .frame(width: size, height: size)
                .background {
                    if selected {
                        HelixShape(7, .continuous).fill(Color.helixSelection)
                    } else if hover && isEnabled {
                        if circular {
                            Circle().fill(Color.helixHover)
                        } else {
                            HelixShape(7, .continuous).fill(Color.helixHover)
                        }
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hover = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hover = false } }
        .onDisappear { hover = false }
    }
}

/// A row that leads somewhere, in either sidebar.
struct HelixNavRow: View {
    let title: String
    let icon: String
    let selected: Bool
    let hint: String
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ title: String, _ icon: String, selected: Bool = false, hint: String = "", action: @escaping () -> Void) {
        self.title = title
        self.icon = icon
        self.selected = selected
        self.hint = hint
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 9) {
                HelixGlyph(icon).frame(width: 18).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                Text(title).lineLimit(1).fontWeight(selected ? .medium : .regular)
                Spacer(minLength: 2)
                Text(hint)
                    .font(.system(size: 11)).foregroundStyle(selected ? Color.helixRowSelectionMark : .helixMuted)
                    .opacity(hovering && isEnabled ? 1 : 0)
            }
            .padding(.horizontal, 9)
            .frame(height: 30)
            .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixConversation)
            .background(selected ? Color.helixRowSelection : (hovering && isEnabled) ? .helixHover : Color.clear,
                        in: HelixShape(10, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityValue(hint)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hovering = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hovering = false } }
        .onDisappear { hovering = false }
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

    /// The rendered coil for the empty chat. It has no tile, unlike the Dock icon.
    static let coil: NSImage? = Bundle.main.url(forResource: "helixCoil", withExtension: "png")
        .flatMap { NSImage(contentsOf: $0) }

    let size: CGFloat

    var body: some View {
        Image(nsImage: Self.coil ?? NSApplication.shared.applicationIconImage)
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}
