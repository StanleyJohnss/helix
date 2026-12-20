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

    var title: String {
        guard let wake else { return reason }
        let time = wake.formatted(date: Calendar.current.isDateInToday(wake) ? .omitted : .abbreviated, time: .shortened)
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

    // A question can be open while the parent or a sibling keeps working.
    // Count only independent work, not an agent waiting for this same reply.
    private var background: String {
        let questions = Set(session.pendingQuestions.map { $0.string("run") })
        let agents = HelixActivityItem.items(.subagent, in: session).filter {
            $0.active && $0.status != "paused" && !($0.status == "waiting" && questions.contains($0.record.recordID))
        }.count
        let commands = HelixActivityItem.items(.command, in: session).filter(\.active).count
        var labels: [String] = []
        if agents > 0 { labels.append(agents == 1 ? "1 agent" : "\(agents) agents") }
        if commands > 0 { labels.append(commands == 1 ? "1 command" : "\(commands) commands") }
        return labels.joined(separator: " · ")
    }

    private func title(_ wait: HelixWait, work: String) -> String {
        if !session.connected { return "Reconnecting" }
        if paused { return "Paused" }
        if waiting { return work.isEmpty ? wait.title : work }
        return run.string("status") == "ready" ? "Queued" : "Working"
    }

    var body: some View {
        let wait = HelixWait(run)
        let answerOnly = waiting && wait.forAnswer && wait.wake == nil && !session.pendingQuestions.isEmpty
        let work = answerOnly ? background : ""
        if !session.connected || !answerOnly || !work.isEmpty {
            pill(wait, title: title(wait, work: work))
        }
    }

    private func pill(_ wait: HelixWait, title: String) -> some View {
        let canWake = session.connected && (paused || (waiting && wait.canWake))
        let detail = session.connected && waiting && !wait.forAnswer ? wait.note : ""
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
                    Text(verbatim: title).lineLimit(1).layoutPriority(1).monospacedDigit()
                    if !detail.isEmpty {
                        Text(verbatim: "· " + detail)
                            .foregroundStyle(Color.helixOutput)
                            .lineLimit(1)
                    } else if session.connected && !paused && (!waiting || wait.wake == nil) {
                        HelixElapsed(started: run.number("started"))
                            .foregroundStyle(Color.helixOutput)
                    }
                }
                .padding(.leading, 13).padding(.trailing, canWake ? 10 : 13)
                .frame(height: compact ? 29 : 34)
                .contentShape(Capsule(style: .circular))
            }
            .buttonStyle(.plain)
            .help(detail.isEmpty ? "Show task status" : detail)
            .popover(isPresented: $details, arrowEdge: .top) { summary(wait, title: title) }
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
        .background(hover || details ? Color.helixComposer : Color.helixSurface, in: Capsule(style: .circular))
        .overlay(Capsule(style: .circular).strokeBorder(Color.helixComposerLine).allowsHitTesting(false))
        .onHover { hover = $0 }
    }

    private func summary(_ wait: HelixWait, title: String) -> some View {
        VStack(alignment: .leading, spacing: 11) {
            Text(title).font(type.heading(14))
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
                layer?.addSublayer(stroke)
            }
            highlight.lineDashPattern = [10, 26]
        }

        required init?(coder: NSCoder) { nil }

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
