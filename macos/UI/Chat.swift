import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, said, step, note, summary, answer, research, artifact, error, wake, halt
        /// The line at the start of a turn: `tail` while it is live, `header` once
        /// it has ended. Both share one row ID, so the line stays where it is.
        case header(disclosure: Bool), tail(disclosure: Bool)
        case question(answerEvent: Int64?)
        case edits(HelixTurnEdits)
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
    var followsAgent = false
    // Keep row IDs stable for scrolling. Reviewing a finished answer starts
    // with fresh disclosures, even if the chat was away when the run ended.
    var expansionPrefix = ""
    var turnKey: String { expansionPrefix + owner }
    private var detailKey: String { expansionPrefix + id }

    var inset: CGFloat {
        if nested { return 19 }
        switch kind {
        case .step, .summary, .wake, .returned, .group, .command, .halt, .research: return 10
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
                    if isRoot && kind == "job" && ["completed", "failed", "cancelled"].contains(data.string("status")) {
                        flushActions()
                        add(.returned(agent), "return-" + agentID, event, detail: true)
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

@MainActor struct HelixChat: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    @ObservedObject private var daily = HelixDaily.shared
    /// The daily card of this empty chat has been on screen.
    @State private var dailySeen: String?
    // The button and its overlay are siblings. Rebuild both on a web reading.
    @ObservedObject private var usageWebsite = UsageWebsite.shared
    @State private var meter: (thread: String, meter: HelixUsageControl.Meter)?

    var body: some View {
        GeometryReader { area in
            let usage = HelixUsageControl(session: session, selected: Binding {
                meter?.thread == threadID ? meter?.meter : nil
            } set: { next in
                if let next { meter = (threadID, next) } else if meter?.thread == threadID { meter = nil }
            })
            VStack(spacing: 0) {
                HelixRewindBanner(session: session, threadID: threadID).id(threadID)
                ZStack {
                    if !HelixPerf.emptyTranscript {
                        HelixTranscriptList(session: session, threadID: threadID, draft: draft)
                    }
                    if !session.current {
                        HelixChatLoading().id(threadID)
                    } else if session.runs.isEmpty {
                        emptyChat.id(threadID)
                    }
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipped()
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height, usage: usage)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlayPreferenceValue(MeterAnchors.self) { anchors in usage.panel(anchors) }
            .onChange(of: threadID) { meter = nil }
            .sheet(item: $session.rewindTarget) { HelixRewindSheet(session: session, target: $0) }
            .sheet(isPresented: Binding(get: { session.turnUndoProblem != nil },
                                        set: { if !$0 { session.turnUndoProblem = nil } })) {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Some edits couldn’t be undone").font(type.heading(17))
                    ScrollView {
                        Text(verbatim: session.turnUndoProblem ?? "").textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .scrollBounceBehavior(.basedOnSize).frame(maxHeight: 320)
                    Button("Done") { session.turnUndoProblem = nil }.buttonStyle(.helixPrimary)
                        .keyboardShortcut(.defaultAction).frame(maxWidth: .infinity, alignment: .trailing)
                }
                .padding(20).frame(width: 460)
            }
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
        .task(id: "\(daily.shown) \(daily.cover == nil) \(session.canStart) \(session.connected) \(session.provider.string("account"))") { await prepareTip() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await prepareTip() } }
        .onReceive(NotificationCenter.default.publisher(for: .helixDailyTip)) { _ in Task { await prepareTip() } }
        .onChange(of: session.threads.count) { Task { await prepareTip() } }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// A saved tip is always read. A new one waits until the user looks at the window.
    private func prepareTip() async {
        let account = session.provider.string("account")
        daily.use(account: account)
        guard daily.shown, session.connected, session.canStart || session.needsModelSelection else { return }
        // A routine offer replaces the daily card. Recheck the chat after
        // counting so a late response cannot request a tip for another account.
        let covered = await HelixWorkflowModel.due(session.transport)
        guard !Task.isCancelled, daily.shown, session.connected, session.threadID == threadID,
              session.current, session.runs.isEmpty, session.provider.string("account") == account else { return }
        let opening = dailySeen != threadID
        dailySeen = threadID
        let ask = !covered && daily.cover == nil && session.canStart && (NSApp.isActive || session.fixture)
        await daily.prepare(opening: opening, ask: ask) {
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
            if card { HelixDailyPad { session.openSettings("cards") }.padding(.top, 8).padding(.bottom, 12) }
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
    let toggle: () -> Void

    private func prefix(_ child: Bool, _ item: HelixObject) -> String {
        guard child, let agent = HelixActivityItem.agent(item.string("run"), in: session) else { return "" }
        return agent.name + " · "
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

    var body: some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HelixUserMessage(item: item, transport: session.transport, at: HelixChat.sentAt(item),
                             rewind: HelixRewindAction.handler(session: session, row: row))
        case .edits(let turn):
            HelixEditCard(session: session, turn: turn)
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
            HelixUserMessage(item: item, transport: session.transport, at: HelixChat.sentAt(item), joined: true)
        case .returned(let agent):
            HelixReturnRow(agent: agent, result: item.object("data")) {
                draft.expanded[row.turnKey] = true
                session.showActivity(agent)
            }
        case .wake:
            HelixWakeEvent(event: item)
        case .agent(let agent):
            HelixAgentRow(session: session, agent: agent) {
                draft.expanded[row.turnKey] = true
                session.showActivity(agent)
            }
        case .group(let group):
            group.button(prefix: prefix(child, item)) { toggle() }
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
            HelixReasoningSummary(event: item, expanded: open, toggle: toggle)
        case .note, .answer:
            let data = item.object("data")
            HelixMarkdown(text: item.string("text"), citations: data.rows("citations"),
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"),
                          answeredAt: item.answeredAt)
                .padding(.top, item.string("kind") == "commentary" ? 0 : 4)
        case .research:
            let links = item.object("data").rows("citations")
            DisclosureGroup {
                HelixMarkdown(text: item.string("text"), citations: links).padding(.top, 8)
            } label: {
                Label("Web research", systemImage: "globe")
                    .foregroundStyle(.secondary)
            }
        case .question:
            HelixQuestionReceipt(session: session, question: item, child: child)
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

/// The assignment opens the transcript. Stop is a separate target over the second line.
private struct HelixAgentRow: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let agent: HelixActivityItem
    let action: () -> Void
    @State private var hover = false

    private var detail: String {
        switch agent.status {
        case "cancelled": return "Stopped · edits stay in project"
        case "failed", "interrupted":
            let error = agent.record.string("error")
            return error.isEmpty ? agent.outcome : error
        default: return agent.active ? agent.state : agent.outcome
        }
    }

    var body: some View {
        let role = agent.event.object("data").string("type").trimmingCharacters(in: .whitespacesAndNewlines)
        let stoppable = HelixStopButton.available(agent, in: session)
        let shape = HelixShape(11, .continuous)
        let detail = self.detail
        Button(action: action) {
            HStack(spacing: 10) {
                if let identity = agent.identity { HelixAgentEmblem(agent: identity, badge: true) }
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 7) {
                        agent.heading.font(type.regular(13)).foregroundStyle(Color.helixOutput)
                        if !role.isEmpty {
                            Text(verbatim: role).font(type.regular(11))
                                .padding(.horizontal, 6).padding(.vertical, 2)
                                .background(Color.helixLine, in: HelixShape(5))
                        }
                        Spacer(minLength: 0)
                        HelixStrand(state: agent.glyph, hue: agent.hue)
                        if agent.active && agent.record.number("started") > 0 {
                            HelixElapsed(started: agent.record.number("started"))
                        } else if let duration = agent.duration {
                            Text(HelixFormat.elapsed(duration)).monospacedDigit().fixedSize()
                        }
                        HelixGlyph(.chevr, size: 12)
                    }
                    .frame(minHeight: 18)
                    Group {
                        if let progress = agent.progress { HelixLiveLabel(progress: progress) }
                        else { Text(verbatim: detail) }
                    }
                    .padding(.trailing, stoppable ? 26 : 0)
                    .frame(maxWidth: .infinity, minHeight: 16, alignment: .leading)
                }
            }
            .lineLimit(1).font(type.regular(12)).foregroundStyle(Color.helixMuted)
            .padding(.horizontal, 12).padding(.vertical, 9)
            .background(Color.helixSurface, in: shape)
            .overlay(shape.strokeBorder(hover ? Color.helixComposerLine : .helixLine))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .help(agent.label)
        .accessibilityLabel("Agent " + agent.label + (role.isEmpty ? "" : ", " + role))
        .accessibilityValue(agent.accessibilityValue(detail: detail))
        .accessibilityHint("Read this agent’s conversation")
        .accessibilityActions {
            if stoppable { Button("Stop agent") { session.stopAgent(agent) } }
        }
        .overlay(alignment: .bottomTrailing) {
            if stoppable {
                HelixStopButton(session: session, item: agent)
                    .opacity(hover ? 1 : 0).allowsHitTesting(hover)
                    .padding(.trailing, 5).padding(.bottom, 4)
            }
        }
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .helixMotion(HelixMotion.quick, value: hover)
    }
}

/// The result returned by an agent, linked to its transcript.
private struct HelixReturnRow: View {
    @Environment(\.helixType) private var type
    let agent: HelixActivityItem
    let result: HelixObject
    let action: () -> Void
    @State private var hover = false

    private var preview: String {
        switch result.string("status") {
        case "cancelled": return "Stopped. Edits stay in the project."
        case "failed":
            let reason = result.string("error")
            return reason.isEmpty ? "Failed" : "Failed · " + reason
        default:
            let summary = result.string("summary").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !summary.isEmpty else { return "Returned without a summary" }
            let lead = String(summary.prefix(600)).components(separatedBy: "\n\n")
                .first { !$0.hasPrefix("#") } ?? String(summary.prefix(600))
            let text = try? AttributedString(markdown: lead, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))
            // Keep links and full commit IDs in the report the row opens.
            let plain = text.map { String($0.characters) } ?? lead
            return plain.split(whereSeparator: \.isWhitespace).joined(separator: " ")
                .replacingOccurrences(of: #"\b([a-fA-F0-9]{8})[a-fA-F0-9]{32}\b"#, with: "$1", options: .regularExpression)
        }
    }

    var body: some View {
        let status = result.string("status")
        let preview = self.preview
        Button(action: action) {
            HStack(spacing: 9) {
                if let identity = agent.identity { HelixAgentEmblem(agent: identity) }
                ViewThatFits(in: .horizontal) {
                    agent.heading.fixedSize()
                    Text(verbatim: agent.name).fontWeight(.semibold)
                }
                .foregroundStyle(Color.helixOutput)
                HelixStrand(state: HelixState(status), hue: agent.hue)
                Text(verbatim: preview).foregroundStyle(Color.helixMuted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HelixGlyph(.chevr, size: 12).foregroundStyle(Color.helixMuted)
            }
            .lineLimit(1)
            .font(type.regular(13))
            .frame(minHeight: 22)
            .helixRowHover(hover)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .help(agent.label)
        .accessibilityLabel("Result from " + agent.label)
        .accessibilityValue(Text(verbatim: preview))
        .accessibilityHint("Read this agent’s conversation")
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
    let item: HelixObject
    let transport: Transport
    private var text: String { item.string("text") }
    let at: Int64
    var joined = false
    var rewind: (() -> Void)?
    @State private var hover = false

    var body: some View {
        VStack(alignment: .trailing, spacing: 3) {
            HelixSentContent(item: item, transport: transport)
                .padding(.vertical, joined ? 7 : 9).padding(.horizontal, joined ? 12 : 14)
                .background(Color.helixBubble, in: HelixShape(joined ? 14 : 18, .continuous))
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
        .padding(.top, joined ? 2 : 12).padding(.bottom, joined ? 0 : 4)
    }

    /// The actions keep their places while hidden, so nothing moves on hover.
    /// The time stays flush with the bubble's edge.
    private var meta: some View {
        HStack(spacing: 8) {
            if let rewind { HelixRewindButton(visible: hover, action: rewind) }
            if !text.isEmpty {
                HelixCopyButton(text: text, label: "Copy message", visible: hover, size: 20)
            }
            if joined {
                Text("Joined run").font(type.regular(11.5)).foregroundStyle(Color.helixMuted)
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
    let expanded: Bool
    let toggle: () -> Void

    static func heading(_ event: HelixObject) -> String {
        let line = event.string("text").split(maxSplits: 1, whereSeparator: \.isNewline).first?
            .trimmingCharacters(in: .whitespaces) ?? ""
        let blocks = event.object("data").flag("streaming")
            ? HelixMarkdown.parse(line, streaming: true) : MarkdownParsed.of(line, sources: []).blocks
        let heading = blocks.first?.text ?? line
        return heading.isEmpty ? "Reasoning summary" : heading
    }

    var body: some View {
        let text = event.string("text")
        let data = event.object("data")
        let streaming = data.flag("streaming")
        VStack(alignment: .leading, spacing: 7) {
            HelixLogButton(kind: .reasoning, title: expanded ? "Reasoning summary" : Self.heading(event),
                           open: expanded, failed: data.flag("interrupted"), active: streaming, toggle: toggle)
            if expanded {
                HelixMarkdown(text: text, citations: [], streaming: streaming, showsCopyButton: false)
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
    let bottomMargin: CGFloat
    let onScroll: (Bool) -> Void

    final class Monitor: NSView {
        var bottomMargin: CGFloat = 0
        var onScroll: ((Bool) -> Void)?
        private var lastVisible: CGRect?
        private var lastDocument: CGSize?
        private var windowSize = CGSize.zero
        private var resized: TimeInterval = -1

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
            for name in [NSScrollView.didLiveScrollNotification, NSScrollView.didEndLiveScrollNotification] {
                center.addObserver(self, selector: #selector(scrolled(_:)), name: name, object: scroll)
            }
        }

        @objc private func scrolled(_ notification: Notification) {
            guard let scroll = enclosingScrollView, let document = scroll.documentView else { return }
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
                guard let previous, previous.size == visible.size, previous.minY != visible.minY,
                      size == document.bounds.size else { return }
                let towardEnd = document.isFlipped ? visible.minY > previous.minY : visible.minY < previous.minY
                if !towardEnd && now - resized < 0.4 { return }
                // A small upward step must release the tail before a new height
                // estimate arrives. Only use the larger margin on the way back.
                let margin: CGFloat = towardEnd ? bottomMargin : 1
                // SwiftUI can move the clip view before measuring the rows. Check
                // the actual content once layout settles. Clamping upward at the
                // bottom must not pin.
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
            onScroll?(distance <= (live ? 1 : bottomMargin))
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.bottomMargin = bottomMargin
        view.onScroll = onScroll
    }
}
