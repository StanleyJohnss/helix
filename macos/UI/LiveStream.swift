import Combine
import Foundation

/// Only views reading the open chat's events observe this object. The native
/// transcript can take just the revised rows without rebuilding the window.
@MainActor final class HelixStream: ObservableObject {
    static let shared = HelixStream()
    let changed = PassthroughSubject<[HelixObject]?, Never>()

    /// The window can change while a missing prefix is being read.
    static func preview(_ frames: [HelixPush], window: () -> (events: [HelixObject], cursor: Int64)?,
                        resync: () async -> Void) async -> Edits? {
        guard let current = window() else { return nil }
        let edits = Edits(frames, events: current.events, cursor: current.cursor)
        guard edits.missing else { return edits }
        // A checkpoint and the start of the next uncommitted tail can
        // share one frame. Replay it once against the refreshed prefix.
        // Byte offsets skip everything the new snapshot already contains.
        await resync()
        guard let fresh = window(), fresh.cursor > current.cursor else { return nil }
        let replay = Edits(frames, events: fresh.events, cursor: fresh.cursor)
        return replay.missing ? nil : replay
    }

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
            // Copy a long answer once per frame, even if the socket delivered
            // many small fragments while the main thread was busy.
            var tails: [Int: String] = [:]
            func length(_ index: Int) -> Int {
                events[index].string("text").utf8.count + (tails[index]?.utf8.count ?? 0)
            }
            for frame in frames {
                switch frame {
                case let .delta(id, run, offset, text):
                    guard let index = events.lastIndex(where: { $0.number("id") == id }) else { continue }
                    let event = events[index]
                    guard event.string("run") == run, event.object("data").flag("streaming"),
                          length(index) == offset else { continue }
                    tails[index, default: ""].append(text)
                case let .checkpoint(at, id, run, bytes) where at > cursor:
                    // An unloaded event is fetched with its page.
                    if let index = events.lastIndex(where: { $0.number("id") == id }),
                       events[index].object("data").flag("streaming"),
                       events[index].string("run") != run || length(index) < bytes {
                        missing = true
                    }
                default: break
                }
            }
            for (index, tail) in tails.sorted(by: { $0.key < $1.key }) {
                self.events[index]["text"] = events[index].string("text") + tail
                revised.append(self.events[index])
            }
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
