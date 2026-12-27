import AppKit
import SwiftUI

extension Notification.Name {
    /// The switch for the personal daily tip changed.
    static let helixDailyTip = Notification.Name("HelixDailyTip")
    /// The switch for workflow suggestions changed.
    static let helixWorkflow = Notification.Name("HelixWorkflow")
}

enum HelixFormat {
    static func elapsed(_ seconds: Int64) -> String {
        guard seconds > 0 else { return "" }
        if seconds >= 86400 { return "\(seconds / 86400)d \((seconds / 3600) % 24)h" }
        if seconds >= 3600 { return "\(seconds / 3600)h \((seconds / 60) % 60)m" }
        if seconds >= 60 { return "\(seconds / 60)m \(seconds % 60)s" }
        return "\(seconds)s"
    }

    static func date(_ stamp: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(stamp)).formatted(date: .abbreviated, time: .standard)
    }

    static func webURL(_ string: String) -> URL? {
        guard let url = URL(string: string), let scheme = url.scheme?.lowercased(),
              ["http", "https"].contains(scheme), url.host?.isEmpty == false,
              url.user == nil, url.password == nil else { return nil }
        return url
    }

    static let usageURL = URL(string: "https://chatgpt.com/settings/usage")!

    @MainActor static func manageUsage() { NSWorkspace.shared.open(usageURL) }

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
}

/// The one filled button on a surface. Ink keeps color free for who is working.
struct HelixPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @Environment(\.controlSize) private var size

    func makeBody(configuration: Configuration) -> some View {
        let large = size == .large || size == .extraLarge
        configuration.label
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(HelixStyle.current.primary.ink)
            .padding(.horizontal, large ? 16 : 12)
            .frame(height: large ? 32 : size == .small ? 24 : 28)
            .background(HelixStyle.current.primary.fill.opacity(configuration.isPressed ? 0.9 : 1),
                        in: HelixShape(large ? 10 : 8, .continuous))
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

extension View {
    /// A small mark keeps the keyboard selection visible on subtle row fills.
    func helixSelectionMark(_ selected: Bool, color: Color = .helixMint) -> some View {
        overlay(alignment: .leading) {
            if selected {
                Capsule().fill(color).frame(width: 2, height: 14).padding(.leading, 2)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
    }

    /// Give a status a stable identity while its description changes.
    func helixStatus(_ id: String, _ label: String) -> some View {
        accessibilityIdentifier("helix." + id).accessibilityLabel(Text(verbatim: label))
    }
}

/// One consistent hit area for icon buttons, including the keyboard focus ring.
struct HelixIconButton: View {
    let icon: String
    let label: String
    let identifier: String
    let hint: String
    let value: String
    var size: CGFloat = 29
    let glyphSize: CGFloat
    var circular = false
    var selected = false
    var action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ icon: String, _ label: String, id: String, hint: String, value: String = "",
         size: CGFloat = 29, glyphSize: CGFloat? = nil,
         circular: Bool = false, selected: Bool = false, action: @escaping () -> Void) {
        self.icon = icon
        self.label = label
        self.identifier = "helix." + id
        self.hint = hint
        self.value = value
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
                            .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixMint, lineWidth: 1.5))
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
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
        .accessibilityHint(Text(verbatim: hint))
        .accessibilityValue(Text(verbatim: value))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hover = $0 && isEnabled }
        .onChange(of: isEnabled) { _, enabled in if !enabled { hover = false } }
        .onDisappear { hover = false }
    }
}

/// A row that leads somewhere, in either sidebar.
struct HelixNavRow: View {
    let id: String
    let title: String
    let icon: String
    let selected: Bool
    let hint: String
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    init(_ title: String, _ icon: String, id: String, selected: Bool = false, hint: String = "", action: @escaping () -> Void) {
        self.id = id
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
            .helixSelectionMark(selected, color: .helixRowSelectionMark)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("helix." + id)
        .accessibilityLabel(title)
        .accessibilityHint(hint)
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

/// Snapshot values on the main actor. Encoding and atomic replacements share a
/// serial queue so a slow write can never replace a newer one.
@MainActor enum HelixPreferenceWrites {
    private static let queue = DispatchQueue(label: "org.helix.desktop.preferences", qos: .utility)
    static var report: (String) -> Void = { _ in }

    static func write<Value: Encodable & Sendable>(_ value: Value, to file: URL, privateFile: Bool = false,
                                                   done: @escaping @MainActor (Bool) -> Void) {
        queue.async {
            do {
                try JSONEncoder().encode(value).write(to: file, options: .atomic)
                if privateFile {
                    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
                }
                DispatchQueue.main.async { done(true) }
            } catch {
                DispatchQueue.main.async { done(false) }
            }
        }
    }

    /// The callback also runs after the main actor has applied earlier results.
    static func afterWrites(_ perform: @escaping @MainActor () -> Void) {
        queue.async { DispatchQueue.main.async { perform() } }
    }

    /// Only at an explicit flush, on exit or before handing over the interface.
    static func select(_ thread: String, in file: URL) {
        queue.async { try? thread.write(to: file, atomically: true, encoding: .utf8) }
    }

    static func flush() { queue.sync {} }
}

/// Sidebar changes appear immediately. If multiple consecutive writes fail,
/// restore the last confirmed state, not an earlier unsaved edit.
@MainActor final class HelixPreference<Value: Encodable & Sendable> {
    private(set) var confirmed: Value
    private var revision = 0

    init(_ initial: Value) { confirmed = initial }

    func save(_ value: Value, to file: URL, rollback: @escaping (Value) -> Void) {
        revision += 1
        let sent = revision
        HelixPreferenceWrites.write(value, to: file) { [self] saved in
            if saved {
                confirmed = value
            } else if sent == revision {
                rollback(confirmed)
                HelixPreferenceWrites.report("Helix couldn’t save your sidebar changes. The previous settings are back in place.")
            }
        }
    }
}
