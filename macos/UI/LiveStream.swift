import Combine
import Foundation

/// Only views reading the open chat's events observe this object. The native
/// transcript can take just the revised rows without rebuilding the window.
@MainActor final class HelixStream: ObservableObject {
    static let shared = HelixStream()
    let changed = PassthroughSubject<[HelixObject]?, Never>()

    /// Apply a whole display frame once. A snapshot can run ahead of the
    /// socket. In that case its prefix already covers some of these deltas.
    /// Conversely, a new subscriber can miss a yet-to-be-journaled prefix.
    /// Recover that gap at the next checkpoint, when SQLite actually has it.
    struct Edits {
        var events: [HelixObject]
        var revised: [HelixObject] = []
        var missing = false

        init(_ frames: [HelixPush], events: [HelixObject], cursor: Int64) {
            self.events = events
            var changed = IndexSet()
            for frame in frames {
                switch frame {
                case let .delta(id, run, offset, text):
                    guard let index = self.events.lastIndex(where: { $0.number("id") == id }) else { continue }
                    let event = self.events[index]
                    guard event.string("run") == run, event.object("data").flag("streaming"),
                          event.string("text").utf8.count == offset else { continue }
                    self.events[index]["text"] = event.string("text") + text
                    changed.insert(index)
                case let .checkpoint(at, id?, bytes) where at > cursor:
                    // An unloaded event is fetched with its page.
                    if let row = self.events.last(where: { $0.number("id") == id }),
                       row.object("data").flag("streaming"), row.string("text").utf8.count < bytes {
                        missing = true
                    }
                default: break
                }
            }
            revised = changed.map { self.events[$0] }
        }
    }

    /// A read pinned just before a burst must not roll back the preview.
    /// Completion, interruption and all other replacements are authoritative.
    static func reconcile(_ committed: HelixObject, with preview: HelixObject) -> HelixObject {
        guard committed.object("data").flag("streaming"), preview.object("data").flag("streaming"),
              preview.number("id") == committed.number("id"), preview.string("run") == committed.string("run"),
              preview.string("kind") == committed.string("kind") else { return committed }
        let text = preview.string("text").utf8, prefix = committed.string("text").utf8
        return text.count > prefix.count && text.starts(with: prefix) ? preview : committed
    }
}
