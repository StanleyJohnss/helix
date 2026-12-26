import SwiftUI

/// A part of a chat opened from a search result, away from the latest
/// activity. New activity keeps arriving in the session. Once the loaded pages
/// reach it, the two become one history again.
struct HelixPassage {
    let thread: String
    var events: [HelixObject]
    var artifacts: [HelixObject]
    /// Messages of a partly loaded turn that are older than `events`.
    var kept: [HelixObject]
    var earlier: Bool

    /// Refuse a page that would leave a hole or repeat an event.
    static func page(_ value: Any, of thread: String, after: Int64 = 0, before: Int64 = .max,
                     flag: String) throws -> (events: [HelixObject], artifacts: [HelixObject], more: Bool) {
        guard let page = value as? HelixObject, page.string("thread") == thread,
              let events = page["events"] as? [HelixObject], let artifacts = page["artifacts"] as? [HelixObject],
              let more = page[flag] as? Bool, !more || !events.isEmpty else { throw CocoaError(.coderReadCorrupt) }
        var last = after
        for event in events {
            let number = event.number("id")
            guard number > last, number < before else { throw CocoaError(.coderReadCorrupt) }
            last = number
        }
        return (events, artifacts, more)
    }
}

/// One message that contains the words typed in Quick Open.
struct HelixFoundMessage: Identifiable {
    let id: Int64
    let thread: String
    let title: String
    let at: Date
    let excerpt: AttributedString

    init(_ record: HelixObject) {
        id = record.number("event")
        thread = record.string("thread")
        title = record.string("title", "New Chat")
        at = Date(timeIntervalSince1970: TimeInterval(record.number("at")))
        var match = AttributedString(record.string("match"))
        match.inlinePresentationIntent = .stronglyEmphasized
        match.foregroundColor = .helixConversation
        excerpt = AttributedString((record.string("role") == "user" ? "You: " : "") + record.string("before"))
            + match + AttributedString(record.string("after"))
    }

    var date: String {
        Calendar.current.isDateInToday(at) ? at.formatted(date: .omitted, time: .shortened)
            : at.formatted(date: .abbreviated, time: .omitted)
    }
}
