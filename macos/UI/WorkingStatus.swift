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

    var title: String {
        guard let time = wakeTime else { return reason }
        return timerOnly ? "Resumes at " + time : reason + " · until " + time
    }
}

/// The line over the composer. It says who is working or what the run is
/// waiting for, and offers the one action that can change that.
@MainActor struct HelixWorkingStatus: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let run: HelixObject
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

    private func status(_ wait: HelixWait) -> (progress: HelixRunProgress, state: HelixState) {
        if !session.connected { return (.init(label: "Reconnecting"), .queue) }
        if paused { return (.init(label: "Paused"), .wait) }
        if waiting {
            if wait.forAnswer { return (.init(label: "Waiting for your answer"), .ask) }
            return (.init(label: wait.title, detail: wait.note), .wait)
        }
        let progress = HelixRunProgress.live(run, history: session.snapshot.rows("events"),
                                             background: Self.background(in: session))
        return (progress, run.string("status") == "ready" ? .queue : .run)
    }

    var body: some View {
        let wait = HelixWait(run)
        let (progress, state) = status(wait)
        let agents = HelixActivityItem.items(.subagent, in: session).filter(\.running)
        let commands = HelixActivityItem.items(.command, in: session).filter(\.running).count
        HStack(spacing: 8) {
            Button { details.toggle() } label: {
                HStack(spacing: 9) {
                    HelixStrand(state: state)
                    HelixLiveLabel(progress: progress)
                    Group {
                        // A wait costs nothing unless agents work through it.
                        if waiting || paused {
                            if agents.isEmpty { Text("no model requests").lineLimit(1) }
                        } else { HelixElapsed(started: run.number("started")) }
                    }
                    .font(type.regular(12)).foregroundStyle(Color.helixMuted)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(progress.detail.isEmpty ? "Show task status" : progress.detail)
            .popover(isPresented: $details, arrowEdge: .top) { summary(wait, progress: progress) }
            Spacer(minLength: 4)
            if !agents.isEmpty {
                chip(agents.count == 1 ? "1 agent" : "\(agents.count) agents") { HelixPips(hues: agents.map(\.hue)) }
            }
            if commands > 0 {
                chip(commands == 1 ? "1 command" : "\(commands) commands") { HelixPips(hues: [.machine]) }
            }
            if session.connected && (paused || (waiting && wait.canWake)) {
                Button(paused ? "Resume" : "Wake") { session.wake(run) }
                    .buttonStyle(HelixSoftButtonStyle(ink: .helixAccentText))
                    .fixedSize()
                    .disabled(session.working.contains("control-" + run.recordID))
                    .help(paused ? "Resume this task" : "Continue now without stopping background work")
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .padding(.leading, 14).padding(.trailing, 6)
        .frame(height: 36)
    }

    private func chip<Mark: View>(_ label: String, @ViewBuilder mark: () -> Mark) -> some View {
        Button { session.showActivity() } label: {
            HStack(spacing: 6) { mark(); Text(label).monospacedDigit() }
        }
        .buttonStyle(HelixSoftButtonStyle(ink: .helixOutput))
        .fixedSize()
        .help("Show activity")
    }

    private func summary(_ wait: HelixWait, progress: HelixRunProgress) -> some View {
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
        }
        .font(type.regular(13))
        .padding(16).frame(width: 326)
    }
}
