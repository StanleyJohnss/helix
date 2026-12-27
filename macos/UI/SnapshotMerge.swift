import Foundation

enum HelixSnapshotMerge {
    /// Streams can revise earlier events as well as append events. A delta
    /// with the wrong boundary must never be applied to a different history.
    static func events(_ original: [HelixObject], hasEarlier: Bool, delta: [HelixObject],
                       after boundary: Int64) -> [HelixObject]? {
        var events = original
        guard events.last?.number("id") == boundary else { return nil }
        for event in delta {
            let id = event.number("id")
            // An edit to an unloaded event will arrive in its own page.
            if hasEarlier, let first = events.first, id < first.number("id") { continue }
            if id > boundary {
                guard id > (events.last?.number("id") ?? 0) else { return nil }
                events.append(event)
            } else {
                guard let index = events.lastIndex(where: { $0.number("id") == id }) else { return nil }
                events[index] = event
            }
        }
        return events
    }

    /// What a turn keeps when its steps are paged out: the records the service
    /// sends with a later page of it. Late job receipts can interleave turns.
    static func kept(_ records: [HelixObject], of runs: [HelixObject], in window: [HelixObject]) -> [HelixObject] {
        let byID = Dictionary(runs.map { ($0.recordID, $0) }) { $1 }
        func turn(_ run: String) -> String {
            guard let record = byID[run], !record.string("parent").isEmpty else { return run }
            return record.string("root_run", record.string("parent"))
        }
        var turns = Set(window.map { turn($0.string("run")) })
        if let latest = runs.last(where: { $0.string("parent").isEmpty }) { turns.insert(latest.recordID) }
        return records.filter { event in
            let run = event.string("run")
            guard turns.contains(turn(run)) else { return false }
            switch event.string("kind") {
            case "ask", "artifact", "error": return true
            case "user", "answer", "assistant": return turn(run) == run
            default: return false
            }
        }
    }

    /// Keep each record once, and only while it is older than the window.
    static func kept(_ records: [HelixObject], below events: [HelixObject]) -> [HelixObject] {
        let first = events.first?.number("id") ?? 0
        let unique = Dictionary(records.map { ($0.number("id"), $0) }) { $1 }
        return unique.keys.filter { $0 < first }.sorted().compactMap { unique[$0] }
    }

    /// A changed view keeps its place. Its order is the order it was shown in.
    static func artifacts(_ old: HelixObject, adding fresh: HelixObject) -> [HelixObject] {
        var result: [HelixObject] = []
        var places: [String: Int] = [:]
        for view in old.rows("artifacts") + fresh.rows("artifacts") {
            let id = view.string("artifact_id")
            if let place = places[id] {
                result[place] = view
            } else {
                places[id] = result.count
                result.append(view)
            }
        }
        return result
    }
}
