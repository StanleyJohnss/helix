import Foundation

extension HelixSession {
    /// What the transcript shows: a passage while one is open, else the latest activity.
    var reading: HelixPassage? { current && passage?.thread == threadID ? passage : nil }
    var shownEvents: [HelixObject] { reading?.events ?? events }
    /// Messages of a partly loaded turn that are older than `events`.
    var keptEvents: [HelixObject] {
        if let reading { return reading.earlier ? reading.kept : [] }
        return hasEarlier ? snapshot.rows("kept") : []
    }
    var shownArtifacts: [HelixObject] { reading?.artifacts ?? snapshot.rows("artifacts") }
    var showsEarlier: Bool { reading?.earlier ?? hasEarlier }

    func prependActivity() async {
        guard let id = threadID else { return }
        let draft = draft(id)
        draft.pinned = false
        let shown = Set(HelixRow.make(self, expanded: draft.expanded).map(\.id))
        guard let previous = shownEvents.first?.number("id") else { return }
        // A page can hold nothing but steps of a closed turn. Go on until one
        // has something older to show, though not through a whole huge turn at
        // one click. Following the end again or leaving the chat stops it.
        var pages = 0
        while pages < 10, await loadEarlier(), !draft.pinned, threadID == id {
            pages += 1
            let rows = HelixRow.make(self, expanded: draft.expanded)
            // New output can arrive meanwhile. Only rows above what was here count.
            let end = rows.lastIndex { shown.contains($0.id) } ?? rows.endIndex
            let older = rows[..<end].contains { !shown.contains($0.id) && $0.record.number("id") < previous }
            if showsEarlier && !older && pages < 10 { continue }
            // The list holds what the reader sees while the page comes in above it.
            return
        }
    }

    /// A normal poll may have advanced the tail while this page was loading.
    /// Always join against the current head, never a saved snapshot.
    @discardableResult
    func loadEarlier() async -> Bool {
        guard let id = threadID, connected, showsEarlier, !loadingEarlier, !restarting,
              let before = shownEvents.first?.number("id") else { return false }
        loadingEarlier = true
        defer { loadingEarlier = false }
        do {
            let response = try await transport.send("history.before", ["thread": id, "before": before])
            guard !Task.isCancelled, current, threadID == id, !stopped, !restarting,
                  shownEvents.first?.number("id") == before else { return false }
            let page = try HelixPassage.page(response, of: id, before: before, flag: "has_earlier")
            let older = (response as? HelixObject)?.rows("kept") ?? []
            if var part = reading {
                part.events = page.events + part.events
                part.artifacts = HelixSnapshotMerge.artifacts(["artifacts": page.artifacts], adding: ["artifacts": part.artifacts])
                part.kept = HelixSnapshotMerge.kept(older + part.kept, below: part.events)
                part.earlier = page.more
                passage = part
                return true
            }
            prependHistory(page.events, kept: older, artifacts: page.artifacts, hasEarlier: page.more)
            return true
        } catch {
            if !Task.isCancelled, threadID == id, !stopped, !restarting { failure = error.localizedDescription }
            return false
        }
    }

    /// Open a message found by a search, however far back it is.
    func openMessage(_ event: Int64, in thread: String) async {
        let row = "message-\(event)"
        let from = page
        func holds(_ events: [HelixObject]) -> Bool { events.contains { $0.number("id") == event } }
        if threadID != thread || !current || !holds(shownEvents) {
            if threadID == thread, current, holds(events) {
                passage = nil
            } else {
                do {
                    let response = try await transport.send("history.around", ["thread": thread, "event": event])
                    // The user may have gone elsewhere in the meantime.
                    guard page == from, !stopped, !restarting else { return }
                    let part = try HelixPassage.page(response, of: thread, flag: "has_earlier")
                    guard holds(part.events) else { throw CocoaError(.coderReadCorrupt) }
                    passage = HelixPassage(thread: thread, events: part.events, artifacts: part.artifacts,
                                           kept: (response as? HelixObject)?.rows("kept") ?? [], earlier: part.more)
                    joinPassage()
                } catch {
                    if page == from { failure = error.localizedDescription }
                    return
                }
            }
        }
        draft(thread).pinned = false
        show(.chat(thread), row: row)
    }

    func loadLater() async {
        guard let part = reading, connected, !loadingLater, !restarting,
              let after = part.events.last?.number("id") else { return }
        loadingLater = true
        defer { loadingLater = false }
        do {
            let response = try await transport.send("history.after", ["thread": part.thread, "after": after])
            guard !Task.isCancelled, !stopped, !restarting, var part = reading,
                  part.events.last?.number("id") == after else { return }
            let page = try HelixPassage.page(response, of: part.thread, after: after, flag: "has_later")
            part.events += page.events
            part.artifacts += page.artifacts
            passage = part
            joinPassage()
            // The live chat lays its rows out anew, so return to the place read.
            if passage == nil, threadID == part.thread, let draft = drafts[part.thread], !draft.pinned {
                locating = draft.visibleRow
            }
            markViewed()
        } catch {
            if !Task.isCancelled, threadID == part.thread, !stopped, !restarting { failure = error.localizedDescription }
        }
    }

    func leavePassage() {
        passage = nil
        markViewed()
    }

    /// Take over changes to loaded events and views. New events stay out: they
    /// may not follow the last one here.
    func revisePassage(_ fresh: HelixObject) {
        guard var part = passage, part.thread == fresh.string("thread") else { return }
        let events = Dictionary(fresh.rows("events").map { ($0.number("id"), $0) }) { $1 }
        let views = Dictionary(fresh.rows("artifacts").map { ($0.string("artifact_id"), $0) }) { $1 }
        var changed = false
        for index in part.events.indices {
            guard let event = events[part.events[index].number("id")] else { continue }
            part.events[index] = event
            changed = true
        }
        for index in part.kept.indices {
            guard let event = events[part.kept[index].number("id")] else { continue }
            part.kept[index] = event
            changed = true
        }
        for index in part.artifacts.indices {
            guard let view = views[part.artifacts[index].string("artifact_id")] else { continue }
            part.artifacts[index] = view
            changed = true
        }
        if changed { passage = part }
    }

    /// Pages are continuous, so a shared event leaves no hole between them.
    func joinPassage() {
        guard let part = reading else { return }
        // Its turns may have been moved out of the chat by a rewind.
        guard part.events.contains(where: { runIndex.runPositions[$0.string("run")] != nil }) else {
            passage = nil
            return
        }
        guard let first = events.first?.number("id"), let last = part.events.last?.number("id"), last >= first else { return }
        let older = part.events.filter { $0.number("id") < first }
        if !older.isEmpty {
            prependHistory(older, kept: part.kept, artifacts: part.artifacts, hasEarlier: part.earlier)
        }
        let pinned = drafts[part.thread]?.pinned ?? true
        passage = nil
        drafts[part.thread]?.pinned = pinned
    }
}
