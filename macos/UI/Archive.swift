import Foundation

/// Chats the user put away. Like the sections, it only arranges the sidebar, so
/// it stays with the interface and the service never reads it.
@MainActor final class HelixArchive: ObservableObject {
    private struct Entry: Codable, Equatable {
        /// The chat's last task when it was put away. A later one means that
        /// something happened since, and the chat is back in the list.
        let run: String
        let at: Double
    }

    /// What Undo would bring back.
    struct Recent: Equatable {
        var chats: [String]
        var title: String
        /// The chat that was open, to open it again.
        var open: String?
    }

    @Published private var saved: [String: Entry] = [:]
    /// The sidebar lists the archive instead of the chats.
    @Published var browsing = false
    @Published private(set) var recent: Recent? { didSet { expire() } }
    /// Undo stays while the pointer is on it.
    var held = false { didSet { if held != oldValue { expire() } } }
    private var expiry: Task<Void, Never>?
    private let file: URL
    private var writable = true
    private lazy var persistence = HelixPreference(saved)

    init(root: URL) {
        file = root.appendingPathComponent("archive.json")
        do {
            saved = try JSONDecoder().decode([String: Entry].self, from: Data(contentsOf: file))
        } catch CocoaError.fileReadNoSuchFile {
            return
        } catch {
            // Keep a file that this version can't read instead of replacing it.
            let kept = root.appendingPathComponent("archive.unreadable-\(Int(Date.now.timeIntervalSince1970)).json")
            writable = (try? FileManager.default.moveItem(at: file, to: kept)) != nil
        }
    }

    /// The offer ends on time even where its note isn't on screen, so an old
    /// one can't bring back chats that were put away later.
    private func expire() {
        expiry?.cancel()
        guard recent != nil, !held else { return }
        expiry = Task { [weak self] in
            guard (try? await Task.sleep(for: .seconds(7))) != nil else { return }
            self?.recent = nil
        }
    }

    func contains(_ chat: HelixObject) -> Bool {
        guard let entry = saved[chat.recordID] else { return false }
        return !chat.isActive && entry.run == chat.string("last_run")
    }

    /// The archived chats among these, the last one put away first.
    func chats(in threads: [HelixObject]) -> [HelixObject] {
        guard !saved.isEmpty else { return [] }
        return threads.filter(contains).sorted { (saved[$0.recordID]?.at ?? 0) > (saved[$1.recordID]?.at ?? 0) }
    }

    /// False means the edit could not be queued.
    private func change(_ edit: (inout [String: Entry]) -> Void) -> Bool {
        var next = saved
        edit(&next)
        guard next != saved else { return true }
        guard writable else { return false }
        persistence.save(next, to: file) { [weak self] previous in
            self?.saved = previous
            self?.recent = nil
        }
        saved = next
        return true
    }

    /// Chats put away in a row come back together. `threads` are all the chats
    /// there are, so the file forgets the deleted ones.
    func add(_ chat: HelixObject, open: Bool = false, among threads: [HelixObject]) -> Bool {
        let id = chat.recordID, known = Set(threads.map(\.recordID)).union([id])
        guard !chat.isActive else { return false }
        guard change({ saved in
            saved = saved.filter { known.contains($0.key) }
            saved[id] = Entry(run: chat.string("last_run"), at: Date.now.timeIntervalSince1970)
        }) else { return false }
        var next = recent ?? Recent(chats: [], title: "")
        next.chats = next.chats.filter { $0 != id } + [id]
        next.title = chat.string("title", "New Chat")
        if open { next.open = id }
        recent = next
        return true
    }

    func remove(_ chats: [String]) -> Bool {
        guard change({ saved in chats.forEach { saved[$0] = nil } }) else { return false }
        if var next = recent {
            next.chats.removeAll(where: chats.contains)
            recent = next.chats.isEmpty ? nil : next
        }
        return true
    }
}
