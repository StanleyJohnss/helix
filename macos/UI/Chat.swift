import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, step, note, answer, research, question, artifact, error, wake
        case header(HelixRunProgress?, disclosure: Bool)
        case agent(HelixActivityItem)
        case group(HelixOperationGroup)
        case command(HelixOperation, nested: Bool, last: Bool)
    }
    let id: String
    let kind: Kind
    let record: HelixObject
    let owner: String
    var timedRun: HelixObject?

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
            newState = open ?? !(draft.expanded[id] == true)
            draft.expanded[owner] = true
            draft.expanded[id] = newState
        default:
            return
        }
        draft.pinned = false
        draft.visibleRow = id
        session.objectWillChange.send()
    }

    /// Match operation and background job receipts by stable ID. An early
    /// completion may have arrived before the response to the queue call.
    static func activity(_ events: [HelixObject]) -> [HelixObject] {
        var receipts: [String: HelixObject] = [:], jobs: [String: HelixObject] = [:]
        var tools = Set<String>(), workspace = Set<String>()
        for event in events {
            let data = event.object("data")
            let operation = data.string("operation_id")
            if event.string("kind") == "job" && !data.string("job").isEmpty {
                jobs[data.string("job")] = data
            }
            guard !operation.isEmpty else { continue }
            if event.string("kind") == "result" { receipts[operation] = event }
            if event.string("kind") == "tool" {
                tools.insert(operation)
                if data.string("tool") == "workspace" { workspace.insert(operation) }
            }
        }
        return events.compactMap { event in
            var data = event.object("data")
            let operation = data.string("operation_id")
            if event.string("kind") == "result" && tools.contains(operation) { return nil }
            if event.string("kind") == "job" && workspace.contains(data.string("job")) { return nil }
            guard event.string("kind") == "tool" else { return event }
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
        let older = session.runs.filter {
            !$0.string("parent").isEmpty && $0.string("thread") == thread && items[$0.recordID] == nil
        }
        guard !older.isEmpty else { return items }
        var assignments: [String: HelixObject] = [:]
        for event in session.snapshot.rows("events")
        where event.string("kind") == "activity" && event.object("data").string("tool") == "agent" {
            assignments[event.string("run")] = event
        }
        for var child in older {
            if let assignment = assignments[child.recordID] {
                child["event"] = assignment
                child["title"] = assignment.string("text")
            }
            items[child.recordID] = HelixActivityItem(kind: .subagent, record: child, thread: thread)
        }
        return items
    }

    /// Rows are individual lazy children, including within a single long task.
    /// Only root turns render as messages. Child events keep their owner ID.
    @MainActor static func make(_ session: HelixSession, expanded: [String: Bool]) -> [HelixRow] {
        guard session.current, !session.composingNewChat else { return [] }
        let runs = session.runs
        let parents = Dictionary(uniqueKeysWithValues: runs.map { ($0.recordID, $0.string("parent")) })
        let statuses = Dictionary(uniqueKeysWithValues: runs.map { ($0.recordID, $0.string("status")) })
        func root(_ run: String) -> String {
            var owner = run
            for _ in 0..<16 {
                guard let parent = parents[owner], !parent.isEmpty else { break }
                owner = parent
            }
            return owner
        }
        let events = Dictionary(grouping: session.snapshot.rows("events")) { root($0.string("run")) }
        // Open decisions live with the composer, including when the original
        // event has scrolled out of the service's current window.
        let questions = Dictionary(grouping: session.snapshot.rows("questions").filter {
            $0.string("status") != "open"
        }) { root($0.string("run")) }
        let artifacts = Dictionary(grouping: session.snapshot.rows("artifacts")) { root($0.string("run")) }
        let agents = agentItems(session)
        var rows: [HelixRow] = []
        for run in runs where run.string("parent").isEmpty {
            let id = run.recordID
            if session.hasEarlier && !run.isActive && events[id] == nil && artifacts[id] == nil { continue }
            let visible = expanded[id] ?? run.isActive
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
            let lastWaitID = run.string("status") == "waiting" ? history.last {
                $0.string("run") == id && $0.string("kind") == "status" && $0.object("data").string("phase") == "waiting"
            }?.number("id") : nil
            var bundle: [HelixOperation] = []
            func flushCommands() {
                guard let first = bundle.first else { return }
                defer { bundle.removeAll(keepingCapacity: true) }
                let nested = bundle.count > 1
                if nested {
                    let group = HelixOperationGroup(first: first, operations: bundle, choices: expanded)
                    add(.group(group), group.id, first.event)
                    if !group.open { return }
                }
                for (index, operation) in bundle.enumerated() {
                    add(.command(operation, nested: nested, last: index == bundle.count - 1), operation.id, operation.event)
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
                    if !["ask", "artifact", "error"].contains(kind) { continue }
                }
                if let operation = HelixOperation(event, runStatus: statuses[runID] ?? "") {
                    disclosure = true
                    if !visible { continue }
                    if let previous = bundle.last, previous.event.string("run") != runID { flushCommands() }
                    bundle.append(operation)
                    continue
                }
                flushCommands()
                let key = "event-\(id)-\(event.number("id"))"
                switch kind {
                case "user" where isRoot:
                    if first?.number("id") != event.number("id") { add(.user, key, event) }
                case "answer" where isRoot: add(.user, key, event)
                case "assistant" where isRoot: add(.answer, key, event)
                case "error": add(.error, key, event, detail: !isRoot)
                case "ask":
                    let question = data.string("question", data.string("question_id"))
                    if let match = answers.first(where: { $0.recordID == question }) {
                        add(.question, "question-" + question, match, detail: match.string("status") == "answered")
                    }
                case "artifact":
                    let artifact = data.string("artifact_id")
                    if let match = objects.first(where: { $0.string("artifact_id") == artifact }) {
                        add(.artifact, "artifact-" + artifact, match)
                    }
                case "commentary" where isRoot:
                    if data.flag("public_research") && !data.rows("citations").isEmpty {
                        add(.research, key, event)
                    } else if !event.string("text").isEmpty { add(.note, key, event, detail: true) }
                case "status":
                    if isRoot && ["resume", "timer"].contains(data.string("phase")) {
                        add(.wake, key, event, detail: true)
                    } else if isRoot && data.string("phase") == "waiting" && event.number("id") != lastWaitID && !data.string("wait_note").isEmpty {
                        add(.wake, key, event, detail: true)
                    } else if data["schedule"] != nil || event.string("text") == "This scheduled run was superseded." {
                        add(.step, key, event, detail: true)
                    }
                case "tool" where isRoot && run.isActive && data.string("status") == "running":
                    // A pending call with no standalone control is already
                    // described by the live status. Keep its eventual result.
                    break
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
            for item in objects { add(.artifact, "artifact-" + item.string("artifact_id"), item) }
            if !run.string("error").isEmpty && !history.contains(where: { $0.string("kind") == "error" && $0.string("run") == id }) {
                add(.error, "failure-" + id, ["text": run.string("error")])
            }
            if run.isActive {
                if let last = rows.last, last.owner == id, last.showsCurrentOperation(run, history: history) {
                    rows[rows.endIndex - 1].timedRun = run
                } else {
                    let pending = session.pendingQuestions.first { root($0.string("run")) == id }
                    let live = HelixRunProgress.live(run, history: history, question: pending)
                    if run.string("status") != "waiting" || disclosure || !run.string("wait_note").isEmpty {
                        add(.header(live, disclosure: disclosure), "run-" + id, run)
                    }
                }
            } else if disclosure || ["failed", "cancelled"].contains(run.string("status")) {
                // A simple reply has nothing to reveal. Completed work belongs
                // at the start of its details, just before the final reply.
                let header = HelixRow(id: "run-" + id, kind: .header(nil, disclosure: disclosure), record: run, owner: id)
                rows.insert(header, at: start)
            }
        }
        return rows
    }

    /// A foreground command or search already names the current action.
    /// A background command must not take over the model's clock.
    private func showsCurrentOperation(_ run: HelixObject, history: [HelixObject]) -> Bool {
        guard run.string("status") == "running", record.string("run") == owner else { return false }
        let operation: HelixObject
        switch kind {
        case .command(let item, _, _) where item.status == "running": operation = item.data
        case .group(let group) where !group.open:
            guard let event = history.last(where: { $0.string("run") == owner }) else { return false }
            operation = event.object("data")
        default: return false
        }
        guard operation.string("status") == "running", operation.string("job").isEmpty else { return false }
        switch operation.string("tool") {
        case "workspace": return ["command", "tool", ""].contains(run.string("stage"))
        case "web_search": return ["search", "model", ""].contains(run.string("stage"))
        default: return false
        }
    }
}

@MainActor struct HelixChat: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    let inlinePanel: HelixInspector?
    private var expanded: [String: Bool] { draft.expanded }
    @State private var away = false
    @State private var seeking: String?

    var body: some View {
        GeometryReader { area in
            let tight = area.size.height < 540 && session.selectedQuestion != nil
            VStack(spacing: 0) {
                VStack(spacing: 0) {
                    if tight, case .activityList = inlinePanel {
                        HelixActivityStrip(session: session)
                        Divider()
                    } else if let inlinePanel {
                        HelixSidePanel(session: session, inspector: inlinePanel, compact: true)
                            .frame(minHeight: 0, maxHeight: min(310, area.size.height * 0.43))
                            .background(Color.helixSidebar)
                            .clipped()
                            .layoutPriority(1)
                        Divider()
                    }
                    if session.runs.isEmpty {
                        emptyChat
                    } else {
                        conversation
                    }
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipped()
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height,
                              readingDetail: tight && inlinePanel?.isActivityDetail == true)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var emptyChat: some View {
        VStack(spacing: 13) {
            HelixMark(size: 57)
            Text("What are we working on?").font(type.heading(24))
            if !session.canStart {
                Button(session.provider.flag("connected") ? "Review ChatGPT plan…" : "Sign in with ChatGPT…") {
                    session.openSettings("chatgpt")
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
            }
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var conversation: some View {
        let rows = HelixRow.make(session, expanded: expanded)
        return GeometryReader { size in
            let height = size.size.height
            let firstRow = rows.first?.id
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 13) {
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
                            timeline(row)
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
                    .frame(maxWidth: 736)
                    .padding(.horizontal, 29)
                    .padding(.top, 12)
                    .frame(maxWidth: .infinity)
                    .background(HelixScrollMonitor(draft: draft, active: session.active?.recordID))
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { _ in
                        if draft.pinned && session.threadID == threadID { proxy.scrollTo("tail", anchor: .bottom) }
                    }
                    .onGeometryChange(for: Bool.self, of: { proxy in
                        proxy.frame(in: .named("chat")).maxY > height + 60
                    }, action: { scrolled in
                        away = scrolled
                    })
                }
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
                        if targetRow(target, in: HelixRow.make(session, expanded: expanded)) != nil {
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
                .overlay(alignment: .bottom) {
                    if away && height >= 104 {
                        HelixIconButton("arrow.down", "Jump to latest", size: 30) {
                            seeking = nil
                            draft.pinned = true
                            proxy.scrollTo("tail", anchor: .bottom)
                        }
                        .background(.regularMaterial, in: Circle())
                        .overlay(Circle().strokeBorder(Color.helixLine))
                        .padding(.bottom, 7)
                    }
                }
            }
        }
    }

    private func targetRow(_ target: String, in rows: [HelixRow]) -> String? {
        if rows.contains(where: { $0.id == target }) { return target }
        // A plain answer has no disclosure. A scheduled-task link can still
        // land on its prompt without requesting every earlier page.
        guard target.hasPrefix("run-") else { return nil }
        let owner = String(target.dropFirst(4))
        return rows.first(where: { $0.timedRun?.recordID == owner })?.id
            ?? rows.first(where: { $0.owner == owner })?.id
    }

    private func locate(_ row: String, in rows: [HelixRow], with proxy: ScrollViewProxy) {
        draft.pinned = false
        draft.visibleRow = row
        if let target = targetRow(row, in: rows) {
            seeking = nil
            draft.visibleRow = target
            proxy.scrollTo(target, anchor: .top)
        } else if session.hasEarlier && !row.hasPrefix("question-") {
            // Hidden or regrouped activities inside the loaded range cannot
            // be restored by requesting older pages.
            if row.hasPrefix("event-") || row.hasPrefix("operation-") || row.hasPrefix("group-operation-"),
               let suffix = row.split(separator: "-").last, let id = Int64(suffix),
               let first = session.snapshot.rows("events").first, id >= first.number("id") { return }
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
            case "help":
                let topic = data.string("topic")
                return topic.isEmpty ? "Tool details" : "Read " + topic + " documentation"
            case "extensions": return "Extension"
            case "schedule": return "Schedule"
            default: break
            }
        }
        return item.string("text", item.string("kind").capitalized)
    }

    @ViewBuilder private func timeline(_ row: HelixRow) -> some View {
        if let run = row.timedRun {
            HStack(alignment: .top, spacing: 8) {
                render(row)
                Button {
                    let header = HelixRow(id: "run-" + row.owner, kind: .header(nil, disclosure: true),
                                          record: run, owner: row.owner)
                    header.toggle(session: session, draft: draft, open: false)
                } label: {
                    HStack(spacing: 6) {
                        if run.string("mode") != "persistent" {
                            HelixElapsed(started: run.number("started"))
                        }
                        Image(systemName: "chevron.down").font(.system(size: 10, weight: .medium))
                    }
                    .frame(height: 20)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .accessibilityHint("Hide activity")
                .help("Hide activity")
            }
        } else { render(row) }
    }

    @ViewBuilder private func render(_ row: HelixRow) -> some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HStack(alignment: .top) {
                Spacer(minLength: 42)
                VStack(alignment: .leading, spacing: 7) {
                    let files = item.object("data").strings("files")
                    ForEach(files.indices, id: \.self) { index in
                        Label(files[index], systemImage: "paperclip").font(.callout).foregroundStyle(.secondary)
                    }
                    Text(verbatim: item.string("text")).font(type.body)
                        .lineSpacing(type.leading)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 12).padding(.horizontal, 16)
                .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 21))
                .frame(maxWidth: 516, alignment: .trailing)
            }
            .foregroundStyle(Color.helixConversation)
            .padding(.vertical, 12)
        case .header(let progress, let disclosure):
            HStack(spacing: 10) {
                let clock = HelixRunClock(run: item, progress: progress)
                if disclosure {
                    let open = expanded[row.owner] ?? item.isActive
                    Button {
                        row.toggle(session: session, draft: draft)
                    } label: {
                        HStack(spacing: 7) {
                            clock
                            Image(systemName: open ? "chevron.down" : "chevron.right")
                                .font(.system(size: 10, weight: .medium))
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint(open ? "Hide activity" : "Show activity")
                } else { clock }
                if item.string("status") == "paused" {
                    Button("Resume") { session.runAction("resume", id: row.owner) }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(!session.connected || session.working.contains("control-" + row.owner))
                }
            }
            .font(.system(size: type.monoSize, design: .monospaced))
            .foregroundStyle(Color.helixMuted)
            .padding(.top, 4)
        case .wake:
            let data = item.object("data")
            let timestamp = Date(timeIntervalSince1970: Double(item.number("at")))
            let waiting = data.string("phase") == "waiting"
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: waiting ? "moon" : "clock.arrow.circlepath").frame(width: 16)
                Text(timestamp, style: .time).fixedSize()
                Text(verbatim: waiting ? data.string("wait_note") : item.string("text"))
                    .textSelection(.enabled)
                if data.number("late_by") >= 60 {
                    Text("· " + HelixFormat.elapsed(data.number("late_by")) + " late")
                }
            }
            .font(.system(size: type.monoSize, design: .monospaced))
            .foregroundStyle(Color.helixOutput)
            .help(HelixFormat.date(item.number("at")))
        case .agent(let agent):
            Button {
                draft.expanded[row.owner] = true
                draft.pinned = false
                session.showActivity(agent)
            } label: {
                HStack(spacing: 8) {
                    HelixAgentMark(id: agent.id)
                    Text(verbatim: agent.title).lineLimit(1).foregroundStyle(Color.helixConversation)
                    Spacer(minLength: 8)
                    Label(agent.state.text, systemImage: agent.state.symbol).font(.callout)
                    Image(systemName: "chevron.right").font(.caption)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("View agent activity")
            .accessibilityLabel("Agent · " + agent.title)
            .accessibilityValue(agent.state.text)
        case .group(let group):
            HelixLogButton(icon: group.icon, title: prefix(child, item) + group.title, open: group.open, failed: group.failed) {
                row.toggle(session: session, draft: draft)
            }
        case .command(let operation, let nested, let last):
            HelixCommandRow(session: session, operation: operation, open: expanded[row.id] == true,
                            nested: nested, last: last) {
                row.toggle(session: session, draft: draft)
            }
        case .step:
            HelixToolRow(session: session, event: item, title: prefix(child, item) + stepTitle(item),
                         expanded: expanded[row.id] == true) {
                row.toggle(session: session, draft: draft)
            }
        case .note, .answer:
            let data = item.object("data")
            HelixMarkdown(text: item.string("text"), citations: data.rows("citations"),
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"))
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
            .foregroundStyle(.red)
        }
    }
}

/// A longer streaming message changes the document height. Treat only
/// live scrolling as an instruction to stop following the latest response.
private struct HelixScrollMonitor: NSViewRepresentable {
    let draft: HelixDraft
    let active: String?

    final class Monitor: NSView {
        weak var draft: HelixDraft?
        var active: String?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            NotificationCenter.default.removeObserver(self)
            guard window != nil else { return }
            let center = NotificationCenter.default
            for name in [NSScrollView.didLiveScrollNotification, NSScrollView.didEndLiveScrollNotification] {
                center.addObserver(self, selector: #selector(scrolled(_:)), name: name, object: nil)
            }
        }
        @objc private func scrolled(_ notification: Notification) {
            guard let scroll = notification.object as? NSScrollView, scroll === enclosingScrollView,
                  let document = scroll.documentView else { return }
            let visible = scroll.documentVisibleRect
            let distance = document.isFlipped ? document.bounds.maxY - visible.maxY : visible.minY
            draft?.pinned = distance < 60
            if distance >= 60, let active, draft?.expanded[active] == nil { draft?.expanded[active] = true }
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.draft = draft
        view.active = active
    }
}
