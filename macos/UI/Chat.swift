import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, said, step, asked, note, summary, answer, research, question, artifact, error, wake, halt, tail
        case header(summary: String, disclosure: Bool)
        case agent(HelixActivityItem)
        case returned(HelixActivityItem)
        case group(HelixOperationGroup)
        case command(HelixOperation, nested: Bool)
    }
    let id: String
    let kind: Kind
    let record: HelixObject
    let owner: String
    /// Steps of one run hang on Astra's strand. It joins only real neighbors.
    var joinsPrevious = false
    var joinsNext = false
    var rail = HelixRail.Segment()

    var isStep: Bool {
        switch kind {
        case .said, .step, .asked, .note, .summary, .wake, .agent, .returned, .group, .command, .halt, .tail: true
        case .user, .answer, .research, .question, .artifact, .error, .header: false
        }
    }

    @MainActor
    func toggle(session: HelixSession, draft: HelixDraft, open: Bool? = nil) {
        let newState: Bool
        switch kind {
        case .header:
            newState = open ?? !(draft.expanded[owner] ?? record.isActive)
            draft.expanded[owner] = newState
        case .group(let group):
            newState = open ?? !group.open
            draft.expanded[owner] = true
            draft.expanded[id] = newState
        case .command, .step:
            guard record.object("data").string("tool") != "help" else { return }
            newState = open ?? !(draft.expanded[id] == true)
            draft.expanded[owner] = true
            draft.expanded[id] = newState
        default:
            return
        }
        if !draft.pinned { draft.visibleRow = id }
        session.objectWillChange.send()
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
        for event in session.events {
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
        for event in session.events {
            let run = event.string("run")
            if assigned.contains(run) {
                switch event.string("kind") {
                case "ask", "artifact", "error": break
                default: continue
                }
            } else if agents[run] != nil, event.string("kind") == "activity", event.object("data").string("tool") == "agent",
                      session.run(id: root(run))?.string("stage") != "streaming" {
                // A streaming root uses the last merged event to choose whether
                // to draw its live tail, even when that event belongs to a child.
                assigned.insert(run)
            }
            events[root(run), default: []].append(event)
        }
        // Open decisions live with the composer, including when the original
        // event has scrolled out of the service's current window.
        let questions = Dictionary(grouping: session.snapshot.rows("questions").filter {
            $0.string("status") != "open"
        }) { root($0.string("run")) }
        let artifacts = Dictionary(grouping: session.snapshot.rows("artifacts")) { root($0.string("run")) }
        var rows: [HelixRow] = []
        for index in session.rootPositions {
            let run = runs[index]
            let id = run.recordID
            if session.hasEarlier && !run.isActive && events[id] == nil && artifacts[id] == nil { continue }
            // A live wait leaves the work in place until the same run resumes.
            let resting = HelixWait.isResting(run)
            let visible = resting || (expanded[id] ?? run.isActive)
            let history = activity(events[id] ?? [])
            let first = history.first { $0.string("kind") == "user" && $0.string("run") == id }
            if let first {
                rows.append(HelixRow(id: "prompt-" + id, kind: .user, record: first, owner: id))
            }
            let start = rows.endIndex
            var disclosure = false
            var placed = Set<String>()
            func add(_ kind: Kind, _ key: String, _ record: HelixObject, detail: Bool = false) {
                if detail {
                    disclosure = true
                    if !visible { return }
                }
                if placed.insert(key).inserted { rows.append(HelixRow(id: key, kind: kind, record: record, owner: id)) }
            }
            let answers = questions[id] ?? []
            let objects = artifacts[id] ?? []
            // Other waits already show the current note in the live status line.
            let waitShownInStatus = resting ? 0 : run.number("wait_id")
            var bundle: [HelixOperation] = [], commands = 0
            func flushCommands() {
                guard let first = bundle.first else { return }
                defer { bundle.removeAll(keepingCapacity: true) }
                let nested = bundle.count > 1
                if nested {
                    let group = HelixOperationGroup(first: first, operations: bundle, choices: expanded)
                    add(.group(group), group.id, first.event)
                    if !group.open { return }
                }
                for operation in bundle {
                    add(.command(operation, nested: nested), operation.id, operation.event)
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
                        flushCommands()
                        add(.agent(agent), "agent-" + agentID, agent.event, detail: true)
                    }
                    if isRoot && kind == "job" && ["completed", "failed", "cancelled"].contains(data.string("status")) {
                        flushCommands()
                        add(.returned(agent), "return-" + agentID, event, detail: true)
                    }
                    if !["ask", "artifact", "error"].contains(kind) { continue }
                }
                if let operation = HelixOperation(event, runStatus: isRoot ? run.string("status") : session.run(id: runID)?.string("status") ?? "") {
                    disclosure = true
                    if !operation.isWeb { commands += 1 }
                    if !visible { continue }
                    if let previous = bundle.last, previous.event.string("run") != runID { flushCommands() }
                    bundle.append(operation)
                    continue
                }
                flushCommands()
                let key = "event-\(id)-\(event.number("id"))"
                switch kind {
                case "user" where isRoot:
                    if first?.number("id") != event.number("id") { add(visible ? .said : .user, key, event) }
                case "answer" where isRoot: add(visible ? .said : .user, key, event)
                case "assistant" where isRoot: add(.answer, key, event)
                case "error": add(.error, key, event, detail: !isRoot)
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
                        add(.research, key, event)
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
            flushCommands()
            if !session.hasEarlier {
                for item in answers {
                    add(.question, "question-" + item.recordID, item, detail: item.string("status") == "answered")
                }
            }
            if run.string("status") == "cancelled" && disclosure { add(.halt, "halt-" + id, run, detail: true) }
            // The live line continues the strand. Text that is arriving
            // already shows progress at the same place.
            if !resting, run.isActive, rows.count > start, rows[rows.count - 1].isStep, !(run.string("stage") == "streaming" && history.last?.object("data").flag("streaming") == true) {
                add(.tail, "tail-" + id, run)
            }
            for item in objects { add(.artifact, "artifact-" + item.string("artifact_id"), item) }
            if !run.string("error").isEmpty && !history.contains(where: { $0.string("kind") == "error" && $0.string("run") == id }) {
                add(.error, "failure-" + id, ["text": run.string("error")])
            }
            if run.isActive || disclosure || ["failed", "cancelled"].contains(run.string("status")) {
                HelixRail.lay(&rows, from: start)
                if resting { continue }
                let helpers = session.childCounts[id] ?? 0
                // The first page of a long chat holds only part of an old run's steps.
                let summary = [helpers == 0 ? "" : helpers == 1 ? "1 agent" : "\(helpers) agents",
                               commands == 0 || session.hasEarlier ? "" : commands == 1 ? "1 command" : "\(commands) commands"]
                    .filter { !$0.isEmpty }.joined(separator: ", ")
                let header = HelixRow(id: "run-" + id, kind: .header(summary: summary, disclosure: disclosure), record: run, owner: id)
                rows.insert(header, at: start)
            }
        }
        for index in rows.indices.dropFirst()
        where rows[index].isStep && rows[index - 1].isStep && rows[index].owner == rows[index - 1].owner {
            rows[index].joinsPrevious = true
            rows[index - 1].joinsNext = true
        }
        return rows
    }
}

/// Geometry and local controls can redraw many times between snapshots.
/// Keep just the current chat's last projection for the lifetime of its view.
@MainActor private final class HelixTranscriptRows {
    private var revision: UInt64?
    private var expanded: [String: Bool] = [:]
    private var rows: [HelixRow] = []

    func current(_ session: HelixSession, expanded: [String: Bool]) -> [HelixRow] {
        if revision != session.snapshotVersion || self.expanded != expanded {
            rows = HelixRow.make(session, expanded: expanded)
            revision = session.snapshotVersion
            self.expanded = expanded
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
    private var expanded: [String: Bool] { draft.expanded }
    /// The daily card of this empty chat has been on screen.
    @State private var dailySeen = false
    // The button and its overlay are siblings. Rebuild both on a web reading.
    @ObservedObject private var usageWebsite = UsageWebsite.shared
    @State private var meter: HelixUsageControl.Meter?
    @State private var transcript = HelixTranscriptRows()
    @State private var away = false
    @State private var seeking: String?
    /// The part the user has just opened. Only its rows rise into place.
    @State private var unfolded = Date.distantPast

    var body: some View {
        GeometryReader { area in
            let usage = HelixUsageControl(session: session, selected: $meter)
            VStack(spacing: 0) {
                Group {
                    if session.runs.isEmpty {
                        emptyChat
                    } else {
                        conversation
                    }
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipped()
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height, usage: usage)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlayPreferenceValue(MeterAnchors.self) { anchors in usage.panel(anchors) }
        }
    }

    private var emptyChat: some View {
        // The composer and news from other chats come first. In a small window
        // the coil shrinks, then the daily card goes, then the coil.
        ViewThatFits(in: .vertical) {
            if daily.shown && (session.canStart || session.needsModelSelection) {
                greeting(mark: 112, card: true)
                greeting(mark: 57, card: true)
            }
            greeting(mark: 112)
            greeting(mark: 57)
            greeting(mark: 0)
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
        let opening = !dailySeen
        dailySeen = true
        await daily.prepare(opening: opening, ask: session.canStart && (NSApp.isActive || session.fixture)) {
            try await session.transport.send($0)
        }
    }

    private func greeting(mark: CGFloat, card: Bool = false) -> some View {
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
            HelixSinceLastVisit(session: session)
            if card { HelixDailyPad { session.openSettings("chatgpt") }.padding(.top, 8).padding(.bottom, 12) }
        }
    }

    private var conversation: some View {
        let rows = transcript.current(session, expanded: expanded)
        // A single tall answer can dwarf its prompt. Re-estimating the prompt
        // as it leaves a lazy stack changes the scroll range mid-gesture.
        // Keep large histories and offscreen interactive pages lazy.
        let lazy = rows.count > 64 || session.hasEarlier || !session.snapshot.rows("artifacts").isEmpty
        return GeometryReader { size in
            let height = size.size.height
            let firstRow = rows.first?.id
            ScrollViewReader { proxy in
                ScrollView {
                    transcriptStack(lazy: lazy) {
                        if session.hasEarlier {
                            Button {
                                Task { await session.prependActivity() }
                            } label: {
                                HStack(spacing: 6) {
                                    if session.loadingEarlier { ProgressView().controlSize(.mini) }
                                    else { Image(systemName: "chevron.up") }
                                    Text(session.loadingEarlier ? "Loading earlier activity…" : "Show earlier activity")
                                }
                                .font(.callout)
                                .padding(.horizontal, 12).padding(.vertical, 6)
                                .background(Color.helixTint, in: Capsule())
                            }
                            .buttonStyle(.plain)
                            .disabled(session.loadingEarlier || !session.connected)
                            .frame(maxWidth: .infinity)
                        }
                        ForEach(rows) { row in
                            rail(row)
                                .id(row.id)
                                .onGeometryChange(for: Bool.self, of: { proxy in
                                    let frame = proxy.frame(in: .named("chat"))
                                    return (frame.minY <= 1 || row.id == firstRow) && frame.maxY > -12
                                }, action: { atTop in
                                    if atTop && session.threadID == threadID { draft.visibleRow = row.id }
                                })
                        }
                        Color.clear.frame(height: 6).id("tail")
                    }
                    .frame(maxWidth: 744)
                    .padding(.horizontal, 28)
                    .padding(.top, 12)
                    .frame(maxWidth: .infinity)
                    .background(HelixScrollMonitor(expectedHeight: height) { [weak draft = draft] pinned in
                        draft?.pinned = pinned
                    })
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { _ in
                        if draft.pinned && session.threadID == threadID { proxy.scrollTo("tail", anchor: .bottom) }
                    }
                    .onGeometryChange(for: Bool.self, of: { proxy in
                        proxy.frame(in: .named("chat")).maxY > height + 60
                    }, action: { scrolled in
                        away = scrolled
                        // A small nudge should not keep the entire activity
                        // history expanded after the run finishes.
                        if scrolled, !draft.pinned, session.threadID == threadID, let active = session.active?.recordID,
                           draft.expanded[active] == nil { draft.expanded[active] = true }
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
                    if let row { locate(row, in: rows, with: proxy) }
                    else { proxy.scrollTo("tail", anchor: .bottom) }
                    session.locating = nil
                }
                .onChange(of: session.locating) { _, row in
                    if let row {
                        locate(row, in: rows, with: proxy)
                        session.locating = nil
                    }
                }
                .task(id: seeking) {
                    guard let target = seeking else { return }
                    // Old schedule links and a restored reading position can
                    // point behind the initial page. Never page for an Ask.
                    while !Task.isCancelled, session.threadID == threadID, !draft.pinned,
                          session.hasEarlier, await session.loadEarlier() {
                        if targetRow(target, in: transcript.current(session, expanded: expanded)) != nil {
                            session.locating = target
                            break
                        }
                    }
                    if !Task.isCancelled { seeking = nil }
                }
                .onChange(of: size.size) { old, new in
                    if draft.pinned { proxy.scrollTo("tail", anchor: .bottom) }
                    else if let row = draft.visibleRow, old.width != new.width { proxy.scrollTo(row, anchor: .top) }
                }
                .overlay(alignment: .bottomTrailing) {
                    if away && height >= 104 {
                        // Use the existing margin. Neither cover the text nor resize the viewport.
                        let margin = max(28, (size.size.width - 744) / 2)
                        let side: CGFloat = margin >= 44 ? 30 : 24
                        HelixIconButton("arrow.down", "Jump to latest", size: side, circular: true) {
                            seeking = nil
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

    @ViewBuilder
    private func transcriptStack<Content: View>(lazy: Bool, @ViewBuilder content: () -> Content) -> some View {
        if lazy {
            LazyVStack(alignment: .leading, spacing: HelixRail.spacing, content: content)
        } else {
            VStack(alignment: .leading, spacing: HelixRail.spacing, content: content)
        }
    }

    private func targetRow(_ target: String, in rows: [HelixRow]) -> String? {
        if rows.contains(where: { $0.id == target }) { return target }
        // A plain answer has no disclosure. A scheduled-task link can still
        // land on its prompt without requesting every earlier page.
        guard target.hasPrefix("run-") else { return nil }
        let owner = String(target.dropFirst(4))
        return rows.first(where: { $0.owner == owner })?.id
    }

    private func locate(_ row: String, in rows: [HelixRow], with proxy: ScrollViewProxy) {
        draft.pinned = false
        draft.visibleRow = row
        if let target = targetRow(row, in: rows) {
            seeking = nil
            draft.visibleRow = target
            // After a prepend the lazy stack still has the old row offsets
            // during this update. Let it lay out the new page before scrolling.
            DispatchQueue.main.async {
                guard session.threadID == threadID, !draft.pinned else { return }
                proxy.scrollTo(target, anchor: .top)
            }
        } else if session.hasEarlier && !row.hasPrefix("question-") {
            // Hidden or regrouped activities inside the loaded range cannot
            // be restored by requesting older pages.
            if row.hasPrefix("event-") || row.hasPrefix("operation-") || row.hasPrefix("group-operation-"),
               let suffix = row.split(separator: "-").last, let id = Int64(suffix),
               let first = session.events.first, id >= first.number("id") { return }
            seeking = row
        }
    }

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

    @ViewBuilder private func rail(_ row: HelixRow) -> some View {
        if row.isStep {
            render(row)
                .padding(.leading, row.rail.gutter)
                .overlay(alignment: .topLeading) {
                    HelixRail(row: row).allowsHitTesting(false).accessibilityHidden(true)
                }
                .modifier(HelixEntrance(active: arrives(row)))
        } else {
            render(row).modifier(HelixEntrance(active: arrives(row)))
        }
    }

    private func arrives(_ row: HelixRow) -> Bool {
        if case .header = row.kind { return false }
        return Date.now.timeIntervalSince(unfolded) < 0.4
            || abs(Date.now.timeIntervalSince1970 - Double(row.record.number("at"))) < 2.5
    }

    private func toggle(_ row: HelixRow) {
        unfolded = .now
        row.toggle(session: session, draft: draft)
    }

    @ViewBuilder private func render(_ row: HelixRow) -> some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HelixUserMessage(text: item.string("text"), files: item.object("data").strings("files"))
        case .header(let summary, let disclosure):
            let status = HelixRunStatus(item, in: session)
            if disclosure {
                let open = expanded[row.owner] ?? item.isActive
                Button {
                    toggle(row)
                } label: {
                    HelixRunHeader(run: item, summary: summary, status: status, open: open)
                }
                .buttonStyle(.plain)
                .accessibilityHint(open ? "Hide activity" : "Show activity")
            } else {
                HelixRunHeader(run: item, summary: summary, status: status)
            }
        case .tail:
            let status = HelixRunStatus(item, in: session)
            HStack(spacing: 9) {
                HelixStrand(state: status.state)
                HelixLiveLabel(progress: status.progress).helixLit(status.state == .run)
                if status.quiet { Text("no model requests").font(type.regular(12)).foregroundStyle(Color.helixMuted) }
            }
            .font(type.regular(13)).frame(minHeight: 22)
        case .halt:
            let cut = session.runs.lazy.filter { $0.string("parent") == item.recordID && $0.string("status") == "cancelled" }.count
            HelixStepLine(icon: .stop, title: "Run stopped",
                          detail: cut == 0 ? "" : cut == 1 ? "1 agent stopped with it" : "\(cut) agents stopped with it")
        case .said:
            VStack(alignment: .leading, spacing: 6) {
                HelixStepLine(icon: .goal, title: item.string("kind") == "answer" ? "Your answer" : "Your message joined this run",
                              ink: .helixConversation, at: item.number("at"))
                HelixSaid(text: item.string("text"), files: item.object("data").strings("files"))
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
            HelixLogButton(icon: group.icon, title: prefix(child, item) + group.title, open: group.open,
                           failed: group.failed, active: group.running,
                           time: group.failed ? "\(group.failures) failed" : "") {
                toggle(row)
            }
        case .command(let operation, let nested):
            HelixCommandRow(session: session, operation: operation, open: expanded[row.id] == true,
                            nested: nested) {
                row.toggle(session: session, draft: draft)
            }
        case .step:
            HelixToolRow(session: session, event: item, title: prefix(child, item) + stepTitle(item),
                         expanded: expanded[row.id] == true) {
                row.toggle(session: session, draft: draft)
            }
        case .summary:
            HelixReasoningSummary(event: item)
        case .note, .answer:
            let data = item.object("data")
            HelixMarkdown(text: item.string("text"), citations: data.rows("citations"),
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"),
                          answeredAt: item.answeredAt)
                .padding(.top, row.isStep ? 0 : 8)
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
            ArtifactView(artifact: item, onState: { session.saveArtifact(item, state: $0) }, onFollowUp: { text in
                draft.text += draft.text.isEmpty ? text : "\n" + text
                draft.focus += 1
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

/// The strand beside the steps of a run. An agent leaves it as a lane in its
/// own color, runs beside it while it works and merges where its result came
/// back. Each row draws only its own part, so lazy rows stay independent.
struct HelixRail: View {
    static let spacing: CGFloat = 13
    private static let y: CGFloat = 11, x: CGFloat = 9
    private static func lane(_ index: Int) -> CGFloat { 18 + CGFloat(min(index, 5)) * 9 }

    enum Mark { case dot, message, wait, halt, none }
    struct Lane { let id: String, index: Int, hue: HelixHue }
    struct Segment {
        var mark = Mark.dot
        /// Lanes that cross the row, start on it or end on it.
        var through: [Lane] = []
        var opens: Lane?
        var closes: Lane?
        /// An agent without a loaded result only marks where it started.
        var stub = false
        var gutter: CGFloat = 24
    }

    let row: HelixRow

    static func lay(_ rows: inout [HelixRow], from start: Int) {
        var open: [Lane] = [], width = 0
        var closing = Set<String>()
        for row in rows[start...] {
            if case .returned(let agent) = row.kind { closing.insert(agent.run) }
        }
        for index in rows.indices[start...] {
            var part = Segment()
            switch rows[index].kind {
            case .agent(let agent):
                let taken = Set(open.map(\.index))
                let lane = Lane(id: agent.run, index: (0...).first { !taken.contains($0) } ?? 0, hue: agent.hue)
                part.opens = lane
                part.through = open
                part.stub = !agent.active && !closing.contains(agent.run)
                width = max(width, min(lane.index, 5) + 1)
                if !part.stub { open.append(lane) }
            case .returned(let agent):
                part.closes = open.first { $0.id == agent.run }
                open.removeAll { $0.id == agent.run }
                part.through = open
            case .said, .asked: part = Segment(mark: .message, through: open)
            case .wake:
                let waits = rows[index].record.object("data").string("phase") == "waiting"
                part = Segment(mark: waits ? .wait : .dot, through: open)
            case .halt: part = Segment(mark: .halt, through: open)
            case .tail: part = Segment(mark: .none, through: open)
            default: part.through = open
            }
            rows[index].rail = part
        }
        for index in rows.indices[start...] { rows[index].rail.gutter = 24 + CGFloat(width) * 9 }
    }

    var body: some View {
        Canvas { context, size in
            let x = Self.x, y = Self.y, part = row.rail
            func line(_ x: CGFloat, _ from: CGFloat, _ to: CGFloat, _ color: Color, dashed: Bool = false) {
                var path = Path()
                path.move(to: CGPoint(x: x, y: from))
                path.addLine(to: CGPoint(x: x, y: to))
                context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: 1.5, lineCap: dashed ? .round : .butt,
                                                                            dash: dashed ? [1, 4] : []))
            }
            func bend(_ from: CGFloat, _ to: CGFloat, _ color: Color) {
                var path = Path()
                path.move(to: CGPoint(x: from, y: 0))
                path.addCurve(to: CGPoint(x: to, y: y), control1: CGPoint(x: from, y: 8), control2: CGPoint(x: to, y: 3))
                context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            }
            func dot(_ x: CGFloat, _ radius: CGFloat, _ color: Color, ring: Bool = false) {
                let path = Path(ellipseIn: CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2))
                context.fill(path, with: .color(ring ? .helixCanvas : color))
                if ring { context.stroke(path, with: .color(color), lineWidth: 1.5) }
            }
            if row.joinsPrevious { line(x, 0, y, .helixMint.opacity(0.5)) }
            if row.joinsNext { line(x, y, size.height, .helixMint.opacity(part.mark == .wait ? 0.9 : 0.5), dashed: part.mark == .wait) }
            for lane in part.through {
                let halted = part.mark == .halt
                line(Self.lane(lane.index), 0, halted ? y : size.height, lane.hue.color)
                if halted { square(context, Self.lane(lane.index), 5, lane.hue.color) }
            }
            if let lane = part.opens {
                let to = Self.lane(lane.index)
                bend(x, to, lane.hue.color)
                if !part.stub { line(to, y, size.height, lane.hue.color) }
                dot(to, 2.5, lane.hue.color)
            } else if let lane = part.closes {
                bend(Self.lane(lane.index), x, lane.hue.color)
                dot(x, 2.5, lane.hue.color)
            } else {
                switch part.mark {
                case .dot: dot(x, 2.5, .helixMint)
                case .wait: dot(x, 3, .helixMint, ring: true)
                case .halt: square(context, x, 6, .helixMint)
                case .message:
                    var path = Path()
                    path.addLines([CGPoint(x: x, y: y - 4), CGPoint(x: x + 4, y: y), CGPoint(x: x, y: y + 4), CGPoint(x: x - 4, y: y)])
                    path.closeSubpath()
                    context.fill(path, with: .color(.helixCanvas))
                    context.stroke(path, with: .color(.helixMint), style: StrokeStyle(lineWidth: 1.5, lineJoin: .round))
                case .none: break
                }
            }
        }
        .frame(width: row.rail.gutter)
        .padding(.bottom, row.joinsNext ? -Self.spacing : 0)
    }

    private func square(_ context: GraphicsContext, _ x: CGFloat, _ side: CGFloat, _ color: Color) {
        context.fill(Path(roundedRect: CGRect(x: x - side / 2, y: Self.y - side / 2, width: side, height: side), cornerRadius: 1.3),
                     with: .color(color))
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

/// The user's own words inside a run.
private struct HelixSaid: View {
    @Environment(\.helixType) private var type
    let text: String
    var files: [String] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            ForEach(files.indices, id: \.self) { index in
                Label(files[index], systemImage: "paperclip").font(.callout.monospaced()).foregroundStyle(.secondary)
            }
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
        let progress = agent.progress
        let detail = progress.map { $0.detail.isEmpty ? $0.label : $0.detail } ?? (agent.status == "completed" ? "Agent returned" : agent.state)
        Button(action: action) {
            HStack(spacing: 9) {
                HelixStrand(state: agent.glyph, hue: agent.hue)
                Text(verbatim: agent.title).font(type.medium(13)).foregroundStyle(Color.helixConversation)
                    .lineLimit(1).layoutPriority(1)
                Text(verbatim: detail).foregroundStyle(agent.running ? Color.helixOutput : .helixMuted)
                    .lineLimit(1).helixLit(agent.running)
                    .frame(minWidth: 104, alignment: .leading)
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
        .accessibilityValue(agent.state + ", " + detail)
    }
}

/// Where an agent's lane joins the strand again, with what it brought back.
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
                ForEach(rows.prefix(4), id: \.thread.recordID) { row in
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
    let files: [String]
    @State private var hover = false

    var body: some View {
        HStack(alignment: .bottom, spacing: 8) {
            if !text.isEmpty {
                HelixCopyButton(text: text, label: "Copy message", visible: hover)
                    .padding(.bottom, 8)
            }
            VStack(alignment: .leading, spacing: 7) {
                ForEach(files.indices, id: \.self) { index in
                    Label(files[index], systemImage: "paperclip")
                        .font(.callout.monospaced()).foregroundStyle(.secondary)
                }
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
            }
        }
        .foregroundStyle(Color.helixConversation)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .frame(maxWidth: 548, alignment: .trailing)
        .padding(.leading, 10)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.vertical, 12)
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
            HelixLogButton(icon: "sparkles", title: expanded || heading.isEmpty ? "Reasoning summary" : heading,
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
    let onScroll: (Bool) -> Void

    final class Monitor: NSView {
        var bottomMargin: CGFloat = 60
        var expectedHeight: CGFloat?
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
            }
            // A growing answer need not move the viewport. Refresh the baseline
            // now, or the next Page Up would look like a document resize.
            if notification.name == NSView.frameDidChangeNotification { return }
            if notification.name == NSView.boundsDidChangeNotification {
                guard let previous, previous.size == visible.size, size == document.bounds.size,
                      previous.minY != visible.minY else { return }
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
            onScroll?(distance <= (live ? 1 : bottomMargin))
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.bottomMargin = bottomMargin
        view.expectedHeight = expectedHeight
        view.onScroll = onScroll
    }
}
