import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, step, note, summary, answer, research, question, artifact, error, wake
        case header(summary: String, disclosure: Bool)
        case agent(HelixActivityItem)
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

    var isStep: Bool {
        switch kind {
        case .step, .note, .summary, .wake, .agent, .group, .command: true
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
                    if !["ask", "artifact", "error"].contains(kind) { continue }
                }
                if let operation = HelixOperation(event, runStatus: statuses[runID] ?? "") {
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
                case "summary" where isRoot:
                    if !event.string("text").isEmpty { add(.summary, key, event, detail: true) }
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
            if run.isActive || disclosure || ["failed", "cancelled"].contains(run.string("status")) {
                let helpers = runs.lazy.filter { $0.string("parent") == id }.count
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

@MainActor struct HelixChat: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    private var expanded: [String: Bool] { draft.expanded }
    @State private var away = false
    @State private var seeking: String?

    var body: some View {
        GeometryReader { area in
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
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var emptyChat: some View {
        VStack(spacing: 12) {
            // A small window gives the space to the composer.
            ViewThatFits(in: .vertical) {
                HelixMark(size: 112)
                HelixMark(size: 57)
                Color.clear.frame(height: 0)
            }
            Text("What should Helix take on?").font(type.heading(22))
            if !session.canStart && !session.needsModelSelection {
                Button(session.provider.flag("connected") ? "Review ChatGPT plan…" : "Sign in with ChatGPT…") {
                    session.openSettings("chatgpt")
                }
                .controlSize(.large)
                .buttonStyle(.helixPrimary)
            }
            HelixSinceLastVisit(session: session)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var conversation: some View {
        let rows = HelixRow.make(session, expanded: expanded)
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
                .background(Color.helixCanvas)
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
                        // Keep the button clear of text without resizing the clip view.
                        Color.helixCanvas.frame(height: 42).accessibilityHidden(true)
                        HelixIconButton("arrow.down", "Jump to latest", size: 30, circular: true) {
                            seeking = nil
                            draft.pinned = true
                            proxy.scrollTo("tail", anchor: .bottom)
                        }
                        .background(Color.helixSurface, in: Circle())
                        .overlay(Circle().strokeBorder(Color.helixComposerLine))
                        .shadow(color: .black.opacity(0.08), radius: 4, y: 1)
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

    @ViewBuilder private func rail(_ row: HelixRow) -> some View {
        if row.isStep {
            render(row)
                .padding(.leading, 24)
                .overlay(alignment: .topLeading) {
                    HelixRail(row: row).allowsHitTesting(false).accessibilityHidden(true)
                }
        } else {
            render(row)
        }
    }

    @ViewBuilder private func render(_ row: HelixRow) -> some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HelixUserMessage(text: item.string("text"), files: item.object("data").strings("files"))
        case .header(let summary, let disclosure):
            if disclosure {
                let open = expanded[row.owner] ?? item.isActive
                Button {
                    row.toggle(session: session, draft: draft)
                } label: {
                    HelixRunHeader(run: item, summary: summary, open: open)
                }
                .buttonStyle(.plain)
                .accessibilityHint(open ? "Hide activity" : "Show activity")
            } else {
                HelixRunHeader(run: item, summary: summary)
            }
        case .wake:
            HelixWakeEvent(event: item)
        case .agent(let agent):
            let detail = agent.progress?.detail ?? ""
            Button {
                draft.expanded[row.owner] = true
                session.showActivity(agent)
            } label: {
                HStack(spacing: 9) {
                    HelixStrand(state: agent.glyph, hue: agent.hue)
                    Text(verbatim: agent.title).lineLimit(1).foregroundStyle(Color.helixConversation)
                    Spacer(minLength: 8)
                    Text(detail.isEmpty ? agent.state : detail).font(.callout).lineLimit(1)
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
                }
                .foregroundStyle(Color.helixMuted)
                .frame(minHeight: 22)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("View agent activity")
            .accessibilityLabel("Agent · " + agent.title)
            .accessibilityValue(detail.isEmpty ? agent.state : agent.state + ", " + detail)
        case .group(let group):
            HelixLogButton(icon: group.icon, title: prefix(child, item) + group.title, open: group.open,
                           failed: group.failed, active: group.running) {
                row.toggle(session: session, draft: draft)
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
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"))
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

/// The strand beside the steps of a run. An agent leaves it as a curve in
/// the agent's own color and carries that color to its row in the panel.
private struct HelixRail: View {
    static let spacing: CGFloat = 13
    let row: HelixRow

    var body: some View {
        Canvas { context, size in
            let x: CGFloat = 9, y: CGFloat = 11
            func line(_ from: CGFloat, _ to: CGFloat) {
                var path = Path()
                path.move(to: CGPoint(x: x, y: from))
                path.addLine(to: CGPoint(x: x, y: to))
                context.stroke(path, with: .color(.helixMint.opacity(0.5)), lineWidth: 1.5)
            }
            if row.joinsPrevious { line(0, y) }
            if row.joinsNext { line(y, size.height) }
            switch row.kind {
            case .agent(let agent):
                var branch = Path()
                branch.move(to: CGPoint(x: x, y: max(0, y - 9)))
                branch.addCurve(to: CGPoint(x: 23, y: y), control1: CGPoint(x: x, y: y), control2: CGPoint(x: 14, y: y))
                context.stroke(branch, with: .color(agent.hue.color), style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            case .wake:
                let ring = Path(ellipseIn: CGRect(x: x - 3, y: y - 3, width: 6, height: 6))
                context.fill(ring, with: .color(.helixCanvas))
                context.stroke(ring, with: .color(.helixMint), lineWidth: 1.5)
            default:
                context.fill(Path(ellipseIn: CGRect(x: x - 2.5, y: y - 2.5, width: 5, height: 5)), with: .color(.helixMint))
            }
        }
        .frame(width: 24)
        .padding(.bottom, row.joinsNext ? -Self.spacing : 0)
    }
}

/// Finished work and open questions from other chats, shown where the next
/// task starts. Nothing appears when there is nothing new.
@MainActor private struct HelixSinceLastVisit: View {
    @ObservedObject var session: HelixSession

    var body: some View {
        let asking = Set(session.questions.map { $0.string("thread") })
        let news = session.threads.filter { asking.contains($0.recordID) || session.hasUnreadResult($0) }
        if !news.isEmpty {
            VStack(alignment: .leading, spacing: 1) {
                Text("Since you were last here")
                    .font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
                    .padding(.horizontal, 10).frame(height: 24)
                ForEach(news.prefix(4), id: \.recordID) { thread in
                    let asks = asking.contains(thread.recordID)
                    HelixNewsRow(title: thread.string("title", "New Chat"), state: asks ? .ask : .done,
                                 at: thread.number("updated")) {
                        if let question = session.preferredQuestion(in: thread.recordID) { session.showQuestion(question) }
                        else { session.show(.chat(thread.recordID)) }
                    }
                }
            }
            .frame(maxWidth: 420)
            .padding(.top, 14)
        }
    }
}

private struct HelixNewsRow: View {
    let title: String
    let state: HelixState
    let at: Int64
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 9) {
                HelixStrand(state: state)
                Text(verbatim: title).lineLimit(1)
                Spacer(minLength: 8)
                Text(state == .ask ? "Needs an answer" : HelixFormat.date(at))
                    .font(.system(size: 11).monospacedDigit()).foregroundStyle(Color.helixMuted)
            }
            .padding(.horizontal, 10).frame(height: 32)
            .background(hover ? Color.helixHover : .clear, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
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
                HelixMessageCopy(text: text, visible: hover)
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
            .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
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

struct HelixMessageCopy: View {
    let text: String
    var visible = true
    @FocusState private var focused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var copied = false

    var body: some View {
        HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : "Copy message", size: 24) {
            HelixFormat.copy(text)
            copied = true
        }
        .foregroundStyle(Color.helixOutput)
        .focused($focused)
        .opacity(visible || focused || voiceOver || copied ? 1 : 0)
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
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
        let caption = waiting && !note.isEmpty ? "Wait · " + note : event.string("text")
        let late = data.number("late_by")
        let timestamp = Date(timeIntervalSince1970: Double(event.number("at")))
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Image(systemName: waiting ? "clock" : "clock.arrow.circlepath")
                .frame(width: 16).accessibilityHidden(true)
            Text(timestamp, style: .time).monospacedDigit().fixedSize()
            Text(verbatim: caption + (late >= 60 ? " · " + HelixFormat.elapsed(late) + " late" : ""))
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixOutput)
        .help(HelixFormat.date(event.number("at")))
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
