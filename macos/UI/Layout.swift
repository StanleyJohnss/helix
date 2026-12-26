import Foundation

/// The pages of the panel beside a chat.
enum HelixPanelTab: String, CaseIterable {
    case activity, changes, memory
}

/// How the user arranged the sidebar and the panel. It belongs to the
/// interface, so it lies beside the sections and the service never reads it.
@MainActor final class HelixLayout: ObservableObject {
    /// Groups that Helix makes. A section is known by its own id.
    enum Group: String, CaseIterable {
        case needs, running, pinned, projects, chats
    }

    private struct Visit: Codable, Equatable {
        let chat, tab: String
    }

    private struct Saved: Codable, Equatable {
        var order: [String]?
        var hidden: [String]?
        var compact: Bool?
        var markers: [String: String]?
        var tabs: [String]?
        var hiddenTabs: [String]?
        var visits: [Visit]?
    }

    static let visitLimit = 200
    /// The status at the foot of the sidebar already counts running chats.
    private static let hiddenAtFirst = [Group.running.rawValue]

    @Published private var saved = Saved()
    /// The sidebar shows its groups for arranging instead of its chats.
    @Published var editing = false
    private let file: URL
    private var writable = true
    private lazy var persistence = HelixPreference(saved)

    init(root: URL) {
        file = root.appendingPathComponent("layout.json")
        do {
            saved = try JSONDecoder().decode(Saved.self, from: Data(contentsOf: file))
            // Usage could be the only tab left in a standalone chat.
            if isHidden(.activity) && isHidden(.memory) {
                saved.hiddenTabs?.removeAll { $0 == HelixPanelTab.activity.rawValue }
            }
        } catch CocoaError.fileReadNoSuchFile {
            return
        } catch {
            // Keep a file that this version can't read instead of replacing it.
            let kept = root.appendingPathComponent("layout.unreadable-\(Int(Date.now.timeIntervalSince1970)).json")
            writable = (try? FileManager.default.moveItem(at: file, to: kept)) != nil
        }
    }

    /// False means the edit could not be queued.
    private func change(_ edit: (inout Saved) -> Void) -> Bool {
        var next = saved
        edit(&next)
        guard next != saved else { return true }
        guard writable else { return false }
        persistence.save(next, to: file) { [weak self] previous in
            self?.saved = previous
        }
        saved = next
        return true
    }

    // MARK: Sidebar

    var compact: Bool { saved.compact ?? false }
    func setCompact(_ compact: Bool) -> Bool { change { $0.compact = compact } }

    func marker(_ group: String) -> String? { saved.markers?[group] }

    func mark(_ group: String, color: String?) -> Bool {
        change { saved in
            var markers = saved.markers ?? [:]
            markers[group] = color
            saved.markers = markers.isEmpty ? nil : markers
        }
    }

    func isHidden(_ group: String) -> Bool { (saved.hidden ?? Self.hiddenAtFirst).contains(group) }

    func setHidden(_ group: String, _ hidden: Bool) -> Bool {
        change { saved in
            var all = (saved.hidden ?? Self.hiddenAtFirst).filter { $0 != group }
            if hidden { all.append(group) }
            saved.hidden = all
        }
    }

    /// Every group once. A section made after the last change follows the other
    /// sections, and a group from a later version takes its usual place.
    func order(_ sections: [String]) -> [String] {
        let usual = sections + [Group.needs, .running, .pinned, .projects, .chats].map(\.rawValue)
        guard let order = saved.order else { return usual }
        var seen = Set<String>()
        var result = order.filter { usual.contains($0) && seen.insert($0).inserted }
        for (index, id) in usual.enumerated() where !seen.contains(id) {
            let previous = sections.contains(id) ? result.lastIndex(where: sections.contains) : nil
            let place = previous ?? usual[..<index].reversed().lazy.compactMap { result.firstIndex(of: $0) }.first
            result.insert(id, at: place.map { $0 + 1 } ?? 0)
            seen.insert(id)
        }
        return result
    }

    /// `index` is the place among all groups, hidden ones included.
    func move(_ group: String, to index: Int, sections: [String]) -> Bool {
        var order = order(sections)
        guard let from = order.firstIndex(of: group), order.indices.contains(index) else { return true }
        order.insert(order.remove(at: from), at: index)
        return change { $0.order = order }
    }

    /// The nearest group on that side that is on screen, so a step always shows.
    /// `empty` groups are not drawn.
    func neighbor(of group: String, by offset: Int, sections: [String], empty: Set<String> = []) -> Int? {
        let order = order(sections)
        guard var index = order.firstIndex(of: group) else { return nil }
        repeat { index += offset } while order.indices.contains(index) && (isHidden(order[index]) || empty.contains(order[index]))
        return order.indices.contains(index) ? index : nil
    }

    /// Sections keep their names, icons and chats.
    func reset() -> Bool {
        change { saved in
            saved.order = nil
            saved.hidden = nil
            saved.compact = nil
            saved.markers = nil
        }
    }

    // MARK: Panel

    var tabs: [HelixPanelTab] {
        var result: [HelixPanelTab] = []
        for tab in (saved.tabs ?? []).compactMap(HelixPanelTab.init) + HelixPanelTab.allCases where !result.contains(tab) {
            result.append(tab)
        }
        return result
    }

    func isHidden(_ tab: HelixPanelTab) -> Bool { saved.hiddenTabs?.contains(tab.rawValue) == true }
    var shownTabs: [HelixPanelTab] { tabs.filter { !isHidden($0) } }

    /// Changes needs a project, so it can't be the only tab that is left.
    func canHide(_ tab: HelixPanelTab) -> Bool { shownTabs.contains { $0 != tab && $0 != .changes } }

    func setHidden(_ tab: HelixPanelTab, _ hidden: Bool) -> Bool {
        guard !hidden || canHide(tab) else { return true }
        return change { saved in
            saved.hiddenTabs = (saved.hiddenTabs ?? []).filter { $0 != tab.rawValue } + (hidden ? [tab.rawValue] : [])
        }
    }

    func move(_ tab: HelixPanelTab, to index: Int) -> Bool {
        var tabs = tabs
        guard let from = tabs.firstIndex(of: tab), tabs.indices.contains(index) else { return true }
        tabs.insert(tabs.remove(at: from), at: index)
        return change { $0.tabs = tabs.map(\.rawValue) }
    }

    /// The tab this chat showed last, unless it has been hidden since.
    func tab(in chat: String) -> HelixPanelTab? {
        saved.visits?.last { $0.chat == chat }.flatMap { HelixPanelTab(rawValue: $0.tab) }.flatMap { isHidden($0) ? nil : $0 }
    }

    /// A hidden tab can still be opened from a menu, for that visit only.
    func remember(_ tab: HelixPanelTab, in chat: String) {
        guard !isHidden(tab), self.tab(in: chat) != tab else { return }
        _ = change { saved in
            let visits = (saved.visits ?? []).filter { $0.chat != chat } + [Visit(chat: chat, tab: tab.rawValue)]
            saved.visits = Array(visits.suffix(Self.visitLimit))
        }
    }
}
