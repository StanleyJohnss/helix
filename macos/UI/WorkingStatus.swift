import AppKit
import SwiftUI

/// A service wait can end on either the selected event or its deadline.
struct HelixWait {
    let reason: String
    let note: String
    let wake: Date?
    let timerOnly: Bool

    init(_ data: HelixObject) {
        let condition = data.string("wait_for").split(separator: ":").first
        timerOnly = condition == "timer"
        switch condition {
        case "job":
            reason = data.string("stage") == "wait_file" ? "Waiting for a file" : "Waiting for a command"
        case "child": reason = "Waiting for an agent"
        case "interface": reason = "Waiting for Helix"
        case "answer", "question": reason = "Waiting for an answer"
        default: reason = data.string("stage") == "wait_answer" ? "Waiting for an answer" : "Waiting"
        }
        note = data.string("wait_note")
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
    let run: HelixObject
    let connected: Bool
    let compact: Bool
    @State private var details = false
    @State private var hover = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var persistent: Bool { run.string("mode") == "persistent" }
    private var waiting: Bool { run.string("status") == "waiting" }
    private var paused: Bool { run.string("status") == "paused" }
    private var title: String {
        if !connected { return "Reconnecting" }
        if paused { return "Paused" }
        if waiting { return HelixWait(run).title }
        return run.string("status") == "ready" ? "Queued" : "Working"
    }

    var body: some View {
        let wait = HelixWait(run)
        Button { details.toggle() } label: {
            HStack(spacing: 7) {
                if persistent {
                    InfinityLoop(animated: connected && !paused && !reduceMotion, waiting: waiting)
                        .frame(width: 17, height: 12)
                        .accessibilityHidden(true)
                } else {
                    Image(systemName: "clock").foregroundStyle(Color.helixOutput)
                }
                Text(verbatim: title).lineLimit(1).layoutPriority(1)
                if connected && !paused && (!waiting || wait.wake == nil) {
                    HelixElapsed(started: run.number("started"))
                        .foregroundStyle(Color.helixOutput)
                }
            }
            .font(.system(size: 13, design: .monospaced))
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 13)
            .frame(height: compact ? 29 : 34)
            .background(hover || details ? Color.helixComposer : Color.helixSurface, in: Capsule(style: .circular))
            .overlay(Capsule(style: .circular).strokeBorder(Color.helixComposerLine))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help("Show task status")
        .popover(isPresented: $details, arrowEdge: .top) {
            VStack(alignment: .leading, spacing: 11) {
                Text(title).font(.headline)
                if connected && waiting {
                    if !wait.note.isEmpty {
                        Text(verbatim: wait.note).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    if let date = wait.wake {
                        LabeledContent("Timer", value: date.formatted(date: .abbreviated, time: .standard))
                        Text("If your Mac is asleep, Helix continues when it’s available.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Group {
                        if run.string("stage") == "wait_answer" {
                            Text("Reply in the question card. A separate message leaves the question open.")
                        } else {
                            Text("Send a message to continue sooner. Running commands keep going.")
                        }
                    }
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                LabeledContent("Started", value: HelixFormat.date(run.number("started")))
                LabeledContent("Mode", value: persistent ? "Persistent" : "Local continuation")
            }
            .padding(16).frame(width: 326)
        }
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
