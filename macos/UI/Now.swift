import SwiftUI

/// The Now page asks the service for work in all chats while it is on screen.
@MainActor final class HelixNowModel: ObservableObject {
    @Published private(set) var data: HelixObject = [:]
    @Published private(set) var failure: String?
    /// When the page was opened the time before this one.
    let since: Int64
    private var cursor: Int64?
    private let file = Transport.root.appendingPathComponent("overview-visit")

    init() {
        since = (try? String(contentsOf: file, encoding: .utf8)).flatMap { Int64($0) } ?? 0
        visit()
    }

    func visit() {
        try? String(Int64(Date().timeIntervalSince1970)).write(to: file, atomically: true, encoding: .utf8)
    }

    func poll(_ session: HelixSession) async {
        while !Task.isCancelled {
            if session.connected { await refresh(session.transport) }
            let busy = data.rows("runs").contains { $0.string("status") == "running" } || !data.rows("commands").isEmpty
            try? await Task.sleep(for: .milliseconds(busy ? 700 : 2_000))
        }
    }

    private func refresh(_ transport: Transport) async {
        do {
            var args: HelixObject = [:]
            if let cursor { args["cursor"] = cursor }
            guard let reply = try await transport.send("overview", args) as? HelixObject, !Task.isCancelled else { return }
            failure = nil
            guard !reply.flag("unchanged") else { return }
            data = reply
            // What was on screen is not new next time, even after a quit.
            visit()
            cursor = reply.number("cursor")
        } catch {
            failure = error.localizedDescription
        }
    }
}

/// A ledger of everything that is running, waiting or just finished.
@MainActor struct HelixNow: View {
    @ObservedObject var session: HelixSession
    @StateObject private var model = HelixNowModel()
    @Environment(\.helixType) private var type

    private var runs: [HelixObject] { model.data.rows("runs") }
    private var working: [HelixObject] { runs.filter { $0.string("status") != "waiting" } }
    private var sleeping: [HelixObject] {
        // A task that waits for an answer is already under Needs you.
        runs.filter { $0.string("status") == "waiting" && !HelixWait($0).forAnswer }
            .sorted { wake($0) < wake($1) }
    }
    private var commands: [HelixObject] { model.data.rows("commands") }
    private var finished: [HelixObject] { model.data.rows("finished") }
    private var schedules: [HelixObject] {
        Array(session.snapshot.rows("schedules").filter { $0.string("status") == "active" && $0.number("next_due") > 0 }
            .sorted { $0.number("next_due") < $1.number("next_due") }.prefix(4))
    }
    private var needs: Bool { !session.questions.isEmpty || !session.approvals.isEmpty }
    private var empty: Bool {
        !needs && runs.isEmpty && commands.isEmpty && schedules.isEmpty && finished.isEmpty
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if let failure = model.failure {
                    Text(failure).font(.callout).foregroundStyle(Color.helixBad).padding(.vertical, 8)
                }
                if empty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(model.data.isEmpty ? "Looking…" : "Nothing is running")
                            .font(type.medium(15))
                        if !model.data.isEmpty {
                            Text("Tasks, questions, timers and results from every chat show up here.")
                                .font(type.regular(13)).foregroundStyle(Color.helixMuted)
                            Button("New Chat") { session.newChat() }.buttonStyle(.helixSoft).padding(.top, 4)
                        }
                    }
                    .padding(.top, 24)
                } else {
                    needsSection
                    section("Working", working) { runRow($0) }
                    section("Sleeping", sleeping) { runRow($0) }
                    section("Commands", commands) { commandRow($0) }
                    section("Next", schedules) { scheduleRow($0) }
                    section("Finished", finished) { finishedRow($0) }
                }
            }
            .frame(maxWidth: 720, alignment: .leading)
            .padding(.horizontal, 22).padding(.bottom, 32)
            .frame(maxWidth: .infinity)
        }
        .helixCleanScroll()
        .scrollBounceBehavior(.basedOnSize)
        .task(id: session.connected) { await model.poll(session) }
        .onDisappear { model.visit() }
    }

    // MARK: Sections

    @ViewBuilder private var needsSection: some View {
        if needs {
            heading("Needs you", count: session.questions.count + session.approvals.count)
            ForEach(session.approvals, id: \.recordID) { approval in
                row(glyph: (.ask, .mint), title: chatTitle(approval.string("thread")),
                    detail: "Approval: " + HelixApprovals.explanation(approval), meta: "",
                    id: "approval-" + approval.recordID, open: { session.show(.chat(approval.string("thread"))) }) {
                    Button("Review") { session.show(.chat(approval.string("thread"))) }
                }
            }
            ForEach(session.questions, id: \.recordID) { question in
                row(glyph: (.ask, .mint), title: chatTitle(question.string("thread")),
                    detail: question.rows("items").first?.string("title") ?? "Question", meta: "",
                    id: "question-" + question.recordID, open: { session.showQuestion(question) }) {
                    Button("Answer") { session.showQuestion(question) }
                }
            }
        }
    }

    @ViewBuilder private func section(_ title: String, _ items: [HelixObject],
                                      @ViewBuilder content: @escaping (HelixObject) -> some View) -> some View {
        if !items.isEmpty {
            heading(title, count: items.count)
            ForEach(items, id: \.recordID) { content($0) }
        }
    }

    private func heading(_ title: String, count: Int) -> some View {
        HStack(spacing: 6) {
            Text(title).font(type.medium(12))
            Text("\(count)").font(type.regular(12).monospacedDigit()).foregroundStyle(Color.helixFaint)
        }
        .foregroundStyle(Color.helixMuted)
        .padding(.top, 20).padding(.bottom, 4).padding(.horizontal, 8)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    // MARK: Rows

    private func runRow(_ run: HelixObject) -> some View {
        let status = run.string("status"), id = run.recordID, waiting = status == "waiting"
        let busy = session.working.contains("control-" + id) || !session.connected
        return row(glyph: (HelixState(status), .mint), title: title(run), detail: doing(run), meta: meta(run),
                   id: "run-" + id, open: { open(run) }) {
            if waiting && HelixWait(run).canWake || status == "paused" {
                Button(status == "paused" ? "Resume" : "Wake") { session.wake(run) }.disabled(busy)
            }
            Button("Stop") { session.runAction("cancel", id: id) }.disabled(busy)
        }
    }

    private func commandRow(_ command: HelixObject) -> some View {
        let id = command.recordID
        let title = command.string("title")
        return row(glyph: (.run, .machine), title: title.isEmpty ? command.string("command") : title,
                   detail: chatTitle(command.string("thread")),
                   meta: elapsed(command.number("started")), id: "command-" + id,
                   open: { session.show(.chat(command.string("thread")), row: "run-" + command.string("run")) }) {
            if command.flag("controllable") {
                Button("Stop") {
                    session.request("job.control", ["run": command.string("run"), "job": id, "signal": "TERM"],
                                    key: "control-" + id)
                }
                .disabled(session.working.contains("control-" + id) || !session.connected)
            }
        }
    }

    private func scheduleRow(_ schedule: HelixObject) -> some View {
        row(glyph: (.queue, .machine), title: schedule.string("title"),
            detail: "Scheduled", meta: moment(schedule.number("next_due")),
            id: "schedule-" + schedule.recordID, open: { session.show(.scheduled) }) { EmptyView() }
    }

    private func finishedRow(_ item: HelixObject) -> some View {
        let fresh = model.since > 0 && item.number("ended") > model.since
        let status = item.string("status")
        return row(glyph: (HelixState(status), .mint), title: title(item), detail: preview(item.string("result")),
                   meta: (fresh ? "New · " : "") + ago(item.number("ended")), id: "done-" + item.recordID,
                   lines: 2, fresh: fresh, open: { open(item) }) { EmptyView() }
    }

    private func row(glyph: (state: HelixState, hue: HelixHue), title: String, detail: String, meta: String,
                     id: String, lines: Int = 1, fresh: Bool = false, open: @escaping () -> Void,
                     @ViewBuilder actions: () -> some View) -> some View {
        HelixNowRow(glyph: glyph, title: title, detail: detail, meta: meta, lines: lines, fresh: fresh,
                    open: open, actions: actions())
            .id(id)
    }

    // MARK: Text

    /// The first words of a result, without blank lines and code fences.
    private func preview(_ text: String) -> String {
        text.split(whereSeparator: \.isNewline)
            .filter { !$0.hasPrefix("```") && !$0.allSatisfy(\.isWhitespace) }
            .joined(separator: " ")
    }

    private func open(_ item: HelixObject) {
        session.show(.chat(item.string("thread")), row: "run-" + item.recordID)
    }

    private func chatTitle(_ thread: String) -> String {
        session.threads.first { $0.recordID == thread }?.string("title", "New Chat") ?? "Chat"
    }

    private func title(_ item: HelixObject) -> String {
        let name = item.string("title", "New Chat")
        let project = session.projects.first { $0.recordID == item.string("project") }?.string("name") ?? ""
        return project.isEmpty ? name : name + "  ·  " + project
    }

    private func doing(_ run: HelixObject) -> String {
        let status = run.string("status")
        var parts: [String] = []
        if status == "waiting" {
            let wait = HelixWait(run)
            parts.append(wait.note.isEmpty ? wait.reason : wait.note)
        } else if status == "paused" {
            parts.append("Paused")
        } else if !run.string("doing").isEmpty {
            parts.append(run.string("doing"))
        } else {
            parts.append(status == "ready" ? "Queued" : "Working")
        }
        let agents = run.number("agents")
        if agents > 0 { parts.append(agents == 1 ? "1 agent" : "\(agents) agents") }
        return parts.joined(separator: " · ")
    }

    private func wake(_ run: HelixObject) -> Int64 {
        let at = run.number("wake_at")
        return at > 0 ? at : .max
    }

    private func meta(_ run: HelixObject) -> String {
        if run.string("status") == "waiting", run.number("wake_at") > 0 {
            return "Wakes " + moment(run.number("wake_at"))
        }
        return elapsed(run.number("started"))
    }

    private func elapsed(_ since: Int64) -> String {
        since > 0 ? HelixFormat.elapsed(Int64(Date().timeIntervalSince1970) - since) : ""
    }

    private func ago(_ stamp: Int64) -> String {
        stamp > 0 ? elapsed(stamp) + " ago" : ""
    }

    private func moment(_ stamp: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(stamp))
        let calendar = Calendar.current
        if calendar.isDateInToday(date) { return "at " + date.formatted(date: .omitted, time: .shortened) }
        if calendar.isDateInTomorrow(date) { return "tomorrow at " + date.formatted(date: .omitted, time: .shortened) }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}

private struct HelixNowRow<Actions: View>: View {
    let glyph: (state: HelixState, hue: HelixHue)
    let title: String
    let detail: String
    let meta: String
    let lines: Int
    let fresh: Bool
    let open: () -> Void
    let actions: Actions
    @State private var hover = false
    @Environment(\.helixType) private var type

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Button(action: open) {
                HStack(alignment: .top, spacing: 12) {
                    HelixStrand(state: glyph.state, hue: glyph.hue)
                        .frame(width: 20, height: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: title).font(type.medium(13)).lineLimit(1)
                        if !detail.isEmpty {
                            Text(verbatim: detail).font(type.regular(12.5)).foregroundStyle(Color.helixMuted)
                                .lineLimit(lines).multilineTextAlignment(.leading)
                        }
                    }
                    Spacer(minLength: 8)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint("Open chat")
            if !meta.isEmpty {
                Text(verbatim: meta).font(type.regular(11.5).monospacedDigit())
                    .foregroundStyle(fresh ? Color.helixMint : .helixFaint)
                    .lineLimit(1).padding(.top, 2)
            }
            HStack(spacing: 6) { actions }
                .buttonStyle(.helixSoft).controlSize(.small)
        }
        .padding(.horizontal, 8).padding(.vertical, 8)
        .background(hover ? Color.helixHover : .clear, in: HelixShape(8, .continuous))
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).padding(.leading, 40) }
        .onHover { hover = $0 }
    }
}
