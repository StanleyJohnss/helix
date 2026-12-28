import Foundation

struct HelixRow: Identifiable {
    enum Kind {
        case user, said, step, note, summary, answer, research, artifact, error, wake, halt
        /// The line at the start of a turn: `tail` while it is live, `header` once
        /// it has ended. Both share one row ID, so the line stays where it is.
        case header(disclosure: Bool), tail(disclosure: Bool)
        case question(answerEvent: Int64?)
        case edits(HelixTurnEdits)
        case agent(HelixActivityItem), continued(HelixActivityItem)
        case returned(HelixActivityItem)
        case group(HelixOperationGroup)
        case command(HelixOperation)
    }
    let id: String
    let kind: Kind
    let record: HelixObject
    let owner: String
    var nested = false
    var followsAgent = false
    // Keep row IDs stable for scrolling. Reviewing a finished answer starts
    // with fresh disclosures, even if the chat was away when the run ended.
    var expansionPrefix = ""
    var turnKey: String { expansionPrefix + owner }
    private var detailKey: String { expansionPrefix + id }

    var inset: CGFloat {
        if nested { return 19 }
        switch kind {
        case .step, .summary, .wake, .returned, .continued, .group, .command, .halt, .research: return 10
        default: return 0
        }
    }

    /// Whether the reader has opened what this row discloses.
    func isOpen(_ expanded: [String: Bool]) -> Bool {
        switch kind {
        case .header, .tail: expanded[turnKey] == true
        case .group(let group): group.open
        default: expanded[detailKey] == true
        }
    }

    @MainActor
    func toggle(session: HelixSession, draft: HelixDraft, open: Bool? = nil) {
        flip(draft, open: open)
        session.objectWillChange.send()
    }

    @MainActor
    func flip(_ draft: HelixDraft, open: Bool? = nil) {
        let newState: Bool
        switch kind {
        case .header, .tail:
            newState = open ?? (draft.expanded[turnKey] != true)
            draft.expanded[turnKey] = newState
        case .group(let group):
            newState = open ?? !group.open
            draft.expanded[turnKey] = true
            draft.expanded[detailKey] = newState
        case .command, .step, .summary:
            newState = open ?? !(draft.expanded[detailKey] == true)
            draft.expanded[turnKey] = true
            draft.expanded[detailKey] = newState
        default:
            return
        }
    }

    static func activity(_ events: [HelixObject]) -> [HelixObject] {
        HelixActivityReceipts.merge(events)
    }

    /// Finished agents eventually fall off the recent activity list, but
    /// their transcripts remain addressable by the original chat and run.
    @MainActor private static func agentItems(_ session: HelixSession) -> [String: HelixActivityItem] {
        guard session.current, let thread = session.threadID else { return [:] }
        var items = Dictionary(uniqueKeysWithValues: HelixActivityItem.items(.subagent, in: session).map { ($0.run, $0) })
        guard session.runs.count > session.rootPositions.count + items.count else { return items }
        // A cold run only needs a row if this page refers to it. In particular
        // a parent receipt can be visible without the original assignment.
        var referenced = Set<String>()
        var assignments: [String: HelixObject] = [:], summaries: [String: String] = [:]
        for event in session.shownEvents {
            let id = event.string("run")
            referenced.insert(id)
            switch event.string("kind") {
            case "activity" where event.object("data").string("tool") == "agent":
                assignments[id] = event
            case "assistant":
                summaries[id] = event.string("text")
            case "job":
                let data = event.object("data"), child = data.string("child")
                guard !child.isEmpty else { continue }
                referenced.insert(child)
                if summaries[child] == nil { summaries[child] = data.string("summary") }
            case "tool", "result":
                referenced.insert(event.object("data").string("operation_id"))
            default: break
            }
        }
        for id in referenced where !id.isEmpty && items[id] == nil {
            guard var child = session.run(id: id), !child.string("parent").isEmpty,
                  child.string("thread") == thread else { continue }
            let assignment = assignments[id] ?? [:]
            child["event"] = assignment
            let task = assignment.string("text")
            child["title"] = assignment.object("data").actionTitle ?? String(task.prefix(192))
            if let summary = summaries[id] { child["summary"] = String(summary.prefix(1025)) }
            items[id] = HelixActivityItem(kind: .subagent, record: child, thread: thread, in: session)
        }
        return items
    }

    /// Rows are individual lazy children, including within a single long task.
    /// Only root turns render as messages. Child events keep their owner ID.
    @MainActor static func make(_ session: HelixSession, expanded: [String: Bool]) -> [HelixRow] {
        guard session.current, !session.composingNewChat else { return [] }
        let runs = session.runs
        var owners: [String: String] = [:]
        func root(_ run: String) -> String {
            if let owner = owners[run] { return owner }
            var owner = run
            for _ in 0..<16 {
                guard let parent = session.run(id: owner)?.string("parent"), !parent.isEmpty else { break }
                owner = parent
            }
            owners[run] = owner
            return owner
        }
        let agents = agentItems(session)
        // The assignment anchors a single child row. Leave the child's tool
        // payloads and receipts in its own transcript instead of merging and
        // immediately discarding them here. A page missing the assignment
        // still needs normal receipt matching to find its first visible row.
        var assigned = Set<String>()
        var events: [String: [HelixObject]] = [:]
        var replyEvents: [String: Int64] = [:]
        for event in session.keptEvents + session.shownEvents {
            if event.string("kind") == "answer" {
                replyEvents[event.questionID] = event.number("id")
            }
            let run = event.string("run")
            if assigned.contains(run) {
                switch event.string("kind") {
                case "ask", "answer", "artifact", "error": break
                case "activity" where event.object("data").flag("continued"): break
                default: continue
                }
            } else if agents[run] != nil, event.string("kind") == "activity", event.object("data").string("tool") == "agent" {
                assigned.insert(run)
            }
            events[root(run), default: []].append(event)
        }
        // Open questions live with the composer, including when the original
        // event has scrolled out of the service's current window.
        let questions = Dictionary(grouping: session.snapshot.rows("questions").filter {
            $0.string("status") != "open"
        }) { root($0.string("run")) }
        let artifacts = Dictionary(grouping: session.shownArtifacts) { root($0.string("run")) }
        // A passage ends before the latest activity, so its last task may go on.
        let passage = session.reading != nil
        let unfinished = session.reading?.events.last.map { root($0.string("run")) }
        var rows: [HelixRow] = []
        for index in session.rootPositions {
            let run = runs[index]
            let id = run.recordID
            if passage || session.hasEarlier && !run.isActive, events[id] == nil && artifacts[id] == nil { continue }
            let history = activity(events[id] ?? [])
            // The composer owns the wait control. A live update belongs between
            // the steps it describes, without opening the entire turn.
            let waitingAtComposer = HelixWait.showsCountdown(run, in: session) && session.active?.recordID == id
            let inline = waitingAtComposer || (run.string("status") == "running" && history.contains {
                $0.string("kind") == "commentary" && $0.string("run") == id &&
                    !$0.string("text").isEmpty && !$0.object("data").flag("public_research")
            })
            let prefix = run.string("status") == "completed" ? "review-" : ""
            let visible = inline || expanded[prefix + id] == true
            // A page can begin inside a task. A follow-up or a correction in it
            // is not the message that began the task.
            let first = history.first {
                guard $0.string("kind") == "user", $0.string("run") == id else { return false }
                let data = $0.object("data")
                return data["followup_id"] == nil && !data.flag("correction")
            }
            if let first {
                rows.append(HelixRow(id: "prompt-" + id, kind: .user, record: first, owner: id))
            }
            let start = rows.endIndex
            var disclosure = false
            var placed = Set<String>()
            func add(_ kind: Kind, _ key: String, _ record: HelixObject, detail: Bool = false, nested: Bool = false) {
                if detail {
                    disclosure = true
                    if !visible { return }
                }
                if placed.insert(key).inserted {
                    var row = HelixRow(id: key, kind: kind, record: record, owner: id, nested: nested, expansionPrefix: prefix)
                    if case .agent = kind, case .agent = rows.last?.kind { row.followsAgent = true }
                    rows.append(row)
                }
            }
            // Keep the pair at the prompt, or at the answer when a page starts between them.
            let answers = questions[id] ?? []
            func receipt(_ question: HelixObject) {
                let key = question.recordID
                add(.question(answerEvent: replyEvents[key]), "question-" + key, question)
            }
            let objects = artifacts[id] ?? []
            // A compact wake control leaves the note in the transcript.
            let waitShownInStatus = HelixWait.isResting(run) ? 0 : run.number("wait_id")
            var bundle: [HelixOperation] = []
            func addOperation(_ operation: HelixOperation, nested: Bool) {
                let kind: Kind
                if operation.activity == "summary" { kind = .summary }
                else { kind = operation.usesToolRow ? .step : .command(operation) }
                add(kind, operation.id, operation.event, nested: nested)
            }
            func flushActions() {
                guard let first = bundle.first else { return }
                defer { bundle.removeAll(keepingCapacity: true) }
                let nested = inline || bundle.count > 1
                if nested {
                    let group = HelixOperationGroup(first: first, operations: bundle) { expanded[prefix + $0] }
                    add(.group(group), group.id, first.event)
                    if !group.open { return }
                }
                for operation in bundle { addOperation(operation, nested: nested) }
            }
            for event in history {
                let runID = event.string("run")
                let isRoot = runID == id
                let kind = event.string("kind")
                let data = event.object("data")
                // When an agent has its own detail view, represent its
                // assignment, work and completion with one stable row.
                let agentID: String
                if !isRoot { agentID = runID }
                else if kind == "job" { agentID = data.string("child") }
                else if data.string("tool") == "agent" { agentID = data.string("operation_id") }
                else { agentID = "" }
                if let agent = agents[agentID] {
                    if !placed.contains("agent-" + agentID) {
                        flushActions()
                        add(.agent(agent), "agent-" + agentID, agent.event, detail: true)
                    }
                    // A continuation keeps the child ID and has a new receipt.
                    if !isRoot && data.string("tool") == "agent_message" && data.flag("continued") {
                        flushActions()
                        add(.continued(agent), "continue-\(event.number("id"))", event, detail: true)
                    }
                    if isRoot && kind == "job" && ["completed", "failed", "interrupted", "cancelled"].contains(data.string("status")) {
                        flushActions()
                        let key = "return-" + agentID
                        let revision = data.number("revision")
                        add(.returned(agent), revision > 1 ? key + "-\(revision)" : key, event, detail: true)
                    }
                    if !["ask", "answer", "artifact", "error"].contains(kind) { continue }
                }
                if kind == "summary" && (!isRoot || event.string("text").isEmpty) { continue }
                if let operation = HelixOperation(event, runStatus: isRoot ? run.string("status") : session.run(id: runID)?.string("status") ?? "") {
                    disclosure = true
                    if !visible { continue }
                    // Keep the same group row when a running step receives its result.
                    if let previous = bundle.last, previous.event.string("run") != runID { flushActions() }
                    bundle.append(operation)
                    continue
                }
                flushActions()
                let key = "event-\(id)-\(event.number("id"))"
                switch kind {
                case "user" where isRoot:
                    if first?.number("id") != event.number("id") { add(visible ? .said : .user, key, event) }
                case "assistant" where isRoot: add(.answer, key, event)
                // An agent's error is news while the turn works, and a step after it.
                case "error": add(.error, key, event, detail: !isRoot && !run.isActive)
                case "ask", "answer":
                    if let match = answers.first(where: { $0.recordID == event.questionID }) {
                        receipt(match)
                    } else if kind == "answer", isRoot {
                        // Retain an older, unlinked answer even without a question record.
                        add(visible ? .said : .user, key, event)
                    }
                case "artifact":
                    let artifact = data.string("artifact_id")
                    if let match = objects.first(where: { $0.string("artifact_id") == artifact }) {
                        add(.artifact, "artifact-" + artifact, match)
                    }
                case "commentary" where isRoot:
                    if data.flag("public_research") && !data.rows("citations").isEmpty {
                        add(.research, key, event, detail: true)
                    } else if !event.string("text").isEmpty { add(.note, key, event, detail: true) }
                case "status":
                    if isRoot && ["resume", "timer", "offline"].contains(data.string("phase")) {
                        add(.wake, key, event, detail: true)
                    } else if isRoot && data.string("phase") == "waiting"
                                && event.number("id") != waitShownInStatus && !data.string("wait_note").isEmpty {
                        add(.wake, key, event, detail: true)
                    } else if data["schedule"] != nil || event.string("text") == "This scheduled run was superseded." {
                        add(.step, key, event, detail: true)
                    }
                case "tool", "job", "activity", "result", "assistant", "commentary":
                    add(.step, key, event, detail: true)
                default: break
                }
            }
            flushActions()
            if !passage && !session.hasEarlier {
                for item in answers { receipt(item) }
            }
            if run.string("status") == "cancelled" && disclosure && id != unfinished { add(.halt, "halt-" + id, run, detail: true) }
            for item in objects { add(.artifact, "artifact-" + item.string("artifact_id"), item) }
            if !run.string("error").isEmpty && id != unfinished && !history.contains(where: { $0.string("kind") == "error" && $0.string("run") == id }) {
                add(.error, "failure-" + id, ["text": run.string("error")])
            }
            // A passage may stop before the end of this turn. Keep its card
            // with the final reply instead of repeating it on every page.
            if let edits = HelixTurnEdits(run), id != unfinished || history.contains(where: {
                $0.string("kind") == "assistant" && $0.string("run") == id
            }) {
                add(.edits(edits), "edits-" + id, run)
            }
            if run.isActive {
                if passage || waitingAtComposer { continue }
                rows.insert(HelixRow(id: "run-" + id, kind: .tail(disclosure: disclosure && !inline), record: run, owner: id), at: start)
            } else if disclosure || !history.isEmpty || ["failed", "cancelled"].contains(run.string("status")) {
                // Keep a collapsed run summary directly above the final reply,
                // never floating above a follow-up message or answered question.
                let anchor: Int
                if visible {
                    anchor = start
                } else {
                    anchor = rows[start...].lastIndex {
                        switch $0.kind {
                        case .user, .said, .question: true
                        default: false
                        }
                    }.map { $0 + 1 } ?? start
                }
                rows.insert(HelixRow(id: "run-" + id, kind: .header(disclosure: disclosure), record: run,
                                     owner: id, expansionPrefix: prefix), at: anchor)
            }
        }
        return rows
    }
}

/// Anchored to the visible assignment and receipt, not to a guessed row
/// height. The same lane stays open through grouped tools and split Markdown.
struct HelixThreadLane {
    enum Edge { case start, through, join, stop, fail, open }
    let hue: HelixHue
    let column: Int
    var edge: Edge
}

extension HelixRow {
    static func lanes(in rows: [HelixRow]) -> [String: [HelixThreadLane]] {
        var result: [String: [HelixThreadLane]] = [:]
        var active: [String: HelixThreadLane] = [:]
        for (index, row) in rows.enumerated() {
            var closed: String?
            switch row.kind {
            case .agent(let agent), .continued(let agent):
                let taken = Set(active.values.map(\.column))
                var column = 1
                while taken.contains(column) { column += 1 }
                active[agent.id] = HelixThreadLane(hue: agent.hue, column: column, edge: .start)
            case .returned(let agent):
                active[agent.id]?.edge = switch row.record.object("data").string("status") {
                case "cancelled": .stop
                case "failed", "interrupted": .fail
                default: .join
                }
                closed = agent.id
            case .halt:
                for key in active.keys { active[key]?.edge = .stop }
            default: break
            }
            guard !active.isEmpty else { continue }
            let last = index + 1 == rows.endIndex || rows[index + 1].owner != row.owner
            if last {
                for key in active.keys where active[key]?.edge == .through { active[key]?.edge = .open }
            }
            result[row.id] = active.values.sorted { $0.column < $1.column }
            if last { active.removeAll(keepingCapacity: true) }
            else if case .halt = row.kind { active.removeAll(keepingCapacity: true) }
            else if let closed { active.removeValue(forKey: closed) }
            else {
                switch row.kind {
                case .agent(let agent), .continued(let agent): active[agent.id]?.edge = .through
                default: break
                }
            }
        }
        return result
    }
}
