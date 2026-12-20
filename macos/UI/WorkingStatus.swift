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

@MainActor struct HelixWorkingStatus: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let run: HelixObject
    let compact: Bool
    @State private var details = false
    @State private var hover = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var persistent: Bool { run.string("mode") == "persistent" }
    private var waiting: Bool { run.string("status") == "waiting" }
    private var paused: Bool { run.string("status") == "paused" }

    static func isPresented(for run: HelixObject) -> Bool {
        run.string("mode") == "persistent" || ["waiting", "paused"].contains(run.string("status"))
    }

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

    private func status(_ wait: HelixWait) -> (progress: HelixRunProgress, active: Bool)? {
        if !session.connected { return (.init(label: "Reconnecting"), false) }
        if paused { return (.init(label: "Paused"), false) }
        let work = Self.background(in: session)
        if waiting && (work.isEmpty || wait.timerOnly || run.string("stage") == "wait_interface") {
            if wait.forAnswer && wait.wake == nil && !session.pendingQuestions.isEmpty { return nil }
            return (.init(label: wait.title, detail: wait.note), false)
        }
        return (.live(run, history: session.snapshot.rows("events"), background: work), true)
    }

    var body: some View {
        let wait = HelixWait(run)
        if let status = status(wait) {
            pill(wait, progress: status.progress, active: status.active)
        }
    }

    private func pill(_ wait: HelixWait, progress: HelixRunProgress, active: Bool) -> some View {
        let canWake = session.connected && (paused || (waiting && wait.canWake))
        return HStack(spacing: 0) {
            Button { details.toggle() } label: {
                HStack(spacing: 7) {
                    if persistent {
                        InfinityLoop(animated: session.connected && !paused && !reduceMotion, waiting: waiting)
                            .frame(width: 17, height: 12)
                            .accessibilityHidden(true)
                    } else {
                        Image(systemName: paused ? "pause.circle" : "clock").foregroundStyle(Color.helixOutput)
                    }
                    HelixLiveLabel(progress: progress, active: active)
                        .monospacedDigit()
                    if active, let time = wait.wakeTime {
                        Text(verbatim: "· until " + time).fixedSize().foregroundStyle(Color.helixOutput)
                    } else if active || (session.connected && waiting && wait.wake == nil && progress.detail.isEmpty) {
                        Text("·").accessibilityHidden(true).foregroundStyle(Color.helixControl)
                        HelixElapsed(started: run.number("started"))
                            .foregroundStyle(Color.helixOutput)
                    }
                }
                .padding(.leading, 13).padding(.trailing, canWake ? 10 : 13)
                .frame(height: compact ? 29 : 34)
                .contentShape(Capsule(style: .circular))
            }
            .buttonStyle(.plain)
            .help(progress.detail.isEmpty ? "Show task status" : progress.detail)
            .popover(isPresented: $details, arrowEdge: .top) { summary(wait, progress: progress) }
            if canWake {
                Divider().frame(height: 14)
                Button {
                    session.wake(run)
                } label: {
                    Text("Wake")
                        .font(type.medium(13))
                        .foregroundStyle(Color.helixPersistent)
                        .padding(.leading, 10).padding(.trailing, 13)
                        .frame(height: compact ? 29 : 34)
                        .contentShape(Rectangle())
                }
                .fixedSize()
                .buttonStyle(.plain)
                .disabled(session.working.contains("control-" + run.recordID))
                .help(paused ? "Resume this task" : "Continue now without stopping background work")
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .background {
            Capsule(style: .circular).fill(Color.helixSurface)
            if hover || details {
                Capsule(style: .circular).fill(Color.helixTint)
            }
        }
        .overlay(Capsule(style: .circular).strokeBorder(Color.helixComposerLine).allowsHitTesting(false))
        .onHover { hover = $0 }
        .onChange(of: details) { _, open in if !open { hover = false } }
        .onDisappear { hover = false }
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

/// Move a short highlight along a fixed figure eight on the compositor.
/// Neither a SwiftUI animation clock nor the conversation needs per-frame work.
private struct InfinityLoop: NSViewRepresentable {
    let animated: Bool
    let waiting: Bool
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    func makeNSView(context: Context) -> LoopView { LoopView() }
    func updateNSView(_ view: LoopView, context: Context) {
        view.configure(animated: animated, waiting: waiting, dark: scheme == .dark, highContrast: contrast == .increased)
    }

    final class LoopView: NSView {
        private let base = CAShapeLayer()
        private let highlight = CAShapeLayer()
        private var duration: Double = 0

        override init(frame frameRect: NSRect) {
            super.init(frame: frameRect)
            wantsLayer = true
            let path = CGMutablePath()
            let center = CGPoint(x: 8.5, y: 6)
            path.move(to: center)
            for direction: CGFloat in [1, -1] {
                path.addCurve(to: .init(x: 8.5 + 7 * direction, y: 6),
                              control1: .init(x: 8.5 + 3.2 * direction, y: 6 + 3.8 * direction),
                              control2: .init(x: 8.5 + 7 * direction, y: 6 + 3.8 * direction))
                path.addCurve(to: center,
                              control1: .init(x: 8.5 + 7 * direction, y: 6 - 3.8 * direction),
                              control2: .init(x: 8.5 + 3.2 * direction, y: 6 - 3.8 * direction))
            }
            path.closeSubpath()
            for stroke in [base, highlight] {
                stroke.path = path
                stroke.fillColor = nil
                stroke.lineWidth = 1.55
                stroke.lineCap = .round
                stroke.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
                layer?.addSublayer(stroke)
            }
            highlight.lineDashPattern = [10, 26]
        }

        required init?(coder: NSCoder) { nil }

        override func viewDidChangeBackingProperties() {
            super.viewDidChangeBackingProperties()
            let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
            layer?.contentsScale = scale
            base.contentsScale = scale
            highlight.contentsScale = scale
        }

        func configure(animated: Bool, waiting: Bool, dark: Bool, highContrast: Bool) {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            defer { CATransaction.commit() }
            let ink = dark ? NSColor(srgbRed: 0.91, green: 0.79, blue: 0.97, alpha: 1)
                           : NSColor(srgbRed: 0.46, green: 0.20, blue: 0.57, alpha: 1)
            base.strokeColor = ink.withAlphaComponent(highContrast || !animated ? 1 : 0.51).cgColor
            highlight.strokeColor = ink.cgColor
            let speed = animated ? (waiting ? 3.6 : 1.85) : 0
            guard speed != duration else { return }
            duration = speed
            highlight.removeAnimation(forKey: "flow")
            guard animated else { return }
            let flow = CABasicAnimation(keyPath: "lineDashPhase")
            flow.fromValue = 0
            flow.toValue = -36
            flow.repeatCount = .infinity
            flow.duration = speed
            highlight.add(flow, forKey: "flow")
        }
    }
}
