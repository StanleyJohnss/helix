import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, said, step, asked, note, summary, answer, research, question, artifact, error, wake, halt
        /// The line at the start of a turn: `tail` while it is live, `header` once
        /// it has ended. Both share one row ID, so the line stays where it is.
        case header(disclosure: Bool), tail(disclosure: Bool)
        case agent(HelixActivityItem)
        case returned(HelixActivityItem)
        case group(HelixOperationGroup)
        case command(HelixOperation)
    }
    let id: String
    let kind: Kind
    let record: HelixObject
    let owner: String
    var nested = false

    var inset: CGFloat {
        if nested { return 34 }
        switch kind {
        case .step, .summary, .wake, .agent, .returned, .group, .command, .halt, .research: return 10
        default: return 0
        }
    }

    /// Whether the reader has opened what this row discloses.
    func isOpen(_ expanded: [String: Bool]) -> Bool {
        switch kind {
        case .header, .tail: expanded[owner] == true
        case .group(let group): group.open
        default: expanded[id] == true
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
            newState = open ?? (draft.expanded[owner] != true)
            draft.expanded[owner] = newState
        case .group(let group):
            newState = open ?? !group.open
            draft.expanded[owner] = true
            draft.expanded[id] = newState
        case .command, .step:
            newState = open ?? !(draft.expanded[id] == true)
            draft.expanded[owner] = true
            draft.expanded[id] = newState
        default:
            return
        }
    }

    /// Match operation and background job receipts by stable ID. An early
    /// completion may have arrived before the response to the queue call.
    static func activity(_ events: [HelixObject]) -> [HelixObject] {
        var receipts: [String: HelixObject] = [:], jobs: [String: HelixObject] = [:]
        var tools = Set<String>(), workspace = Set<String>()
        for event in events {
            let kind = event.string("kind")
            if kind == "job" {
                let data = event.object("data")
                if !data.string("job").isEmpty { jobs[data.string("job")] = data }
                continue
            }
            guard kind == "tool" || kind == "result" else { continue }
            let data = event.object("data")
            let operation = data.string("operation_id")
            guard !operation.isEmpty else { continue }
            if kind == "result" {
                receipts[operation] = event
            } else {
                tools.insert(operation)
                if data.string("tool") == "workspace" { workspace.insert(operation) }
            }
        }
        return events.compactMap { event in
            switch event.string("kind") {
            case "result": return tools.contains(event.object("data").string("operation_id")) ? nil : event
            case "job": return workspace.contains(event.object("data").string("job")) ? nil : event
            case "tool": break
            default: return event
            }
            var data = event.object("data")
            let operation = data.string("operation_id")
            if data.string("tool") == "research" && receipts[operation] == nil { return nil }
            var merged = event
            if let receipt = receipts[operation] {
                if receipt.string("text") != "Result" {
                    merged["text"] = receipt.string("text") + " · " + event.string("text")
                } else if ["artifact", "ask", "wait", "research"].contains(data.string("tool")) { return nil }

                data.merge(receipt.object("data")) { prior, next in next is NSNull ? prior : next }
                if receipt.string("text").lowercased().contains("error") { data["status"] = "failed" }
            }
            if let job = jobs[operation] {
                // A queued job calls its executor "bash". Keep the tool record's
                // workspace identity and change only its live outcome fields.
                for field in ["job", "status", "output", "preview", "error", "duration_ms", "source_id", "exit_code", "path", "bytes"] {
                    if let value = job[field], !(value is NSNull) { data[field] = value }
                }
                if !job.string("error").isEmpty { data["status"] = "failed" }
            }
            merged["data"] = data
            return merged
        }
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
        var assignments: [String: HelixObject] = [:]
        for event in session.shownEvents {
            let id = event.string("run")
            referenced.insert(id)
            switch event.string("kind") {
            case "activity" where event.object("data").string("tool") == "agent":
                assignments[id] = event
            case "job":
                referenced.insert(event.object("data").string("child"))
            case "tool", "result":
                referenced.insert(event.object("data").string("operation_id"))
            default: break
            }
        }
        for id in referenced where !id.isEmpty && items[id] == nil {
            guard var child = session.run(id: id), !child.string("parent").isEmpty,
                  child.string("thread") == thread else { continue }
            if let assignment = assignments[child.recordID] {
                child["event"] = assignment
                child["title"] = assignment.string("text")
            }
            items[child.recordID] = HelixActivityItem(kind: .subagent, record: child, thread: thread,
                                                      hue: session.agentHues[child.recordID] ?? .azure)
        }
        return items
    }

    /// Rows are individual lazy children, including within a single long task.
    /// Only root turns render as messages. Child events keep their owner ID.
    @MainActor static func make(_ session: HelixSession, expanded: [String: Bool], viewsInPlace: Bool = !HelixPerf.swiftUIList) -> [HelixRow] {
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
        // A view from before the window goes with the turn's other views, below
        // its steps. A lazy stack cannot scroll over tall views above many rows
        // that it has not measured.
        for event in session.keptEvents.filter({ viewsInPlace || $0.string("kind") != "artifact" }) + session.shownEvents {
            let run = event.string("run")
            if assigned.contains(run) {
                switch event.string("kind") {
                case "ask", "artifact", "error": break
                default: continue
                }
            } else if agents[run] != nil, event.string("kind") == "activity", event.object("data").string("tool") == "agent" {
                assigned.insert(run)
            }
            events[root(run), default: []].append(event)
        }
        // Open decisions live with the composer, including when the original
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
            // Steps stay under the turn's line until the reader opens them,
            // while it works and after it ends.
            let visible = expanded[id] == true
            let history = activity(events[id] ?? [])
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
                if placed.insert(key).inserted { rows.append(HelixRow(id: key, kind: kind, record: record, owner: id, nested: nested)) }
            }
            let answers = questions[id] ?? []
            let objects = artifacts[id] ?? []
            // A compact wake control leaves the note in the transcript.
            let waitShownInStatus = HelixWait.isResting(run) ? 0 : run.number("wait_id")
            var bundle: [HelixOperation] = []
            func flushActions() {
                guard let first = bundle.first else { return }
                defer { bundle.removeAll(keepingCapacity: true) }
                let nested = bundle.count > 1
                if nested {
                    let group = HelixOperationGroup(first: first, operations: bundle, choices: expanded)
                    add(.group(group), group.id, first.event)
                    if !group.open { return }
                }
                for operation in bundle {
                    let kind: Kind = operation.usesToolRow ? .step : .command(operation)
                    add(kind, operation.id, operation.event, nested: nested)
                }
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
                    if isRoot && kind == "job" && ["completed", "failed", "cancelled"].contains(data.string("status")) {
                        flushActions()
                        add(.returned(agent), "return-" + agentID, event, detail: true)
                    }
                    if !["ask", "artifact", "error"].contains(kind) { continue }
                }
                if let operation = HelixOperation(event, runStatus: isRoot ? run.string("status") : session.run(id: runID)?.string("status") ?? "") {
                    disclosure = true
                    if !visible { continue }
                    if let previous = bundle.last, previous.event.string("run") != runID { flushActions() }
                    bundle.append(operation)
                    continue
                }
                flushActions()
                let key = "event-\(id)-\(event.number("id"))"
                switch kind {
                case "user" where isRoot:
                    if first?.number("id") != event.number("id") { add(visible ? .said : .user, key, event) }
                case "answer" where isRoot: add(visible ? .said : .user, key, event)
                case "assistant" where isRoot: add(.answer, key, event)
                // An agent's error is news while the turn works, and a step after it.
                case "error": add(.error, key, event, detail: !isRoot && !run.isActive)
                case "ask":
                    let question = data.string("question", data.string("question_id"))
                    if let match = answers.first(where: { $0.recordID == question }) {
                        add(visible ? .asked : .question, "question-" + question, match,
                            detail: match.string("status") == "answered")
                    }
                case "artifact":
                    let artifact = data.string("artifact_id")
                    if let match = objects.first(where: { $0.string("artifact_id") == artifact }) {
                        add(.artifact, "artifact-" + artifact, match)
                    }
                case "summary" where isRoot:
                    if !event.string("text").isEmpty { add(.summary, key, event, detail: true) }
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
                case "tool", "job", "activity", "result", "assistant", "commentary", "answer":
                    add(.step, key, event, detail: true)
                default: break
                }
            }
            flushActions()
            if !passage && !session.hasEarlier {
                for item in answers {
                    add(.question, "question-" + item.recordID, item, detail: item.string("status") == "answered")
                }
            }
            if run.string("status") == "cancelled" && disclosure && id != unfinished { add(.halt, "halt-" + id, run, detail: true) }
            for item in objects { add(.artifact, "artifact-" + item.string("artifact_id"), item) }
            if !run.string("error").isEmpty && id != unfinished && !history.contains(where: { $0.string("kind") == "error" && $0.string("run") == id }) {
                add(.error, "failure-" + id, ["text": run.string("error")])
            }
            if run.isActive {
                if passage { continue }
                rows.insert(HelixRow(id: "run-" + id, kind: .tail(disclosure: disclosure), record: run, owner: id), at: start)
            } else if disclosure || !history.isEmpty || ["failed", "cancelled"].contains(run.string("status")) {
                rows.insert(HelixRow(id: "run-" + id, kind: .header(disclosure: disclosure), record: run, owner: id), at: start)
            }
        }
        return rows
    }
}

/// Geometry and local controls can redraw many times between snapshots.
/// Keep just the current chat's last projection for the lifetime of its view.
@MainActor private final class HelixTranscriptRows {
    private var revision: UInt64?
    private var connected = false
    private var expanded: [String: Bool] = [:]
    private var rows: [HelixRow] = []

    func current(_ session: HelixSession, expanded: [String: Bool]) -> [HelixRow] {
        if revision != session.snapshotVersion || connected != session.connected || self.expanded != expanded {
            connected = session.connected
            rows = HelixRow.make(session, expanded: expanded)
            revision = session.snapshotVersion
            self.expanded = expanded
        }
        return rows
    }
}

/// A place inside a row. An answer can be many screens tall.
struct HelixRowSpot {
    /// From the top of the row to the top of the viewport.
    let offset: CGFloat
    let row: CGSize
    let viewport: CGFloat

    /// Both the row and the viewport put this point on one line.
    var anchor: UnitPoint {
        abs(row.height - viewport) < 1 ? .top : UnitPoint(x: 0.5, y: offset / (row.height - viewport))
    }

    /// Another width wraps the text elsewhere. At the same width a row only grows below.
    func offset(in size: CGSize) -> CGFloat {
        guard size.width != row.width, size.width > 0, row.height > 0 else { return offset }
        // Wrapping changes the height at most as much as the width. More is new text.
        let width = row.width / size.width
        return offset * min(max(size.height / row.height, min(1, width)), max(1, width))
    }
}

/// Where the rows stand in the transcript. Views do not observe it.
@MainActor final class HelixRowPlaces {
    var frames: [String: CGRect] = [:]
    weak var monitor: HelixScrollMonitor.Monitor?

    /// The row at the top of the viewport, or the first one below it.
    private func top() -> (String, HelixRowSpot)? {
        guard let monitor else { return nil }
        let visible = monitor.reading
        let row = frames.filter { $0.value.minY <= visible.minY + 1 && $0.value.maxY > visible.minY - 12 }.max { $0.value.minY < $1.value.minY }
            ?? frames.filter { $0.value.minY > visible.minY && $0.value.minY < visible.maxY }.min { $0.value.minY < $1.value.minY }
        guard let row else { return nil }
        return (row.key, HelixRowSpot(offset: visible.minY - row.value.minY, row: row.value.size, viewport: visible.height))
    }

    private var held: (row: String, spot: HelixRowSpot, until: TimeInterval)?

    /// A row was laid out. After a change of width the text settles over
    /// several passes, so measure all of them from the one place before it.
    func update(_ frame: CGRect, for row: String, reading spot: HelixRowSpot?) -> HelixRowSpot? {
        let old = frames.updateValue(frame, forKey: row)
        guard let spot, old != frame else { return nil }
        let now = ProcessInfo.processInfo.systemUptime
        if let held, held.row == row, now < held.until {
            // Only the width extends it. A reply can go on growing for minutes.
            if let old, old.width != frame.width { self.held?.until = now + 0.5 }
        } else if let old, old.width != frame.width {
            // It may have grown since the reader stopped, but not while it still opens.
            let size = old.width == spot.row.width ? old.size : spot.row
            held = (row, HelixRowSpot(offset: spot.offset, row: size, viewport: spot.viewport), now + 0.5)
        } else {
            return HelixRowSpot(offset: spot.offset, row: frame.size, viewport: spot.viewport)
        }
        return held.flatMap { restore($0.spot, in: row) }
    }

    /// Back to a saved place. Rows of a lazy stack get their real heights only
    /// on screen, so keep it for a moment, unless the reader scrolls.
    func hold(_ spot: HelixRowSpot, in row: String) {
        let until = ProcessInfo.processInfo.systemUptime + 0.5
        held = (row, spot, until)
        waiting = false
        monitor?.placing = until
    }

    /// Back to a place after its row was laid out again.
    func restore(_ spot: HelixRowSpot, in row: String) -> HelixRowSpot? {
        guard let monitor, let frame = frames[row] else { return nil }
        let offset = spot.offset(in: frame.size)
        if abs(monitor.reading.minY - frame.minY - offset) > 1 { monitor.scroll(to: frame.minY + offset) }
        return HelixRowSpot(offset: offset, row: frame.size, viewport: monitor.reading.height)
    }

    /// A jump that the end of the chat stopped short of its row follows the end.
    func settle(on row: String, in draft: HelixDraft) {
        guard held?.row == row, let monitor, let frame = frames[row] else { return }
        let reading = monitor.reading
        if monitor.bounds.height - reading.maxY <= 1, frame.minY > reading.minY + 1 { draft.pinned = true }
    }

    /// The last click on a line, until the reader scrolls.
    private var clicked: (number: Int, height: CGFloat, landed: Bool)?
    private var clicks = 0

    private var atEnd: Bool { monitor.map { $0.bounds.height - $0.reading.maxY <= 1 } ?? false }

    func click() -> Int {
        clicks += 1
        clicked = (clicks, monitor?.bounds.height ?? 0, false)
        return clicks
    }

    /// New heights left the chat at its end. Output may move the end away again
    /// before the click settles.
    func land() {
        if let height = clicked?.height, let monitor, monitor.bounds.height != height, atEnd { clicked?.landed = true }
    }

    func scrolledByHand() { clicked = nil }

    /// Follow the end again if the click left the chat there.
    func follow(_ number: Int, in draft: HelixDraft) {
        guard let clicked, clicked.number == number, let monitor else { return }
        self.clicked = nil
        guard clicked.landed || atEnd else { return }
        draft.pinned = true
        monitor.scroll(to: monitor.bounds.height - monitor.reading.height)
    }

    /// The reader jumped to rows that a lazy stack has yet to lay out.
    private(set) var waiting = false

    /// Remember where the reader is now.
    func record(in draft: HelixDraft) {
        held = nil
        let place = top()
        waiting = place == nil
        guard let (row, spot) = place else { return }
        draft.visibleRow = row
        draft.visibleSpot = spot
    }
}

#if HELIX_UI_TESTING
extension Notification.Name { static let helixClickTurn = Notification.Name("helixClickTurn") }
@MainActor final class HelixTurnClick {
    var before: CGFloat?
    var open = false
    var place: () -> CGFloat? = { nil }
}
#endif

@MainActor struct HelixChat: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    @ObservedObject private var daily = HelixDaily.shared
    private var expanded: [String: Bool] { draft.expanded }
    /// The daily card of this empty chat has been on screen.
    @State private var dailySeen: String?
    // The button and its overlay are siblings. Rebuild both on a web reading.
    @ObservedObject private var usageWebsite = UsageWebsite.shared
    @State private var meter: (thread: String, meter: HelixUsageControl.Meter)?
    @State private var transcript = HelixTranscriptRows()
    @State private var places = HelixRowPlaces()
    @State private var away = false
    @State private var seeking: String?
    /// The part the user has just opened. Only its rows rise into place.
    @State private var unfolded = Date.distantPast

    var body: some View {
        GeometryReader { area in
            let usage = HelixUsageControl(session: session, selected: Binding {
                meter?.thread == threadID ? meter?.meter : nil
            } set: { next in
                if let next { meter = (threadID, next) } else if meter?.thread == threadID { meter = nil }
            })
            VStack(spacing: 0) {
                HelixRewindBanner(session: session, threadID: threadID)
                ZStack {
                    if !HelixPerf.swiftUIList && !HelixPerf.emptyTranscript {
                        HelixTranscriptList(session: session, threadID: threadID, draft: draft)
                    }
                    if !session.current {
                        HelixChatLoading().id(threadID)
                    } else if session.runs.isEmpty {
                        emptyChat.id(threadID)
                    } else if HelixPerf.swiftUIList && !HelixPerf.emptyTranscript {
                        HelixStreamed { conversation }
                    }
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipped()
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height, usage: usage)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlayPreferenceValue(MeterAnchors.self) { anchors in usage.panel(anchors) }
            .sheet(item: $session.rewindTarget) { HelixRewindSheet(session: session, target: $0) }
        }
    }

    private var emptyChat: some View {
        // The composer and news from other chats come first. In a small window
        // the coil shrinks, then the daily card goes, then the coil, then the news.
        ViewThatFits(in: .vertical) {
            if daily.shown && (session.canStart || session.needsModelSelection) {
                greeting(mark: 112, card: true)
                greeting(mark: 57, card: true)
            }
            greeting(mark: 112)
            greeting(mark: 57)
            greeting(mark: 0)
            greeting(mark: 0, news: 2)
            greeting(mark: 0, news: 0)
        }
        .onAppear { daily.open() }
        // Settings cover the chat for a while. Its page is still the same after that.
        .onDisappear { if session.settingsOpen { daily.keep() } }
        .task(id: "\(daily.shown) \(session.canStart) \(session.connected) \(session.provider.string("account"))") { await prepareTip() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await prepareTip() } }
        .onReceive(NotificationCenter.default.publisher(for: .helixDailyTip)) { _ in Task { await prepareTip() } }
        .onChange(of: session.threads.count) { Task { await prepareTip() } }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// A saved tip is always read. A new one waits until the user looks at the window.
    private func prepareTip() async {
        daily.use(account: session.provider.string("account"))
        guard daily.shown, session.connected, session.canStart || session.needsModelSelection else { return }
        let opening = dailySeen != threadID
        dailySeen = threadID
        await daily.prepare(opening: opening, ask: session.canStart && (NSApp.isActive || session.fixture)) {
            try await session.transport.send($0)
        }
    }

    private func greeting(mark: CGFloat, card: Bool = false, news: Int = 4) -> some View {
        VStack(spacing: 12) {
            if mark > 0 { HelixMark(size: mark) }
            Text("What should Helix take on?").font(type.heading(22))
            if !session.canStart && !session.needsModelSelection {
                Button(session.provider.flag("connected") ? "Review ChatGPT plan…" : "Sign in with ChatGPT…") {
                    session.openSettings("chatgpt")
                }
                .controlSize(.large)
                .buttonStyle(.helixPrimary)
            }
            if news > 0 { HelixSinceLastVisit(session: session, limit: news) }
            if card { HelixDailyPad { session.openSettings("chatgpt") }.padding(.top, 8).padding(.bottom, 12) }
        }
    }

    private var conversation: some View {
        let rows = HelixPerf.time("rows") { transcript.current(session, expanded: expanded) }
        // A single tall answer can dwarf its prompt. Re-estimating the prompt
        // as it leaves a lazy stack changes the scroll range mid-gesture.
        // Keep large histories and offscreen interactive pages lazy.
        let lazy = rows.count > 64 || session.showsEarlier || session.reading != nil || !session.shownArtifacts.isEmpty
        return GeometryReader { size in
            let height = size.size.height
            // A lazy stack leaves out distant rows itself.
            let shelves = lazy ? nil : draft.shelves
            let _ = open(rows, height: height, in: shelves)
            ScrollViewReader { proxy in
                ScrollView {
                    transcriptStack(lazy: lazy) {
                        if session.showsEarlier {
                            pageButton("earlier", "chevron.up", loading: session.loadingEarlier) {
                                // A page shorter than the window has never been scrolled.
                                places.record(in: draft)
                                await session.prependActivity()
                            }
                        }
                        ForEach(rows) { row in
                            HelixRowView(session: session, draft: draft, row: row, open: row.isOpen(expanded), shelves: shelves) { toggle(row) }
                                .padding(.leading, row.inset)
                                .modifier(HelixEntrance(active: arrives(row)))
                                .id(row.id)
                                // In the transcript, so scrolling moves nothing here.
                                .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named("transcript")) }) { frame in
                                    let reading = !draft.pinned && session.threadID == threadID && draft.visibleRow == row.id
                                    if let spot = places.update(frame, for: row.id, reading: reading ? draft.visibleSpot : nil) {
                                        draft.visibleSpot = spot
                                    }
                                    if places.waiting {
                                        DispatchQueue.main.async { if places.waiting { places.record(in: draft) } }
                                    }
                                }
                                .onDisappear { places.frames[row.id] = nil }
                        }
                        if session.reading != nil {
                            pageButton("later", "chevron.down", loading: session.loadingLater) { await session.loadLater() }
                        }
                        Color.clear.frame(height: 6).id("tail")
                    }
                    .frame(maxWidth: 744)
                    .padding(.horizontal, 28)
                    .padding(.top, 12)
                    .frame(maxWidth: .infinity)
                    .coordinateSpace(name: "transcript")
                    .background(HelixScrollMonitor(expectedHeight: height, places: places, shelves: shelves, moved: { [weak draft = draft, places] in
                        if let draft { places.record(in: draft) }
                    }) { [weak draft = draft, weak session = session] pinned in
                        // The end of a passage is not the latest message.
                        draft?.pinned = pinned && session?.reading == nil
                    })
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { _ in
                        if draft.pinned && session.threadID == threadID && shelves?.measuring != true { proxy.scrollTo("tail", anchor: .bottom) }
                    }
                    .onGeometryChange(for: Bool.self, of: { proxy in
                        proxy.frame(in: .named("chat")).maxY > height + 60
                    }, action: { scrolled in
                        away = scrolled
                    })
                }
                .helixCleanScroll()
                // Keep the opaque canvas fixed to the full viewport, outside
                // the moving message column and separate from the composer.
                .background(HelixBackdrop(color: .helixCanvas, decor: true))
                .clipped()
                .coordinateSpace(name: "chat")
                .onAppear {
                    let row = session.locating ?? (draft.pinned ? nil : draft.visibleRow)
                    if let row { locate(row, in: rows, lazy: lazy, with: proxy) }
                    else { proxy.scrollTo("tail", anchor: .bottom) }
                    session.locating = nil
                    draft.shelves.opened(by: places)
                }
                .onDisappear { draft.shelves.close(by: places) }
                #if HELIX_UI_TESTING
                // A click on a turn's line, for checks that cannot use the mouse.
                .onReceive(NotificationCenter.default.publisher(for: .helixClickTurn)) { note in
                    guard let click = note.object as? HelixTurnClick,
                          let row = rows.last(where: { $0.id.hasPrefix("run-") }) else { return }
                    let place = { [places] () -> CGFloat? in
                        guard let frame = places.frames[row.id], let reading = places.monitor?.reading else { return nil }
                        return frame.minY - reading.minY
                    }
                    click.before = place()
                    click.place = place
                    click.open = expanded[row.owner] == true
                    toggle(row)
                }
                #endif
                .onChange(of: session.locating) { _, row in
                    if let row {
                        locate(row, in: rows, lazy: lazy, with: proxy)
                        session.locating = nil
                    }
                }
                .task(id: seeking) {
                    guard let target = seeking else { return }
                    // Old schedule links and a restored reading position can
                    // point behind the initial page. Never page for an Ask.
                    while !Task.isCancelled, session.threadID == threadID, !draft.pinned,
                          session.showsEarlier, await session.loadEarlier() {
                        if Self.targetRow(target, in: transcript.current(session, expanded: expanded)) != nil {
                            session.locating = target
                            break
                        }
                    }
                    if !Task.isCancelled { seeking = nil }
                }
                .onChange(of: session.reading == nil) {
                    // Let the latest rows replace the passage first.
                    DispatchQueue.main.async {
                        if draft.pinned, session.locating == nil, session.threadID == threadID { proxy.scrollTo("tail", anchor: .bottom) }
                    }
                }
                .onChange(of: size.size) {
                    if draft.pinned { proxy.scrollTo("tail", anchor: .bottom) }
                }
                .overlay(alignment: .bottomTrailing) {
                    if (away || session.reading != nil) && height >= 104 {
                        // Use the existing margin. Neither cover the text nor resize the viewport.
                        let margin = max(28, (size.size.width - 744) / 2)
                        let side: CGFloat = margin >= 44 ? 30 : 24
                        HelixIconButton("arrow.down", "Jump to latest", size: side, circular: true) {
                            seeking = nil
                            session.leavePassage()
                            draft.pinned = true
                            proxy.scrollTo("tail", anchor: .bottom)
                        }
                        .background(Color.helixSurface, in: Circle())
                        .overlay(Circle().strokeBorder(Color.helixComposerLine))
                        .shadow(color: .black.opacity(0.08), radius: 4, y: 1)
                        .padding(.trailing, max((margin - side) / 2, margin - side - 10))
                        .padding(.bottom, 7)
                    }
                }
            }
        }
    }

    /// Only the end of a chat opens at once. A place further up needs all of it.
    private func open(_ rows: [HelixRow], height: CGFloat, in shelves: HelixShelves?) {
        guard let shelves else { return }
        let end = draft.pinned && session.locating == nil
        shelves.settled = { [weak draft, places] in if let draft { places.record(in: draft) } }
        shelves.following = { [weak draft] in draft?.pinned == true }
        shelves.open(rows.reversed().compactMap { row in
            switch row.kind {
            case .answer, .note: (row.id, row.record.string("text"))
            default: nil
            }
        }, viewport: end ? height : .infinity)
    }

    @ViewBuilder
    private func transcriptStack<Content: View>(lazy: Bool, @ViewBuilder content: () -> Content) -> some View {
        if lazy {
            LazyVStack(alignment: .leading, spacing: 13, content: content)
        } else {
            VStack(alignment: .leading, spacing: 13, content: content)
        }
    }

    private func pageButton(_ side: String, _ symbol: String, loading: Bool, load: @escaping () async -> Void) -> some View {
        Button {
            Task { await load() }
        } label: {
            HStack(spacing: 6) {
                if loading { ProgressView().controlSize(.mini) }
                else { Image(systemName: symbol) }
                Text(loading ? "Loading \(side) activity…" : "Show \(side) activity")
            }
            .font(.callout)
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(Color.helixTint, in: Capsule())
        }
        .buttonStyle(.plain)
        .disabled(loading || !session.connected)
        .frame(maxWidth: .infinity)
    }

    static func targetRow(_ target: String, in rows: [HelixRow]) -> String? {
        if rows.contains(where: { $0.id == target }) { return target }
        if target.hasPrefix("message-"), let event = Int64(target.dropFirst(8)) {
            // The first message of a task is a row of its own kind.
            return (rows.first { $0.record.number("id") == event }
                ?? rows.last { (1..<event).contains($0.record.number("id")) })?.id
        }
        // A plain answer has no disclosure. A scheduled-task link can still
        // land on its prompt without requesting every earlier page.
        guard target.hasPrefix("run-") else { return nil }
        let owner = String(target.dropFirst(4))
        return rows.first(where: { $0.owner == owner })?.id
    }

    private func locate(_ row: String, in rows: [HelixRow], lazy: Bool, with proxy: ScrollViewProxy) {
        // A saved position can be deep inside a tall answer.
        let spot = draft.visibleRow == row ? draft.visibleSpot : nil
        draft.pinned = false
        draft.visibleRow = row
        draft.visibleSpot = spot
        if let target = Self.targetRow(row, in: rows) {
            seeking = nil
            draft.visibleRow = target
            // After a prepend the lazy stack still has the old row offsets
            // during this update. Let it lay out the new page before scrolling.
            DispatchQueue.main.async {
                guard session.threadID == threadID, !draft.pinned else { return }
                let place = target == row ? spot : nil
                // Rows above a new target also get their real heights only now.
                let aim = place ?? HelixRowSpot(offset: 0, row: .zero, viewport: 0)
                // The saved sizes may be out of date, so this first scroll can
                // miss. It is neither the reader's nor a reason to follow.
                places.hold(aim, in: target)
                if place == nil || places.frames[target] == nil { proxy.scrollTo(target, anchor: place?.anchor ?? .top) }
                // The first layout may have reported the top of the page as the place.
                draft.visibleRow = target
                draft.visibleSpot = place
                DispatchQueue.main.async {
                    guard session.threadID == threadID, !draft.pinned else { return }
                    draft.visibleSpot = places.restore(aim, in: target) ?? aim
                    guard aim.offset == 0 else { return }
                    // The heights below a row in a lazy stack are only known later.
                    DispatchQueue.main.asyncAfter(deadline: .now() + (lazy ? 0.45 : 0)) {
                        // The end of a passage is not the latest message.
                        guard session.threadID == threadID, session.reading == nil, !draft.pinned else { return }
                        places.settle(on: target, in: draft)
                    }
                }
            }
        } else if session.showsEarlier && !row.hasPrefix("question-") && !row.hasPrefix("message-") {
            // Hidden or regrouped activities inside the loaded range cannot
            // be restored by requesting older pages.
            if row.hasPrefix("event-") || row.hasPrefix("operation-") || row.hasPrefix("group-operation-"),
               let suffix = row.split(separator: "-").last, let id = Int64(suffix),
               let first = session.shownEvents.first, id >= first.number("id") { return }
            seeking = row
        }
    }

    private func arrives(_ row: HelixRow) -> Bool {
        switch row.kind {
        case .header, .tail: return false
        default: break
        }
        return Date.now.timeIntervalSince(unfolded) < 0.4
            || abs(Date.now.timeIntervalSince1970 - Double(row.record.number("at"))) < 2.5
    }

    private func toggle(_ row: HelixRow) {
        unfolded = .now
        keep(row)
        row.toggle(session: session, draft: draft)
    }

    /// The line the user clicked stays where it is. A chat that follows its end
    /// would otherwise scroll there and take the line off the screen.
    private func keep(_ row: HelixRow) {
        guard let frame = places.frames[row.id], let reading = places.monitor?.reading else { return }
        let spot = HelixRowSpot(offset: reading.minY - frame.minY, row: frame.size, viewport: reading.height)
        draft.pinned = false
        draft.visibleRow = row.id
        draft.visibleSpot = spot
        let click = places.click()
        places.hold(spot, in: row.id)
        session.locating = row.id
        // It follows the end again if that is where the new height leaves it.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak draft, weak session, places] in
            if let draft, session?.reading == nil { places.follow(click, in: draft) }
        }
    }

    /// A queued message is recorded on delivery, but was sent earlier.
    static func sentAt(_ item: HelixObject) -> Int64 {
        let at = item.object("data").number("sent_at")
        return at > 0 ? at : item.number("at")
    }
}

/// One row of the chat.
@MainActor struct HelixRowView: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let draft: HelixDraft
    let row: HelixRow
    let open: Bool
    var shelves: HelixShelves?
    let toggle: () -> Void

    private func prefix(_ child: Bool, _ item: HelixObject) -> String {
        child ? "Agent " + item.string("run").prefix(6) + " · " : ""
    }

    private func stepTitle(_ item: HelixObject) -> String {
        let data = item.object("data")
        if item.string("kind") == "tool", data.string("status") == "success" {
            switch data.string("tool") {
            case "memory": return "Saved context"
            case "jobs": return "Background work"
            case "extensions": return "Extension"
            case "schedule": return "Schedule"
            default: break
            }
        }
        return item.string("text", item.string("kind").capitalized)
    }

    private static func sent(_ item: HelixObject) -> [HelixSentFile] {
        HelixSentFile.list(item.object("data").strings("files"), paths: item.object("data").strings("paths"))
    }

    var body: some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HelixUserMessage(text: item.string("text"), files: Self.sent(item),
                             places: HelixSession.places(item), at: HelixChat.sentAt(item),
                             rewind: HelixRewindAction.handler(session: session, row: row))
        case .header(let disclosure):
            if disclosure {
                Button {
                    toggle()
                } label: {
                    HelixRunHeader(run: item, open: open)
                }
                .buttonStyle(.plain)
                .accessibilityHint(open ? "Hide activity" : "Show activity")
            } else {
                HelixRunHeader(run: item)
            }
        case .tail(let disclosure):
            HelixWorkingStatus(session: session, run: item,
                               open: disclosure ? open : nil) { toggle() }
        case .halt:
            let cut = session.runs.lazy.filter { $0.string("parent") == item.recordID && $0.string("status") == "cancelled" }.count
            HelixStepLine(icon: .stop, title: "Run stopped",
                          detail: cut == 0 ? "" : cut == 1 ? "1 agent stopped with it" : "\(cut) agents stopped with it")
        case .said:
            VStack(alignment: .leading, spacing: 6) {
                HelixStepLine(icon: .goal, title: item.string("kind") == "answer" ? "Your answer" : "Your message joined this run",
                              ink: .helixConversation, at: HelixChat.sentAt(item))
                HelixSaid(text: item.string("text"), files: Self.sent(item),
                          places: HelixSession.places(item))
            }
        case .asked:
            let answered = item.string("status") == "answered"
            let answers = item.object("answers")
            VStack(alignment: .leading, spacing: 6) {
                HelixStepLine(icon: .ask, title: child ? "An agent asked you" : "Asked you",
                              detail: answered ? "" : "no longer needed", ink: .helixConversation, at: item.number("at"))
                ForEach(item.rows("items"), id: \.recordID) { part in
                    Text(verbatim: part.string("title")).foregroundStyle(Color.helixOutput)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    // The chat records its own answers as the user's step.
                    if child, let answer = answers[part.recordID] as? String { HelixSaid(text: answer) }
                }
                .font(type.regular(13)).padding(.leading, 25)
            }
        case .returned(let agent):
            HelixReturnRow(agent: agent, result: item.object("data")) {
                draft.expanded[row.owner] = true
                session.showActivity(agent)
            }
        case .wake:
            HelixWakeEvent(event: item)
        case .agent(let agent):
            HelixAgentRow(agent: agent) {
                draft.expanded[row.owner] = true
                session.showActivity(agent)
            }
        case .group(let group):
            HelixLogButton(kind: group.kind, title: prefix(child, item) + group.title, open: group.open,
                           failed: group.failed, active: group.running && !group.open,
                           time: group.failed ? "\(group.failures) failed" : "") {
                toggle()
            }
        case .command(let operation):
            HelixCommandRow(session: session, operation: operation, open: open) {
                toggle()
            }
        case .step:
            HelixToolRow(session: session, event: item, title: prefix(child, item) + stepTitle(item),
                         expanded: open) {
                toggle()
            }
        case .summary:
            HelixReasoningSummary(event: item)
        case .note, .answer:
            let data = item.object("data")
            HelixMarkdown(text: item.string("text"), citations: data.rows("citations"),
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"),
                          answeredAt: item.answeredAt)
                .environment(\.helixShelf, shelves.map { HelixShelf(shelves: $0, row: row.id) })
                .padding(.top, item.string("kind") == "commentary" ? 0 : 4)
        case .research:
            let links = item.object("data").rows("citations")
            DisclosureGroup {
                HelixMarkdown(text: item.string("text"), citations: links).padding(.top, 8)
            } label: {
                Label(links.count == 1 ? "Web research · 1 source" : "Web research · \(links.count) sources", systemImage: "globe")
                    .foregroundStyle(.secondary)
            }
        case .question:
            HelixQuestion(session: session, question: item, child: child)
        case .artifact:
            let follow: (String) -> Void = { [draft] text in
                draft.text += draft.text.isEmpty ? text : "\n" + text
                draft.focus += 1
            }
            ArtifactView(artifact: item, onState: { session.saveArtifact(item, state: $0) }, onFollowUp: follow,
                         onDock: { [session] current in
                HelixBrowserBroker.shared.openArtifact(
                    key: "\(item.string("artifact_id"))-\(item.number("revision"))",
                    title: (current["manifest"] as? HelixObject)?.string("title") ?? "Artifact") {
                        ArtifactView.panel(artifact: current, onState: { session.saveArtifact(item, state: $0) },
                                           onFollowUp: follow)
                    }
            })
            .id(item.string("artifact_id") + "-\(item.number("revision"))")
        case .error:
            Label {
                Text(verbatim: prefix(child && !item.string("run").isEmpty, item) + item.string("text")).textSelection(.enabled)
            } icon: {
                Image(systemName: "exclamationmark.triangle")
            }
            .foregroundStyle(Color.helixBad)
        }
    }
}

/// The service answers within a frame or two, so only a longer wait shows.
private struct HelixChatLoading: View {
    @State private var late = false

    var body: some View {
        ZStack { if late { ProgressView() } }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .task {
                try? await Task.sleep(for: .milliseconds(250))
                late = !Task.isCancelled
            }
    }
}

/// One plain step: what happened, a quieter detail and its time.
struct HelixStepLine: View {
    @Environment(\.helixType) private var type
    let icon: HelixIcon
    let title: String
    var detail = ""
    var ink = Color.helixOutput
    var at: Int64 = 0

    var body: some View {
        HStack(spacing: 9) {
            HelixGlyph(icon).foregroundStyle(Color.helixMuted)
            Text(verbatim: title).foregroundStyle(ink).lineLimit(1)
            if !detail.isEmpty { Text(verbatim: detail).foregroundStyle(Color.helixMuted).lineLimit(1) }
            Spacer(minLength: 8)
            if at > 0 {
                Text(Date(timeIntervalSince1970: Double(at)), style: .time)
                    .font(type.regular(12)).monospacedDigit().foregroundStyle(Color.helixMuted).fixedSize()
            }
        }
        .font(type.regular(13))
        .frame(minHeight: 22)
        .accessibilityElement(children: .combine)
    }
}

/// The places and files of a sent message. Each opens in the panel.
private struct HelixSentItems: View {
    let places: [HelixContext]
    let files: [HelixSentFile]

    var body: some View {
        ForEach(places) { place in
            HelixContextChip(item: place) { HelixBrowserBroker.shared.openPlace(place) }
        }
        ForEach(files.indices, id: \.self) { index in
            let file = files[index]
            var folder: ObjCBool = false
            let there = file.path.map { FileManager.default.fileExists(atPath: $0, isDirectory: &folder) } == true
            Button {
                guard let path = file.path else { return }
                if folder.boolValue { NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
                else { HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path)) }
            } label: {
                Label(file.name, systemImage: folder.boolValue ? "folder" : "paperclip")
                    .font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            .buttonStyle(.plain)
            .disabled(!there)
            .help(file.path ?? file.name)
        }
    }
}

/// The user's own words inside a run.
private struct HelixSaid: View {
    @Environment(\.helixType) private var type
    let text: String
    var files: [HelixSentFile] = []
    var places: [HelixContext] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HelixSentItems(places: places, files: files)
            if !text.isEmpty {
                (Text("You").font(type.regular(11)).foregroundColor(.helixMuted) + Text(verbatim: "  " + text).font(type.regular(13)))
                    .lineSpacing(3)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
        }
        .foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 12).padding(.vertical, 6)
        .background(Color.helixBubble, in: HelixShape(14, .continuous))
        .contextMenu { if !text.isEmpty { Button("Copy Message") { HelixFormat.copy(text) } } }
        .padding(.leading, 25)
    }
}

/// A row that opens its agent. The time gives way to a chevron on hover.
private struct HelixAgentRow: View {
    @Environment(\.helixType) private var type
    let agent: HelixActivityItem
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        let detail = agent.running ? agent.progress?.detail ?? "" : agent.state
        Button(action: action) {
            HStack(spacing: 9) {
                HelixStepIcon(kind: .subagent, state: agent.running ? .running : .idle, color: agent.hue.color)
                    .frame(width: 18, height: 18)
                Text(verbatim: agent.title).foregroundStyle(hover ? Color.helixConversation : .helixOutput)
                    .lineLimit(1).layoutPriority(1)
                if !detail.isEmpty {
                    Text(verbatim: detail).foregroundStyle(Color.helixMuted).lineLimit(1)
                }
                Spacer(minLength: 8)
                ZStack(alignment: .trailing) {
                    Group {
                        if agent.active { HelixElapsed(started: agent.record.number("started")) }
                        else { Text(HelixFormat.elapsed(agent.record.number("ended") - agent.record.number("started"))) }
                    }
                    .font(type.regular(12)).monospacedDigit().opacity(hover ? 0 : 1)
                    HelixGlyph(.chevr, size: 12).opacity(hover ? 1 : 0).offset(x: hover ? 0 : -4)
                }
                .fixedSize().layoutPriority(3)
                .foregroundStyle(Color.helixMuted)
            }
            .font(type.regular(13))
            .frame(minHeight: 22)
            .helixRowHover(hover)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .help("View agent activity")
        .accessibilityLabel("Agent · " + agent.title)
        .accessibilityValue(agent.running && !detail.isEmpty ? detail : agent.state)
    }
}

/// The result returned by an agent, linked to its transcript.
private struct HelixReturnRow: View {
    @Environment(\.helixType) private var type
    let agent: HelixActivityItem
    let result: HelixObject
    let action: () -> Void
    @State private var hover = false

    private var text: AttributedString {
        switch result.string("status") {
        case "cancelled": return AttributedString("“\(agent.title)” stopped. Its edits stay in the project.")
        case "failed":
            let reason = result.string("error")
            return AttributedString("“\(agent.title)” failed" + (reason.isEmpty ? "." : ": " + reason))
        default:
            let summary = result.string("summary").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !summary.isEmpty else { return AttributedString("“\(agent.title)” returned without a summary.") }
            let lead = String(summary.prefix(600)).components(separatedBy: "\n\n")
                .first { !$0.hasPrefix("#") } ?? String(summary.prefix(600))
            return (try? AttributedString(markdown: lead, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
                ?? AttributedString(lead)
        }
    }

    var body: some View {
        let status = result.string("status")
        Button(action: action) {
            HStack(alignment: .top, spacing: 9) {
                HelixGlyph(status == "cancelled" ? .stop : .merge)
                    .foregroundStyle(status == "failed" ? Color.helixBad : status == "cancelled" ? .helixMuted : agent.hue.color)
                    .frame(height: 19)
                Text(text).foregroundStyle(status == "cancelled" ? Color.helixOutput : .helixConversation)
                    .lineSpacing(3).lineLimit(4).multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HelixGlyph(.chevr, size: 12).foregroundStyle(Color.helixMuted)
                    .frame(height: 19).opacity(hover ? 1 : 0).offset(x: hover ? 0 : -4)
            }
            .font(type.regular(13))
            .padding(.vertical, 1.5)
            .helixRowHover(hover)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .help("View agent activity")
        .accessibilityLabel("Result of " + agent.title)
        .accessibilityValue(Text(text))
    }
}

extension View {
    /// Step rows light up a little wider than their text.
    func helixRowHover(_ hover: Bool) -> some View {
        contentShape(Rectangle())
            .background {
                HelixShape(8, .continuous).fill(hover ? Color.helixHover : .clear)
                    .padding(.horizontal, -8).padding(.vertical, -4)
            }
    }
}

/// What other chats need, finished or still do, shown where the next task
/// starts. Nothing appears when there is nothing new.
@MainActor private struct HelixSinceLastVisit: View {
    @ObservedObject var session: HelixSession
    let limit: Int

    private func news(_ thread: HelixObject) -> (state: HelixState, note: String, rank: Int)? {
        if let question = session.preferredQuestion(in: thread.recordID) {
            return (.ask, question.rows("items").first?.string("title", "Needs an answer") ?? "Needs an answer", 0)
        }
        if session.hasApproval(in: thread.recordID) { return (.ask, "Needs your approval", 0) }
        if session.hasUnreadResult(thread) {
            return (.done, "Finished " + HelixFormat.date(thread.number("updated")) + ", not read yet", 1)
        }
        guard thread.isActive else { return nil }
        let state = HelixState(thread.string("status")), wait = HelixWait(thread)
        return (state, state == .wait ? wait.wakeTime == nil ? "Waiting" : wait.title : state.label, 2)
    }

    var body: some View {
        let rows = session.threads.filter { !HelixArchive.shared.contains($0) }.compactMap { thread in news(thread).map { (thread: thread, news: $0) } }
            .sorted { $0.news.rank < $1.news.rank }
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 1) {
                Text("Since you were last here")
                    .font(.system(size: 12, weight: .medium)).foregroundStyle(Color.helixMuted)
                    .padding(.horizontal, 12).frame(height: 26)
                ForEach(rows.prefix(limit), id: \.thread.recordID) { row in
                    HelixNewsRow(title: row.thread.string("title", "New Chat"), note: row.news.note, state: row.news.state,
                                 agents: (row.thread["agents"] as? [NSNumber])?.map { HelixHue.agent($0.intValue) } ?? []) {
                        if let question = session.preferredQuestion(in: row.thread.recordID) { session.showQuestion(question) }
                        else { session.show(.chat(row.thread.recordID)) }
                    }
                }
            }
            .frame(maxWidth: 460)
            .padding(.top, 12)
        }
    }
}

private struct HelixNewsRow: View {
    let title: String
    let note: String
    let state: HelixState
    let agents: [HelixHue]
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                HelixStrand(state: state)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: title).font(.system(size: 13, weight: .medium))
                    Text(verbatim: note).font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                }
                .lineLimit(1).multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if !agents.isEmpty { HelixPips(hues: agents) }
                HelixGlyph(.chevr, size: 12).foregroundStyle(Color.helixMuted)
                    .opacity(hover ? 1 : 0).offset(x: hover ? 0 : -4)
            }
            .padding(.horizontal, 12).frame(height: 50)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(12, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .accessibilityElement(children: .combine)
    }
}

private struct HelixUserMessage: View {
    @Environment(\.helixType) private var type
    let text: String
    let files: [HelixSentFile]
    let places: [HelixContext]
    let at: Int64
    var rewind: (() -> Void)?
    @State private var hover = false

    var body: some View {
        VStack(alignment: .trailing, spacing: 3) {
            VStack(alignment: .leading, spacing: 7) {
                HelixSentItems(places: places, files: files)
                if !text.isEmpty {
                    Text(verbatim: text)
                        .font(type.body)
                        .lineSpacing(type.leading)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.vertical, 9).padding(.horizontal, 14)
            .background(Color.helixBubble, in: HelixShape(18, .continuous))
            .contextMenu {
                if !text.isEmpty { Button("Copy Message") { HelixFormat.copy(text) } }
                if let rewind { Button("Rewind…", action: rewind) }
            }
            meta
        }
        .foregroundStyle(Color.helixConversation)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .accessibilityActions { if let rewind { Button("Rewind…", action: rewind) } }
        .frame(maxWidth: 548, alignment: .trailing)
        .padding(.leading, 10)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.top, 12).padding(.bottom, 4)
    }

    /// The actions keep their places while hidden, so nothing moves on hover.
    /// The time stays flush with the bubble's edge.
    private var meta: some View {
        HStack(spacing: 8) {
            if let rewind { HelixRewindButton(visible: hover, action: rewind) }
            if !text.isEmpty {
                HelixCopyButton(text: text, label: "Copy message", visible: hover, size: 20)
            }
            if at > 0 {
                Text(Date(timeIntervalSince1970: Double(at)), style: .time)
                    .font(.system(size: 11.5)).monospacedDigit()
                    .foregroundStyle(Color.helixMuted)
                    .help(HelixFormat.date(at))
            }
        }
        .frame(minHeight: 20)
        .padding(.trailing, 4)
    }
}

/// A provider's public summary may open with a bold heading or just prose.
/// The disclosure follows the original event as its streaming text grows.
struct HelixReasoningSummary: View {
    let event: HelixObject
    var onInspect: () -> Void = {}
    @State private var expanded = false

    var body: some View {
        let text = event.string("text")
        let data = event.object("data")
        let streaming = data.flag("streaming")
        let line = text.split(maxSplits: 1, whereSeparator: \.isNewline).first?.trimmingCharacters(in: .whitespaces) ?? ""
        let heading = HelixMarkdown.parse(line, streaming: streaming).first?.text ?? line
        VStack(alignment: .leading, spacing: 7) {
            HelixLogButton(kind: .reasoning, title: expanded || heading.isEmpty ? "Reasoning summary" : heading,
                           open: expanded, failed: data.flag("interrupted"), active: streaming) {
                onInspect()
                expanded.toggle()
            }
            if expanded {
                HelixMarkdown(text: text, citations: [], commentary: true, streaming: streaming)
                    .padding(.leading, 24)
            }
        }
    }
}

struct HelixWakeEvent: View {
    @Environment(\.helixType) private var type
    let event: HelixObject

    var body: some View {
        let data = event.object("data")
        let waiting = data.string("phase") == "waiting"
        let note = data.string("wait_note")
        let late = data.number("late_by")
        let offline = data.string("phase") == "offline"
        if waiting && !note.isEmpty {
            HStack(alignment: .top, spacing: 9) {
                Image(systemName: "arrow.turn.up.right").frame(height: 21)
                Text(verbatim: note).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            .font(type.regular(13)).foregroundStyle(Color.helixMuted)
            .help(HelixFormat.date(event.number("at")))
        } else {
            HelixStepLine(icon: waiting || offline ? .wait : .resume, title: event.string("text"),
                          detail: late >= 60 ? HelixFormat.elapsed(late) + " late" : "",
                          at: event.number("at"))
                .help(offline && !data.string("error").isEmpty ? data.string("error") : HelixFormat.date(event.number("at")))
        }
    }
}

/// A wheel gesture sends live-scroll events. The keyboard and scroller
/// can instead move the clip view directly. A layout change alone must
/// neither follow a message the user just expanded nor interrupt streaming.
struct HelixScrollMonitor: NSViewRepresentable {
    var bottomMargin: CGFloat = 60
    var expectedHeight: CGFloat?
    var places: HelixRowPlaces?
    var shelves: HelixShelves?
    /// After every move that is not a change of layout.
    var moved: (() -> Void)?
    let onScroll: (Bool) -> Void

    final class Monitor: NSView, HelixReader {
        var bottomMargin: CGFloat = 60
        var expectedHeight: CGFloat?
        var onScroll: ((Bool) -> Void)?
        var moved: (() -> Void)?
        weak var shelves: HelixShelves?
        weak var places: HelixRowPlaces?
        private var lastVisible: CGRect?
        private var lastDocument: CGSize?
        private var windowSize = CGSize.zero
        private var resized: TimeInterval = -1
        /// Until then the page is put back in its place. The reader does not move.
        var placing: TimeInterval = -1

        /// The visible part, measured from the top.
        var reading: CGRect {
            let visible = visibleRect
            return isFlipped ? visible : CGRect(x: visible.minX, y: bounds.maxY - visible.maxY, width: visible.width, height: visible.height)
        }

        func scroll(to y: CGFloat) {
            guard let scroll = enclosingScrollView, let document = scroll.documentView else { return }
            var target = visibleRect
            target.origin.y = isFlipped ? y : bounds.maxY - y - target.height
            let end = max(0, document.bounds.height - scroll.contentView.bounds.height)
            let origin = CGPoint(x: scroll.contentView.bounds.minX, y: min(max(0, convert(target, to: document).minY), end))
            let before = placing
            placing = .infinity
            defer { placing = before }
            scroll.contentView.scroll(to: origin)
            scroll.reflectScrolledClipView(scroll.contentView)
        }

        /// The rows take their new height after the scroll view has told of its own.
        override func setFrameSize(_ size: NSSize) {
            super.setFrameSize(size)
            places?.land()
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            lastVisible = nil
            lastDocument = nil
            guard let window, let scroll = enclosingScrollView, let document = scroll.documentView else { return }
            let clip = scroll.contentView
            windowSize = window.frame.size
            lastVisible = scroll.documentVisibleRect
            lastDocument = document.bounds.size
            document.postsFrameChangedNotifications = true
            clip.postsBoundsChangedNotifications = true
            clip.postsFrameChangedNotifications = true
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.frameDidChangeNotification, object: clip)
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.frameDidChangeNotification, object: document)
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.boundsDidChangeNotification, object: clip)
            gesture = false
            for name in [NSScrollView.willStartLiveScrollNotification, NSScrollView.didEndLiveScrollNotification] {
                center.addObserver(self, selector: #selector(gestured(_:)), name: name, object: scroll)
            }
            for name in [NSScrollView.didLiveScrollNotification, NSScrollView.didEndLiveScrollNotification] {
                center.addObserver(self, selector: #selector(scrolled(_:)), name: name, object: scroll)
            }
        }

        /// From the start of a trackpad or scroller gesture to its end.
        private var gesture = false

        /// Whether the reader is scrolling, and not SwiftUI.
        private var byHand: Bool {
            if gesture { return true }
            guard let event = NSApp.currentEvent, ProcessInfo.processInfo.systemUptime - event.timestamp < 0.25 else { return false }
            switch event.type {
            case .scrollWheel: return true
            case .keyDown:
                // Home, Page Up, End, Page Down, and Space and the arrows in the transcript.
                if [115, 116, 119, 121].contains(event.keyCode) { return true }
                guard [49, 125, 126].contains(event.keyCode), let scroll = enclosingScrollView,
                      let focus = window?.firstResponder as? NSView, (focus as? NSText)?.isEditable != true else { return false }
                return focus.isDescendant(of: scroll)
            case .leftMouseDown, .leftMouseDragged, .leftMouseUp, .periodic:
                guard let bar = enclosingScrollView?.verticalScroller, let window else { return false }
                return bar.convert(bar.bounds, to: nil).contains(window.mouseLocationOutsideOfEventStream)
            default: return false
            }
        }

        @objc private func gestured(_ notification: Notification) {
            gesture = notification.name == NSScrollView.willStartLiveScrollNotification
        }

        @objc private func scrolled(_ notification: Notification) {
            guard let scroll = enclosingScrollView, let document = scroll.documentView else { return }
            // Another view of this chat may have been updated last, on its way out.
            shelves?.monitor = self
            shelves?.moved()
            if notification.name != NSView.frameDidChangeNotification, placing < .infinity, byHand {
                places?.scrolledByHand()
            }
            places?.land()
            if let shelves, shelves.measuring {
                // Only the height changed under a reader who was at the end.
                let grown = notification.name == NSView.frameDidChangeNotification && lastVisible.flatMap { seen in
                    lastDocument.map { document.isFlipped ? $0.height - seen.maxY <= 1 : seen.minY <= 1 }
                } == true
                // A screen reader scrolls without an event.
                if grown || !byHand && !NSWorkspace.shared.isVoiceOverEnabled { shelves.resettled() }
            }
            let visible = scroll.documentVisibleRect
            let previous = lastVisible
            let size = lastDocument
            lastVisible = visible
            lastDocument = document.bounds.size
            // A window resize shifts the clip view before its own size changes.
            // That is layout, not the user leaving the latest message.
            let now = ProcessInfo.processInfo.systemUptime
            if let size = window?.frame.size, size != windowSize {
                resized = now
                windowSize = size
            } else if let previous, previous.width != visible.width {
                resized = now
            }
            // A growing answer need not move the viewport. Refresh the baseline
            // now, or the next Page Up would look like a document resize.
            if notification.name == NSView.frameDidChangeNotification { return }
            if notification.name == NSView.boundsDidChangeNotification {
                // A key or the scroller ends the hold on a place, as a gesture does below.
                if now < placing, placing < .infinity, byHand { placing = -1 }
                guard let previous, previous.size == visible.size, previous.minY != visible.minY, now >= placing else { return }
                guard size == document.bounds.size else {
                    // Lazy rows got their real heights during the scroll.
                    DispatchQueue.main.async { [weak self] in
                        guard let self else { return }
                        let now = ProcessInfo.processInfo.systemUptime
                        if now >= self.placing, now - self.resized >= 0.4 { self.moved?() }
                    }
                    return
                }
                if now - resized >= 0.4 { moved?() }
                let towardEnd = document.isFlipped ? visible.minY > previous.minY : visible.minY < previous.minY
                if !towardEnd && now - resized < 0.4 { return }
                // A small upward step must release the tail before a new height
                // estimate arrives. Only use the larger margin on the way back.
                let margin: CGFloat = towardEnd ? bottomMargin : 1
                // If a resize is pending, wait for the actual viewport.
                if let expectedHeight, abs(visible.height - expectedHeight) < 1,
                   abs(bounds.height - document.bounds.height) < 1 {
                    let gap = isFlipped ? bounds.maxY - visibleRect.maxY : visibleRect.minY
                    if towardEnd == (gap <= margin) {
                        onScroll?(towardEnd)
                        return
                    }
                }
                // SwiftUI can move the clip view before resizing the question
                // card or measuring the rows. Check the actual content once
                // layout settles. Clamping upward at the bottom must not pin.
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.window != nil else { return }
                    let viewport = self.visibleRect
                    guard abs(viewport.height - visible.height) < 1 else { return }
                    let gap = self.isFlipped ? self.bounds.maxY - viewport.maxY : viewport.minY
                    let atEnd = gap <= margin
                    if towardEnd == atEnd { self.onScroll?(atEnd) }
                }
                return
            }
            let distance = document.isFlipped ? document.bounds.maxY - visible.maxY : visible.minY
            // The first frame of Page Up can move just two points. Suspend
            // following immediately, before lazy row measurements pull it back.
            let live = notification.name == NSScrollView.didLiveScrollNotification
            if now - resized < 0.4 || now < placing {
                placing = -1
                moved?()
            }
            onScroll?(distance <= (live ? 1 : bottomMargin))
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.bottomMargin = bottomMargin
        view.expectedHeight = expectedHeight
        view.onScroll = onScroll
        view.moved = moved
        places?.monitor = view
        view.places = places
        view.shelves = shelves
        shelves?.monitor = view
    }
}
