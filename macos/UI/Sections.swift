import SwiftUI

/// A group of chats that the user named. It says what the chats are about, and
/// is independent of the project folder a chat works in.
struct HelixChatSection: Codable, Equatable, Identifiable {
    let id: String
    var name: String
    var chats: [String]
}

enum HelixSectionColor: String, Codable, CaseIterable {
    case iris, azure, rose, moss, mint, amber, unmarked

    var label: String { self == .unmarked ? "No Color" : rawValue.capitalized }

    var color: Color {
        switch self {
        case .iris: .helixIris
        case .azure: .helixAzure
        case .rose: .helixRose
        case .moss: .helixMoss
        case .mint: .helixMint
        case .amber: .helixAmber
        case .unmarked: .clear
        }
    }
}

/// Keep the existing sections.json format. Its order remains the default until
/// the user moves a heading, including one of the built-in headings.
struct HelixSidebarLayout: Codable, Equatable {
    var order: [String] = []
    var archived: Set<String> = []
    var colors: [String: HelixSectionColor] = [:]

    func headings(_ sections: [HelixChatSection]) -> [String] {
        let custom = sections.map(\.id)
        let defaults = ["needs", "pinned"] + custom + ["projects", "chats"]
        guard !order.isEmpty else { return defaults }
        var missing = Set(defaults)
        var result = order.filter { missing.remove($0) != nil }
        let index = result.lastIndex { custom.contains($0) }.map { $0 + 1 }
            ?? result.firstIndex(of: "projects") ?? result.endIndex
        result.insert(contentsOf: defaults.filter(missing.contains), at: index)
        return result
    }
}

/// Sections only arrange the sidebar, so they stay with the interface, next to
/// the saved disclosure state. The service never reads them.
@MainActor final class HelixSections: ObservableObject {
    static let nameLimit = 60

    @Published private(set) var all: [HelixChatSection] = []
    @Published private(set) var layout = HelixSidebarLayout()
    private let layoutFile: URL
    private var layoutWritable = true
    private let file: URL
    private var writable = true

    init(root: URL) {
        file = root.appendingPathComponent("sections.json")
        layoutFile = root.appendingPathComponent("sidebar-layout.json")
        do {
            layout = try JSONDecoder().decode(HelixSidebarLayout.self, from: Data(contentsOf: layoutFile))
        } catch CocoaError.fileReadNoSuchFile {
            // A first launch uses the existing section order.
        } catch {
            layoutWritable = false
        }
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

    static func clean(_ name: String) -> String? {
        let name = name.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? nil : String(name.prefix(nameLimit))
    }

    /// Every change is on disk before it is shown. False means nothing changed.
    private func change(_ edit: (inout [HelixChatSection]) -> Void) -> Bool {
        var next = all
        edit(&next)
        guard next != all else { return true }
        guard writable, let data = try? JSONEncoder().encode(next),
              (try? data.write(to: file, options: .atomic)) != nil else { return false }
        all = next
        return true
    }

    /// A new section can take the chat it was made for.
    func add(_ name: String, chat: String? = nil) -> Bool {
        guard let name = Self.clean(name) else { return true }
        return change { sections in
            if let chat { for index in sections.indices { sections[index].chats.removeAll { $0 == chat } } }
            sections.append(.init(id: UUID().uuidString.lowercased(), name: name, chats: chat.map { [$0] } ?? []))
        }
    }

    func rename(_ id: String, to name: String) -> Bool {
        guard let name = Self.clean(name) else { return true }
        return change { sections in
            if let index = sections.firstIndex(where: { $0.id == id }) { sections[index].name = name }
        }
    }

    private func save(_ next: HelixSidebarLayout) -> Bool {
        guard next != layout else { return true }
        guard layoutWritable, let data = try? JSONEncoder().encode(next),
              (try? data.write(to: layoutFile, options: .atomic)) != nil else { return false }
        layout = next
        return true
    }

    func marker(_ id: String) -> HelixSectionColor {
        if let choice = layout.colors[id] { return choice }
        guard let index = all.firstIndex(where: { $0.id == id }) else { return .unmarked }
        let palette = HelixSectionColor.allCases.filter { $0 != .unmarked }
        return palette[index % palette.count]
    }

    func mark(_ id: String, with color: HelixSectionColor) -> Bool {
        var next = layout
        next.colors[id] = color
        return save(next)
    }

    func archive(_ chat: String, archived: Bool) -> Bool {
        var next = layout
        if archived { next.archived.insert(chat) } else { next.archived.remove(chat) }
        return save(next)
    }

    func move(_ id: String, onto target: String, visible: [String]) -> Bool {
        var next = layout
        next.order = layout.headings(all)
        // A filtered or temporarily empty heading keeps its slot.
        let included = Set(visible)
        let slots = next.order.indices.filter { included.contains(next.order[$0]) }
        var active = slots.map { next.order[$0] }
        guard let from = active.firstIndex(of: id), let to = active.firstIndex(of: target) else { return false }
        active.insert(active.remove(at: from), at: to)
        for (slot, value) in zip(slots, active) { next.order[slot] = value }
        return save(next)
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

/// Pending questions and approvals temporarily take precedence over a pin,
/// section or project. Archiving preserves all three.
struct HelixSidebarContent {
    struct Project: Identifiable {
        let record: HelixObject
        let threads: [HelixObject]
        var id: String { record.recordID }
    }

    struct Section: Identifiable {
        let id, name: String
        let threads: [HelixObject]
    }

    let visible: [String]
    let needs: [HelixObject]
    let archived: [HelixObject]
    let pinned: [HelixObject]
    let sections: [Section]
    let projects: [Project]
    let chats: [HelixObject]
    let projectNames: [String: String]

    /// Quick Open follows the sidebar order, including folded groups.
    var threads: [HelixObject] {
        visible.flatMap { id -> [HelixObject] in
            switch id {
            case "needs": return needs
            case "pinned": return pinned
            case "chats": return chats
            case "projects": return projects.flatMap(\.threads)
            default: return sections.first { $0.id == id }?.threads ?? []
            }
        }
    }

    init(projects: [HelixObject], threads: [HelixObject], sections: [HelixChatSection], filter: String,
         layout: HelixSidebarLayout = .init(), pending: Set<String> = []) {
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        func matching(_ name: String) -> Bool { query.isEmpty || name.localizedCaseInsensitiveContains(query) }
        let names = Dictionary(uniqueKeysWithValues: projects.map { ($0.recordID, $0.string("name")) })
        let matches = Set(names.compactMap { id, name in matching(name) ? id : nil })
        let named = Set(sections.compactMap { matching($0.name) ? $0.id : nil })
        let places = Dictionary(sections.flatMap { section in section.chats.map { ($0, section.id) } }) { first, _ in first }
        var groups: [String: [HelixObject]] = [:], sorted: [String: [HelixObject]] = [:]
        var requests: [HelixObject] = [], archive: [HelixObject] = []
        var pins: [HelixObject] = [], loose: [HelixObject] = []
        for thread in threads {
            // Older versions persisted an empty New Chat before its first send.
            if thread.flag("empty"), !thread.flag("pinned"), ["New Chat", "New chat"].contains(thread.string("title")) { continue }
            let project = thread.string("project"), place = places[thread.recordID]
            guard matches.contains(project) || place.map(named.contains) == true || matching(thread.string("title"))
            else { continue }
            if layout.archived.contains(thread.recordID) {
                archive.append(thread)
            } else if pending.contains(thread.recordID) {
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
        archived = archive
        pinned = pins.sorted { $0.number("pinned_at") > $1.number("pinned_at") }
        chats = loose
        self.projects = projects.compactMap { record in
            guard matches.contains(record.recordID) || groups[record.recordID] != nil else { return nil }
            return Project(record: record, threads: groups[record.recordID] ?? [])
        }
        let byID = Dictionary(uniqueKeysWithValues: sections.map { ($0.id, $0) })
        let order = layout.headings(sections)
        self.sections = order.compactMap { id in
            guard let section = byID[id], named.contains(id) || sorted[id] != nil else { return nil }
            return Section(id: id, name: section.name, threads: sorted[id] ?? [])
        }
        var shown = Set(self.sections.map(\.id))
        if !requests.isEmpty { shown.insert("needs") }
        if !pins.isEmpty { shown.insert("pinned") }
        if query.isEmpty || !self.projects.isEmpty { shown.insert("projects") }
        if query.isEmpty || !loose.isEmpty { shown.insert("chats") }
        visible = order.filter(shown.contains)
    }
}
