import AppKit
import SwiftUI

/// A child has its own window into the event log. Main chat pagination never
/// changes this window. Streaming updates replace events with the same ID.
struct HelixAgentHistory {
    private(set) var events: [HelixObject] = []
    struct Entry: Identifiable {
        let event: HelixObject
        var operations: [HelixOperation] = []
        var id: Int64 { event.number("id") }
        var lastID: Int64 { operations.last?.event.number("id") ?? id }
    }
    private(set) var entries: [Entry] = []
    private(set) var hasEarlier = false
    private(set) var loaded = false

    /// Borrow only the growing text of an entry already in this agent's
    /// page. Its own transcript still supplies the rows and page boundaries.
    @MainActor mutating func preview(_ records: [HelixObject], for run: String) -> Bool {
        var changed = false
        for record in records where record.string("run") == run && record.object("data").flag("streaming") {
            let id = record.number("id")
            guard let index = events.lastIndex(where: { $0.number("id") == id }),
                  let entry = entries.lastIndex(where: { $0.id == id }), entries[entry].operations.isEmpty else { continue }
            let next = HelixStream.reconcile(events[index], with: record)
            guard next.string("text").utf8.count > events[index].string("text").utf8.count else { continue }
            events[index] = next
            entries[entry] = Entry(event: next)
            changed = true
        }
        return changed
    }

    mutating func merge(_ page: HelixObject, for item: HelixActivityItem, before: Int64?, following: Bool) throws {
        guard item.kind == .subagent, page.string("thread") == item.thread, page.string("run") == item.run,
              events.isEmpty || events.first?.string("run") == item.run,
              let incoming = page["events"] as? [HelixObject],
              let earlier = page["has_earlier"] as? Bool else { throw CocoaError(.coderReadCorrupt) }
        var previous: Int64 = 0
        for event in incoming {
            let id = event.number("id")
            guard event.string("run") == item.run, id > previous, id < (before ?? .max) else {
                throw CocoaError(.coderReadCorrupt)
            }
            previous = id
        }
        if let before {
            guard before == events.first?.number("id") else { return }
            events = incoming + events
            hasEarlier = earlier
        } else if earlier, following, page.number("page_events") > 0,
                  events.count / 2 >= Int(page.number("page_events")),
                  incoming.last?.number("id") != events.last?.number("id") {
            events = incoming
            hasEarlier = true
        } else if earlier, let first = incoming.first?.number("id"),
                  let overlap = events.lastIndex(where: { $0.number("id") == first }) {
            events.replaceSubrange(overlap..., with: incoming)
        } else {
            // A gap after disconnection must stay pageable. Joining unrelated
            // ranges would make the missing messages impossible to retrieve.
            events = incoming
            hasEarlier = earlier
        }
        // A sibling's progress or a scroll gesture does not change receipts.
        // The assignment has a separate section above the transcript.
        var questions = Set<String>()
        entries.removeAll(keepingCapacity: true)
        for event in HelixRow.activity(events) {
            let kind = event.string("kind")
            if kind == "ask" || kind == "answer", !event.questionID.isEmpty,
               !questions.insert(event.questionID).inserted { continue }
            if kind == "activity" && event.object("data").string("tool") == "agent" { continue }
            if let operation = HelixOperation(event, runStatus: item.status) {
                if entries.last?.operations.last == nil { entries.append(Entry(event: event)) }
                entries[entries.count - 1].operations.append(operation)
            } else {
                entries.append(Entry(event: event))
            }
        }
        loaded = true
    }
}

@MainActor struct HelixAgentTranscript: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let item: HelixActivityItem
    /// The detail page's own sections, scrolled together with the transcript.
    private let head: AnyView
    private let tail: AnyView

    @State private var history = HelixAgentHistory()
    @State private var before: Int64?
    @State private var error: String?
    @State private var failedBefore: Int64?
    @State private var retry = 0
    @Binding var hasMoreBelow: Bool
    @State private var following: Bool
    let jump: Int
    @State private var latestPage = 0

    /// A finished agent opens at its task and result, a running one at its end.
    init(session: HelixSession, item: HelixActivityItem, head: AnyView, tail: AnyView,
         hasMoreBelow: Binding<Bool>, jump: Int) {
        self.session = session
        self.item = item
        self.head = head
        self.tail = tail
        _hasMoreBelow = hasMoreBelow
        self.jump = jump
        _following = State(initialValue: item.active)
    }

    private var selected: Bool {
        guard session.current, session.threadID == item.thread, session.activityPresented, case let .activity(current) = session.activityPanel
        else { return false }
        return current.kind == .subagent && current.run == item.run && current.thread == item.thread
    }

    private var revision: String {
        "\(item.run)/\(item.record.string("timeline"))/\(item.status)/\(session.connected)/\(retry)"
    }

    var body: some View {
        VStack(spacing: 0) {
            if let error {
                HStack {
                    Text(error).foregroundStyle(.secondary)
                    Spacer()
                    Button("Retry") {
                        if let failedBefore, failedBefore == history.events.first?.number("id") {
                            before = failedBefore
                        } else {
                            failedBefore = nil
                            retry += 1
                        }
                    }
                    .disabled(before != nil || !session.connected)
                }
                .padding(.horizontal, 15).padding(.bottom, 10)
            }
            conversation
        }
        .task(id: revision) { await load(before: nil) }
        .onReceive(stream.changed) { records in
            guard selected, item.active, let records, records.contains(where: { $0.string("run") == item.run }) else { return }
            if history.preview(records, for: item.run) { latestPage += 1 }
        }
        .task(id: before) {
            guard let boundary = before else { return }
            await load(before: boundary)
            before = nil
        }
    }

    private func load(before boundary: Int64?) async {
        guard selected, session.connected else { return }
        var args: HelixObject = ["thread": item.thread, "run": item.run]
        if let boundary { args["before"] = boundary }
        do {
            let response = try await session.transport.send("activity.transcript", args)
            guard !Task.isCancelled, selected else { return }
            guard let page = response as? HelixObject else { throw CocoaError(.coderReadCorrupt) }
            try history.merge(page, for: item, before: boundary, following: following && before == nil)
            // A page read can finish behind the latest frame.
            if item.active { _ = history.preview(session.events, for: item.run) }
            if boundary == nil { latestPage += 1 }
            if failedBefore == nil || boundary != nil {
                error = nil
                failedBefore = nil
            }
        } catch {
            guard !Task.isCancelled, selected else { return }
            failedBefore = boundary
            self.error = error.localizedDescription
        }
    }

    private var conversation: some View {
        var entries = history.entries[...]
        // A finished agent's final answer has its own section.
        let answer = item.status == "completed" ? item.record.string("summary") : ""
        if !answer.isEmpty, let last = entries.last?.event, last.string("kind") == "assistant", last.string("text") == answer {
            entries.removeLast()
        }
        return ScrollViewReader { [entries] proxy in
            HelixFadingScroll(onOverflow: { hasMoreBelow = $0 }) {
                LazyVStack(alignment: .leading, spacing: 12) {
                    head
                    if history.loaded {
                        Color.helixLine.frame(height: 1).accessibilityHidden(true)
                        if history.hasEarlier {
                            Button(before == nil ? "Show earlier messages" : "Loading earlier messages…") {
                                following = false
                                before = history.events.first?.number("id")
                            }
                            .buttonStyle(.link)
                            .disabled(before != nil || !session.connected)
                            .frame(maxWidth: .infinity)
                        }
                        if entries.isEmpty {
                            Text(item.active ? "No messages yet" : "Nothing else was recorded").foregroundStyle(.secondary)
                        }
                        ForEach(entries) { entry in
                            HelixAgentEntry(session: session, entry: entry, item: item) { following = false }
                        }
                    } else if selected && error == nil && session.connected {
                        ProgressView().helixStatus("activity.loading", "Loading agent conversation").controlSize(.small).frame(maxWidth: .infinity)
                    }
                    tail
                    Color.clear.frame(height: 12).id("end")
                }
                .padding(.horizontal, 16).padding(.top, 8)
                .background(HelixScrollMonitor(bottomMargin: 8) { pinned in
                    if following != pinned { following = pinned }
                })
            }
            .onChange(of: entries.first?.id) { old, next in
                guard let old, let next, next < old else { return }
                if let anchor = entries.first(where: { $0.lastID >= old }) {
                    proxy.scrollTo(anchor.id, anchor: .top)
                }
            }
            .onChange(of: latestPage) {
                if following { proxy.scrollTo("end", anchor: .bottom) }
            }
            .onChange(of: jump) {
                following = true
                proxy.scrollTo("end", anchor: .bottom)
            }
        }
    }
}

@MainActor private struct HelixAgentEntry: View {
    let session: HelixSession
    let entry: HelixAgentHistory.Entry
    let item: HelixActivityItem
    let onInspect: () -> Void
    @State private var open = false

    var body: some View {
        if entry.operations.count > 1, let first = entry.operations.first {
            let group = HelixOperationGroup(first: first, operations: entry.operations) { _ in open }
            VStack(alignment: .leading, spacing: 10) {
                group.button {
                    onInspect()
                    open.toggle()
                }
                if open {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(entry.operations) { operation in
                            HelixAgentMessage(session: session, event: operation.event, item: item, onInspect: onInspect)
                        }
                    }
                    .padding(.leading, 18)
                    .overlay(alignment: .leading) { HelixStepGuide().padding(.leading, 9) }
                }
            }
        } else {
            HelixAgentMessage(session: session, event: entry.event, item: item, onInspect: onInspect)
        }
    }
}

@MainActor private struct HelixAgentMessage: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let event: HelixObject
    let item: HelixActivityItem
    let onInspect: () -> Void
    @State private var expanded = false

    var body: some View {
        let text = event.string("text")
        let data = event.object("data")
        let kind = event.string("kind")
        if kind == "ask" || kind == "answer", let question = session.snapshot.rows("questions").first(where: {
            $0.string("run") == item.run && $0.recordID == event.questionID
        }), question.string("status") != "open" {
            HelixQuestionReceipt(session: session, question: question)
        } else if kind == "user" || kind == "answer" {
            bubble("You", text, copy: true)
        } else if kind == "assistant" || kind == "commentary" {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 5) {
                    if let identity = item.identity { HelixAgentEmblem(agent: identity, size: 14) }
                    Text(verbatim: item.name).font(type.medium(12)).foregroundStyle(Color.helixOutput)
                }
                HelixMarkdown(text: text, citations: data.rows("citations"),
                              commentary: kind == "commentary", streaming: data.flag("streaming"), answeredAt: event.answeredAt)
            }
        } else if kind == "summary" {
            HelixReasoningSummary(event: event, expanded: expanded, toggle: toggle)
        } else if kind == "error" {
            Text(verbatim: text).foregroundStyle(Color.helixBad).textSelection(.enabled)
        } else if kind == "ask" {
            let question = session.snapshot.rows("questions").first {
                $0.string("run") == item.run && $0.recordID == event.questionID
            }
            let titles = question?.rows("items").map { $0.string("title") }.joined(separator: "\n")
            bubble("Question from " + item.name, titles ?? text)
        } else if kind == "status", ["waiting", "resume", "timer", "offline"].contains(data.string("phase")) {
            HelixWakeEvent(event: event)
        } else if let operation = HelixOperation(event, runStatus: item.status), !operation.usesToolRow {
            HelixCommandRow(session: session, operation: operation, open: expanded,
                            readOnly: true, toggle: toggle)
        } else if ["tool", "result", "job"].contains(kind) {
            HelixToolRow(session: session, event: event, title: text, expanded: expanded,
                         readOnly: true, toggle: toggle)
        } else {
            Label { Text(text) } icon: { HelixStepIcon(kind: HelixStepKind.of(event)) }
                .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
        }
    }

    private func toggle() {
        onInspect()
        expanded.toggle()
    }

    private func bubble(_ label: String, _ text: String, copy: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(label).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                if copy {
                    Spacer()
                    HelixCopyButton(text: text, label: "Copy message")
                }
            }
            Text(verbatim: text).font(type.body).textSelection(.enabled).lineSpacing(type.leading)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Color.helixTint, in: HelixShape(12))
    }
}
