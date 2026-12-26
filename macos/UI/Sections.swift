import SwiftUI

/// A group of chats that the user named. It says what the chats are about, and
/// is independent of the project folder a chat works in.
struct HelixChatSection: Codable, Equatable, Identifiable {
    static let hues = ["iris", "azure", "rose", "moss", "mint"]
    let id: String
    var name: String
    var chats: [String]
    /// A Helix icon and one of the theme's hues, by name. Files from before
    /// either existed have neither, and a name this version doesn't know is kept.
    var icon: String?
    var color: String?
}

/// Sections only arrange the sidebar, so they stay with the interface, next to
/// the saved disclosure state. The service never reads them.
@MainActor final class HelixSections: ObservableObject {
    static let nameLimit = 60

    @Published private(set) var all: [HelixChatSection] = []
    private let file: URL
    private var writable = true
    private lazy var persistence = HelixPreference(all)

    init(root: URL) {
        file = root.appendingPathComponent("sections.json")
        do {
            all = try JSONDecoder().decode([HelixChatSection].self, from: Data(contentsOf: file))
        } catch CocoaError.fileReadNoSuchFile {
            return
        } catch {
            // Keep a file that this version can't read instead of replacing it.
            let kept = root.appendingPathComponent("sections.unreadable-\(Int(Date.now.timeIntervalSince1970)).json")
            writable = (try? FileManager.default.moveItem(at: file, to: kept)) != nil
        }
    }

    func section(of chat: String) -> String? { all.first { $0.chats.contains(chat) }?.id }

    /// Do not remove the chat's pin until its section is saved.
    func afterPlacing(_ chat: String, perform: @escaping () -> Void) {
        let expected = section(of: chat)
        HelixPreferenceWrites.afterWrites { [self] in
            let placed = persistence.confirmed.first { $0.chats.contains(chat) }?.id
            if expected == placed && expected == section(of: chat) { perform() }
        }
    }

    static func clean(_ name: String) -> String? {
        let name = name.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? nil : String(name.prefix(nameLimit))
    }

    /// False means the edit could not be queued.
    private func change(_ edit: (inout [HelixChatSection]) -> Void) -> Bool {
        var next = all
        edit(&next)
        guard next != all else { return true }
        guard writable else { return false }
        persistence.save(next, to: file) { [weak self] previous in
            self?.all = previous
        }
        all = next
        return true
    }

    /// A new section can take the chat it was made for.
    func add(_ name: String, chat: String? = nil) -> Bool {
        guard let name = Self.clean(name) else { return true }
        return change { sections in
            if let chat { for index in sections.indices { sections[index].chats.removeAll { $0 == chat } } }
            let hues = HelixChatSection.hues
            sections.append(.init(id: UUID().uuidString.lowercased(), name: name, chats: chat.map { [$0] } ?? [],
                                  color: hues[sections.count % hues.count]))
        }
    }

    func rename(_ id: String, to name: String) -> Bool {
        guard let name = Self.clean(name) else { return true }
        return change { sections in
            if let index = sections.firstIndex(where: { $0.id == id }) { sections[index].name = name }
        }
    }

    func style(_ id: String, icon: String?, color: String?) -> Bool {
        change { sections in
            guard let index = sections.firstIndex(where: { $0.id == id }) else { return }
            sections[index].icon = icon
            sections[index].color = color
        }
    }

    /// Its chats return to their project or to Chats.
    func remove(_ id: String) -> Bool { change { $0.removeAll { $0.id == id } } }

    func assign(_ chat: String, to id: String?) -> Bool {
        guard section(of: chat) != id else { return true }
        return change { sections in
            for index in sections.indices {
                sections[index].chats.removeAll { $0 == chat }
                if sections[index].id == id { sections[index].chats.append(chat) }
            }
        }
    }
}

/// Pending chats temporarily leave their usual group. Otherwise a pin comes first, then the
/// user's section, then the project. The project of a chat shown elsewhere
/// remains available to search and in its label.
struct HelixSidebarContent {
    struct Project: Identifiable {
        let record: HelixObject
        let threads: [HelixObject]
        var id: String { record.recordID }
    }

    struct Section: Identifiable {
        let id, name: String
        let threads: [HelixObject]
        var icon: String?
        var color: String?
    }

    let needs: [HelixObject]
    let pinned: [HelixObject]
    let sections: [Section]
    let projects: [Project]
    let chats: [HelixObject]
    /// Put away by the user. Pins, sections and projects take them back.
    let archived: [HelixObject]
    let projectNames: [String: String]

    /// All matching chats outside the archive, regardless of the display order.
    var threads: [HelixObject] { needs + pinned + sections.flatMap(\.threads) + projects.flatMap(\.threads) + chats }

    init(projects: [HelixObject], threads: [HelixObject], sections: [HelixChatSection], archived: [HelixObject] = [],
         filter: String, pending: Set<String> = []) {
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        func matching(_ name: String) -> Bool { query.isEmpty || name.localizedCaseInsensitiveContains(query) }
        let names = Dictionary(uniqueKeysWithValues: projects.map { ($0.recordID, $0.string("name")) })
        let matches = Set(names.compactMap { id, name in matching(name) ? id : nil })
        let named = Set(sections.compactMap { matching($0.name) ? $0.id : nil })
        let places = Dictionary(sections.flatMap { section in section.chats.map { ($0, section.id) } }) { first, _ in first }
        var groups: [String: [HelixObject]] = [:], sorted: [String: [HelixObject]] = [:]
        let away = Set(archived.map(\.recordID))
        func found(_ thread: HelixObject) -> Bool {
            matches.contains(thread.string("project")) || places[thread.recordID].map(named.contains) == true
                || matching(thread.string("title"))
        }
        var requests: [HelixObject] = []
        var pins: [HelixObject] = [], loose: [HelixObject] = []
        for thread in threads where !away.contains(thread.recordID) {
            // Older versions persisted an empty New Chat before its first send.
            if thread.flag("empty"), !thread.flag("pinned"), ["New Chat", "New chat"].contains(thread.string("title")) { continue }
            let project = thread.string("project"), place = places[thread.recordID]
            guard found(thread) else { continue }
            if query.isEmpty && pending.contains(thread.recordID) {
                requests.append(thread)
            } else if thread.flag("pinned") {
                pins.append(thread)
            } else if let place {
                sorted[place, default: []].append(thread)
            } else if project.isEmpty {
                loose.append(thread)
            } else {
                groups[project, default: []].append(thread)
            }
        }
        projectNames = names
        needs = requests
        pinned = pins.sorted { $0.number("pinned_at") > $1.number("pinned_at") }
        chats = loose
        self.archived = archived.filter(found)
        self.sections = sections.compactMap { section in
            guard named.contains(section.id) || sorted[section.id] != nil else { return nil }
            return Section(id: section.id, name: section.name, threads: sorted[section.id] ?? [],
                           icon: section.icon, color: section.color)
        }
        self.projects = projects.compactMap { record in
            guard matches.contains(record.recordID) || groups[record.recordID] != nil else { return nil }
            return Project(record: record, threads: groups[record.recordID] ?? [])
        }
    }

    static let projectLimit = 5

    /// The chats of a project that show before **Show More**: the latest ones
    /// and any that must stay in sight. A single one left over just shows.
    static func brief(_ threads: [HelixObject], keep: (HelixObject) -> Bool) -> [HelixObject] {
        let brief = threads.enumerated().filter { $0.offset < projectLimit || keep($0.element) }.map(\.element)
        return threads.count - brief.count > 1 ? brief : threads
    }
}
