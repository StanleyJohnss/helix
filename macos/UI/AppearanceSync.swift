import Combine
import Foundation

/// Reconcile only the settings shared with the service. The Mac owns both
/// halves of a system pair and reports the one currently in use.
@MainActor
final class HelixAppearanceSync {
    private static let pendingKey = "HelixPendingAppearance"
    private let appearance: HelixAppearance
    private let defaults: UserDefaults?
    private var changes: AnyCancellable?
    private var applying = false
    private var revision: Int64?
    private var remote: Values?
    private var local: Values
    private var pending: Set<String> {
        didSet {
            if pending != oldValue { defaults?.set(Array(pending), forKey: Self.pendingKey) }
        }
    }
    var changed: () -> Void = {}

    private struct Values: Equatable {
        var theme: String?
        var paired: Bool
        var mode: HelixTheme?
        var accent: HelixAccent?
        var send: Bool?

        @MainActor init(_ selection: HelixAppearance.Selection) {
            theme = selection.style.id
            paired = selection.paired
            mode = selection.mode
            accent = selection.accent
            send = selection.accentSend
        }

        init(_ data: [String: Any]) {
            theme = data["theme"] as? String
            paired = data["paired"] as? Bool ?? false
            mode = (data["mode"] as? String).flatMap(HelixTheme.init(rawValue:))
            accent = (data["accent"] as? String).flatMap(HelixAccent.init(rawValue:))
            send = data["accent_send"] as? Bool
        }

        func changes(since other: Self) -> [String: Any] {
            var patch: [String: Any] = [:]
            if theme != other.theme || paired != other.paired {
                patch["theme"] = theme
                patch["paired"] = paired
            }
            if mode != other.mode { patch["mode"] = mode?.rawValue }
            if accent != other.accent { patch["accent"] = accent?.rawValue }
            if send != other.send { patch["accent_send"] = send }
            return patch
        }
    }

    init(_ appearance: HelixAppearance, defaults: UserDefaults?) {
        self.appearance = appearance
        self.defaults = defaults
        local = Values(appearance.selection)
        pending = Set(defaults?.stringArray(forKey: Self.pendingKey) ?? [])
        changes = appearance.$selection.removeDuplicates().sink { [weak self] selection in
            guard let self else { return }
            if let defaults { selection.save(to: defaults) }
            let previous = self.local
            self.local = Values(selection)
            guard !self.applying, previous != self.local else { return }
            // A local choice must also survive a stopped service or a quit
            // before the write finishes. The values already live in defaults.
            self.pending.formUnion(self.local.changes(since: previous).keys)
            self.changed()
        }
    }

    /// A new service with no appearance fields adopts the existing defaults.
    func nextUpdate() -> [String: Any]? {
        guard let remote, let revision else { return nil }
        var patch = local.changes(since: remote)
        pending.formIntersection(patch.keys)
        guard !patch.isEmpty else { return nil }
        patch["revision"] = revision
        return patch
    }

    func receive(_ data: [String: Any], replyTo expected: Int64? = nil) {
        guard let number = (data["revision"] as? NSNumber)?.int64Value else { return }
        // An acknowledgement may arrive after a more recent snapshot. If
        // still current, also accept a restarted service with a reset file.
        if let expected {
            guard revision == expected else { return }
        } else if number < (revision ?? 0) { return }
        let value = Values(data)
        guard revision != number || remote != value else {
            if !pending.isEmpty { changed() }
            return
        }
        revision = number
        remote = value
        applying = true
        // The service can create and activate a file in the same request,
        // before the directory watcher has delivered its notification.
        if let id = value.theme, !HelixStyle.builtIn.contains(where: { $0.id == id }) {
            appearance.reloadThemes()
        }
        var next = appearance.selection
        if !pending.contains("theme"), let id = value.theme, !value.paired || !next.paired {
            next.choose(.named(id))
        }
        if !pending.contains("mode"), let mode = value.mode { next.mode = mode }
        if !pending.contains("accent"), let accent = value.accent { next.accent = accent }
        if !pending.contains("accent_send"), let send = value.send { next.accentSend = send }
        if next != appearance.selection { appearance.selection = next }
        applying = false
        if nextUpdate() != nil { changed() }
    }
}
