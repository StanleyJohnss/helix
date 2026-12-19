import AppKit
import SwiftUI

struct HelixRow: Identifiable {
    enum Kind {
        case user, header, step, note, answer, research, question, artifact, error
        case group(HelixOperationGroup)
        case command(HelixOperation, nested: Bool, last: Bool)
    }
    let id: String
    let kind: Kind
    let record: HelixObject
    let owner: String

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
        case .command:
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
    private static func activity(_ events: [HelixObject]) -> [HelixObject] {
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
                for field in ["job", "status", "output", "preview", "error", "duration_ms", "source_id", "exit_code"] {
                    if let value = job[field], !(value is NSNull) { data[field] = value }
                }
                if !job.string("error").isEmpty { data["status"] = "failed" }
            }
            merged["data"] = data
            return merged
        }
    }

    /// Rows are individual lazy children, including within a single long task.
    /// Only root turns render as messages. Child events keep their owner ID.
    @MainActor static func make(_ session: HelixSession, expanded: [String: Bool]) -> [HelixRow] {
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
        var rows: [HelixRow] = []
        for run in runs where run.string("parent").isEmpty {
            let id = run.recordID
            if session.hasEarlier && !run.isActive && events[id] == nil && artifacts[id] == nil { continue }
            let visible = expanded[id] ?? run.isActive
            let history = visible ? activity(events[id] ?? []) : events[id] ?? []
            let first = history.first { $0.string("kind") == "user" && $0.string("run") == id }
            if let first {
                rows.append(HelixRow(id: "prompt-" + id, kind: .user, record: first, owner: id))
            }
            rows.append(HelixRow(id: "run-" + id, kind: .header, record: run, owner: id))
            var placed = Set<String>()
            func add(_ kind: Kind, _ key: String, _ record: HelixObject) {
                if placed.insert(key).inserted { rows.append(HelixRow(id: key, kind: kind, record: record, owner: id)) }
            }
            let answers = questions[id] ?? []
            let objects = artifacts[id] ?? []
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
                if visible, let operation = HelixOperation(event, runStatus: statuses[runID] ?? "") {
                    if let previous = bundle.last, previous.event.string("run") != runID { flushCommands() }
                    bundle.append(operation)
                    continue
                }
                flushCommands()
                let isRoot = event.string("run") == id
                let key = "event-\(id)-\(event.number("id"))"
                let data = event.object("data")
                switch event.string("kind") {
                case "user" where isRoot:
                    if first?.number("id") != event.number("id") { add(.user, key, event) }
                case "answer" where isRoot: add(.user, key, event)
                case "assistant" where isRoot: add(.answer, key, event)
                case "error" where isRoot: add(.error, key, event)
                case "ask":
                    let question = data.string("question", data.string("question_id"))
                    if let match = answers.first(where: { $0.recordID == question }), visible || match.string("status") != "answered" {
                        add(.question, "question-" + question, match)
                    }
                case "artifact":
                    let artifact = data.string("artifact_id")
                    if let match = objects.first(where: { $0.string("artifact_id") == artifact }) {
                        add(.artifact, "artifact-" + artifact, match)
                    }
                case "usage": break
                case "commentary" where isRoot:
                    if data.flag("public_research") && !data.rows("citations").isEmpty {
                        add(.research, key, event)
                    } else if visible { add(.note, key, event) }
                default:
                    if visible { add(.step, key, event) }
                }
            }
            flushCommands()
            if !session.hasEarlier {
                for item in answers where visible || item.string("status") != "answered" {
                    add(.question, "question-" + item.recordID, item)
                }
            }
            for item in objects { add(.artifact, "artifact-" + item.string("artifact_id"), item) }
            if !run.string("error").isEmpty && !history.contains(where: { $0.string("kind") == "error" }) {
                add(.error, "failure-" + id, ["text": run.string("error")])
            }
        }
        return rows
    }
}

@MainActor struct HelixChat: View {
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    private var expanded: [String: Bool] { draft.expanded }
    @State private var away = false
    @State private var seeking: String?

    var body: some View {
        GeometryReader { area in
            VStack(spacing: 0) {
                if session.runs.isEmpty {
                    emptyChat
                } else {
                    conversation
                }
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var emptyChat: some View {
        VStack(spacing: 13) {
            HelixMark(size: 57)
            Text("What are we working on?").font(.system(size: 24, weight: .semibold))
            if !session.canStart {
                Button(session.provider.flag("connected") ? "Review ChatGPT plan…" : "Sign in with ChatGPT…") {
                    session.openSettings("chatgpt")
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
            } else {
                Text("Choose Custom below to let Astra work with files, search the web or use connected apps.")
                    .font(.system(size: 14))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: 395)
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
                            render(row)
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
                    .frame(maxWidth: 724)
                    .padding(.horizontal, 29)
                    .padding(.top, 12)
                    .frame(maxWidth: .infinity)
                    .background(HelixScrollMonitor(draft: draft))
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
                        if HelixRow.make(session, expanded: expanded).contains(where: { $0.id == target }) {
                            session.locating = target
                            break
                        }
                    }
                    if !Task.isCancelled { seeking = nil }
                }
                .onChange(of: session.snapshot.number("cursor")) {
                    if draft.pinned { proxy.scrollTo("tail", anchor: .bottom) }
                }
                .onChange(of: size.size) {
                    if draft.pinned { proxy.scrollTo("tail", anchor: .bottom) }
                    else if let row = draft.visibleRow { proxy.scrollTo(row, anchor: .top) }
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

    private func locate(_ row: String, in rows: [HelixRow], with proxy: ScrollViewProxy) {
        draft.pinned = false
        draft.visibleRow = row
        if rows.contains(where: { $0.id == row }) {
            seeking = nil
            proxy.scrollTo(row, anchor: .top)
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

    @ViewBuilder private func render(_ row: HelixRow) -> some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HStack(alignment: .top) {
                Spacer(minLength: 55)
                VStack(alignment: .leading, spacing: 7) {
                    let files = item.object("data").strings("files")
                    ForEach(files.indices, id: \.self) { index in
                        Label(files[index], systemImage: "paperclip").font(.callout).foregroundStyle(.secondary)
                    }
                    Text(verbatim: item.string("text")).font(.system(size: 14.5))
                        .lineSpacing(2)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 11).padding(.horizontal, 15)
                .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 17))
            }
            .padding(.top, 12)
        case .header:
            Button {
                row.toggle(session: session, draft: draft)
            } label: {
                HStack(spacing: 7) {
                    HelixRunClock(run: item)
                    Image(systemName: expanded[row.owner] ?? item.isActive ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .medium))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .padding(.top, 4)
            .accessibilityHint("Show or hide activity")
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
            Button {
                draft.expanded[row.owner] = true
                draft.pinned = false
                session.inspector = .step(item)
            } label: {
                HStack(spacing: 9) {
                    Image(systemName: HelixFormat.icon(item)).frame(width: 17)
                    if child { Text("Agent · " + item.string("run").prefix(6)).font(.caption) }
                    Text(verbatim: item.string("text", item.string("kind").capitalized)).lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 10)
                    let duration = item.object("data").number("duration_ms")
                    if duration > 0 {
                        Text(duration < 1000 ? "\(duration) ms" : HelixFormat.elapsed(duration / 1000)).monospacedDigit()
                    }
                    Image(systemName: "chevron.right").font(.caption)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .padding(.leading, 8)
        case .note:
            Text(verbatim: item.string("text"))
                .font(.system(size: 14))
                .foregroundStyle(Color.helixConversation)
                .lineSpacing(5.5)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 5)
        case .answer:
            HelixMarkdown(text: item.string("text"), citations: item.object("data").rows("citations"))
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
                Text(verbatim: item.string("text")).textSelection(.enabled)
            } icon: {
                Image(systemName: "exclamationmark.triangle")
            }
            .foregroundStyle(.red)
        }
    }
}

struct HelixRunClock: View {
    let run: HelixObject

    var body: some View {
        if run.isActive {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                let seconds = Int64(context.date.timeIntervalSince1970) - run.number("started")
                let status = run.string("status")
                let label = status == "waiting" ? "Waiting" : status == "paused" ? "Paused" : "Working"
                Text("\(label) · \(HelixFormat.elapsed(seconds))").monospacedDigit()
            }
        } else {
            let status = run.string("status")
            let label = status == "failed" ? "Failed after" : status == "cancelled" ? "Stopped after" : "Worked for"
            Text("\(label) \(HelixFormat.elapsed(run.number("ended") - run.number("started")))")
        }
    }
}


/// A longer streaming message changes the document height. Treat only
/// live scrolling as an instruction to stop following the latest response.
private struct HelixScrollMonitor: NSViewRepresentable {
    let draft: HelixDraft

    final class Monitor: NSView {
        weak var draft: HelixDraft?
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
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) { view.draft = draft }
}
