import AppKit
import SwiftUI

/// A service wait can end on either the selected event or its deadline.
struct HelixWait {
    let reason: String
    let note: String
    let wake: Date?
    let timerOnly: Bool
    let forAnswer: Bool
    let canWake: Bool

    static func isResting(_ run: HelixObject) -> Bool {
        run.string("status") == "waiting" && HelixWait(run).canWake
    }

    init(_ data: HelixObject) {
        let condition = data.string("wait_for").split(separator: ":").first
        let stage = data.string("stage")
        timerOnly = condition == "timer"
        forAnswer = condition == "answer" || condition == "question" || stage == "wait_answer"
        canWake = !forAnswer && condition != "interface" && stage != "wait_interface"
        switch condition {
        case "job":
            reason = stage == "wait_file" ? "Waiting for a file" : "Waiting for a command"
        case "child": reason = "Waiting for an agent"
        case "interface": reason = "Waiting for Helix"
        case "answer", "question": reason = "Waiting for an answer"
        default: reason = forAnswer ? "Waiting for an answer" : "Waiting"
        }
        note = data.string("wait_note").trimmingCharacters(in: .whitespacesAndNewlines)
        let stamp = data.number("wake_at")
        wake = stamp > 0 ? Date(timeIntervalSince1970: Double(stamp)) : nil
    }

    var wakeTime: String? {
        guard let wake else { return nil }
        return wake.formatted(date: Calendar.current.isDateInToday(wake) ? .omitted : .abbreviated, time: .shortened)
    }

    var title: String { title(naming: nil) }

    func title(naming target: String?) -> String {
        let reason = target.map { "Waiting for “\($0)”" } ?? reason
        guard let time = wakeTime else { return reason }
        return timerOnly ? "Waiting until " + time : reason + " · until " + time
    }
}

/// Count down to the service deadline even after a hidden window or Mac sleep.
private struct HelixCountdown: View {
    let deadline: Date
    @Environment(\.helixWindowVisible) private var visible

    var body: some View {
        if visible {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                label(at: context.date)
            }
        } else {
            label(at: .now)
        }
    }

    private func label(at date: Date) -> some View {
        let remaining = max(0, Int(deadline.timeIntervalSince(date).rounded(.up)))
        return Text(verbatim: Self.duration(remaining)).monospacedDigit().fixedSize()
    }

    private static func duration(_ seconds: Int) -> String {
        let hours = seconds / 3600
        let minutes = seconds / 60 % 60
        let tail = seconds % 60
        if hours > 0 { return String(format: "%dh %02dm %02ds", hours, minutes, tail) }
        if minutes > 0 { return String(format: "%dm %02ds", minutes, tail) }
        return "\(tail)s"
    }
}

/// What the run is doing now. The header, the last line of the strand and the
/// line over the composer all read it, so they can never disagree.
@MainActor struct HelixRunStatus {
    let wait: HelixWait
    let progress: HelixRunProgress
    let state: HelixState
    /// A wait costs nothing unless agents work through it.
    let quiet: Bool

    init(_ run: HelixObject, in session: HelixSession) {
        wait = HelixWait(run)
        let agents = session.snapshot.rows("subagents").contains { $0.string("status") == "running" }
        quiet = ["waiting", "paused"].contains(run.string("status")) && !agents
        switch run.string("status") {
        case _ where !session.connected:
            (progress, state) = (.init(label: "Reconnecting"), .queue)
        case "paused":
            (progress, state) = (.init(label: "Paused"), .wait)
        case "waiting" where wait.forAnswer:
            (progress, state) = (.init(label: "Waiting for your answer"), .ask)
        case "waiting":
            (progress, state) = (.init(label: wait.title(naming: Self.awaited(run, in: session)), detail: wait.note), .wait)
        case "running" where Self.offline(run, in: session):
            (progress, state) = (.init(label: "Waiting for the connection"), .queue)
        case let status:
            progress = .live(run, history: session.events, background: HelixWorkingStatus.background(in: session))
            state = status == "running" ? .run : .queue
        }
    }

    /// The run lost ChatGPT and nothing has arrived since.
    private static func offline(_ run: HelixObject, in session: HelixSession) -> Bool {
        let last = session.events.last { $0.string("run") == run.recordID }
        return last?.object("data").string("phase") == "offline"
    }

    /// The agent or command a wait names, by its title.
    private static func awaited(_ run: HelixObject, in session: HelixSession) -> String? {
        let parts = run.string("wait_for").split(separator: ":", maxSplits: 1).map(String.init)
        guard parts.count == 2, let kind = ["child": HelixActivityItem.Kind.subagent, "job": .command][parts[0]],
              let row = session.snapshot.rows(kind.rawValue).first(where: { $0.recordID == parts[1] }) else { return nil }
        return HelixActivityItem(kind: kind, record: row, thread: run.string("thread")).title
    }
}

/// The line over the composer. It says who is working or what the run is
/// waiting for, and offers the one action that can change that.
@MainActor struct HelixWorkingStatus: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let run: HelixObject
    var compactWait = false
    @State private var details = false

    private var persistent: Bool { run.string("mode") == "persistent" }
    private var waiting: Bool { run.string("status") == "waiting" }
    private var paused: Bool { run.string("status") == "paused" }

    // The activity list includes queued jobs and agents waiting for an answer.
    // Only actually running work should turn a model or Ask wait into Working.
    static func background(in session: HelixSession) -> String {
        let agents = session.snapshot.rows("subagents").filter { $0.string("status") == "running" }
        let commands = session.snapshot.rows("background_commands").filter { $0.string("status") == "running" }
        if agents.count + commands.count == 1, let item = agents.first ?? commands.first {
            let title = item.object("event").object("data").string("title")
            if !title.isEmpty { return title }
        }
        var labels: [String] = []
        if !agents.isEmpty { labels.append(agents.count == 1 ? "1 agent" : "\(agents.count) agents") }
        if !commands.isEmpty { labels.append(commands.count == 1 ? "1 command" : "\(commands.count) commands") }
        return labels.joined(separator: " · ")
    }

    var body: some View {
        let status = HelixRunStatus(run, in: session)
        let busy = HelixActivityItem.items(.subagent, in: session).filter(\.running)
            + HelixActivityItem.items(.command, in: session).filter(\.running)
        if compactWait {
            waitButton(status, busy: busy)
        } else {
            statusLine(status, busy: busy)
        }
    }

    private func waitButton(_ status: HelixRunStatus, busy: [HelixActivityItem]) -> some View {
        let wait = status.wait
        let timed = wait.timerOnly || (wait.wake != nil && run.string("wait_for") == "any")
        return Button { details.toggle() } label: {
            HStack(spacing: 8) {
                Image(systemName: "infinity").foregroundStyle(Color.helixOutput)
                Text(timed ? "Sleeping" : wait.reason).lineLimit(1)
                if let deadline = wait.wake {
                    HelixCountdown(deadline: deadline).foregroundStyle(Color.helixOutput)
                }
            }
            .font(type.regular(13))
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 13).frame(height: 34)
            .background {
                let shape = RoundedRectangle(cornerRadius: 17, style: .circular)
                shape.fill(Color.helixSurface).overlay(shape.strokeBorder(Color.helixComposerLine))
            }
            .contentShape(Capsule())
        }
        .buttonStyle(HelixPressStyle())
        .help("Show wait details or wake Helix")
        .accessibilityHint("Show wait details or wake Helix")
        .popover(isPresented: $details, arrowEdge: .top) {
            summary(wait, progress: status.progress, busy: busy)
        }
        .accessibilityAction(named: "Wake") { session.wake(run) }
    }

    private func statusLine(_ status: HelixRunStatus, busy: [HelixActivityItem]) -> some View {
        HStack(spacing: 8) {
            Button { details.toggle() } label: {
                HStack(spacing: 9) {
                    HelixStrand(state: status.state)
                    HelixLiveLabel(progress: status.progress).helixLit(status.state == .run)
                    Group {
                        if status.quiet { Text("no model requests").lineLimit(1) }
                        else { HelixElapsed(started: run.number("started")) }
                    }
                    .font(type.regular(12)).foregroundStyle(Color.helixMuted)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(status.progress.detail.isEmpty ? "Show task status" : status.progress.detail)
            .popover(isPresented: $details, arrowEdge: .top) { summary(status.wait, progress: status.progress) }
            Spacer(minLength: 4).layoutPriority(-2)
            if !busy.isEmpty { chips(busy).layoutPriority(-1) }
            if session.connected && (paused || (waiting && status.wait.canWake)) {
                wakeButton
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .padding(.leading, 14).padding(.trailing, 6)
        .frame(height: 38)
    }

    private var wakeButton: some View {
        Button(paused ? "Resume" : "Wake") { session.wake(run) }
            .buttonStyle(HelixSoftButtonStyle(ink: .helixAccentText))
            .fixedSize()
            .disabled(session.working.contains("control-" + run.recordID))
            .help(paused ? "Resume this task" : "Continue now without stopping background work")
    }

    /// Every running agent and command has its own way in. Titles give way
    /// to the strands, and the strands to a count, as the room gets smaller.
    private func chips(_ items: [HelixActivityItem]) -> some View {
        ViewThatFits(in: .horizontal) {
            if items.count < 4 { HStack(spacing: 4) { ForEach(items) { HelixWorkChip(item: $0, titled: true, open: open) } } }
            if items.count < 7 { HStack(spacing: 2) { ForEach(items) { HelixWorkChip(item: $0, titled: false, open: open) } } }
            Button { session.showActivity() } label: {
                HStack(spacing: 6) {
                    HelixPips(hues: Array(items.prefix(3).map(\.hue)))
                    Text(String(items.count)).monospacedDigit()
                }
            }
            .buttonStyle(HelixSoftButtonStyle(ink: .helixOutput))
            .fixedSize()
            .help("Show activity")
            .accessibilityLabel("Show activity, \(items.count) running")
        }
    }

    private func open(_ item: HelixActivityItem) { session.showActivity(item) }

    private func summary(_ wait: HelixWait, progress: HelixRunProgress, busy: [HelixActivityItem] = []) -> some View {
        VStack(alignment: .leading, spacing: 11) {
            Text(verbatim: progress.label).font(type.heading(14))
            if !progress.detail.isEmpty && (!waiting || progress.detail != wait.note) {
                Text(verbatim: progress.detail).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if session.connected && waiting {
                if !wait.note.isEmpty {
                    Text(verbatim: wait.note).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
                if let date = wait.wake {
                    LabeledContent("Timer", value: date.formatted(date: .abbreviated, time: .standard))
                    Text("If your Mac is asleep, Helix continues when it’s available.")
                        .font(type.regular(12)).foregroundStyle(.secondary)
                }
                Group {
                    if wait.forAnswer {
                        Text("Reply in the question card. A separate message leaves the question open.")
                    } else if wait.canWake {
                        Text(wait.wake == nil ? "Wake or send a message to continue sooner. Running commands keep going."
                             : "Wake or send a message to end this timer and continue now. Running commands keep going.")
                    }
                }
                .font(type.regular(12)).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
            LabeledContent("Started", value: HelixFormat.date(run.number("started")))
            LabeledContent("Mode", value: persistent ? "Persistent" : "Local continuation")
            if compactWait {
                HStack {
                    if !busy.isEmpty { chips(busy) }
                    Spacer(minLength: 6)
                    wakeButton
                }
            }
        }
        .font(type.regular(13))
        .padding(16).frame(width: 326)
    }
}

private struct HelixWorkChip: View {
    @Environment(\.helixType) private var type
    let item: HelixActivityItem
    let titled: Bool
    let open: (HelixActivityItem) -> Void
    @State private var hover = false

    var body: some View {
        Button { open(item) } label: {
            HStack(spacing: 7) {
                HelixStrand(state: .run, hue: item.hue)
                if titled { Text(verbatim: item.title.count > 24 ? item.title.prefix(23) + "…" : item.title).fixedSize() }
            }
            .font(type.regular(12.5))
            .foregroundStyle(hover ? Color.helixConversation : .helixOutput)
            .padding(.leading, titled ? 8 : 6).padding(.trailing, titled ? 10 : 6)
            .frame(height: 26)
            .background(hover ? Color.helixPress : .clear, in: HelixShape(9, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .modifier(HelixEntrance(active: true))
        .help(item.title)
        .accessibilityLabel(item.title + ", working")
    }
}
