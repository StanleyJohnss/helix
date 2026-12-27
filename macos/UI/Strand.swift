import AppKit
import SwiftUI

/// Who is working. Astra uses the accent. Agents take their hues in start
/// order and keep them on every surface. Commands stay neutral.
enum HelixHue: Int {
    case azure, iris, rose, moss, mint, machine

    static func agent(_ place: Int) -> HelixHue { HelixHue(rawValue: max(0, place) % 4) ?? .azure }

    var color: Color {
        switch self {
        case .mint: .helixMint
        case .azure: .helixAzure
        case .iris: .helixIris
        case .rose: .helixRose
        case .moss: .helixMoss
        case .machine: .helixMachine
        }
    }
}

/// What state the work is in. Shape carries the state, so it survives
/// a color-blind reader, a grayscale screen and Reduce Motion.
enum HelixState {
    case think, run, wait, pause, done, fail, stop, interrupted, queue, ask

    init(_ status: String) {
        switch status {
        case "running": self = .run
        case "waiting": self = .wait
        case "paused": self = .pause
        case "completed": self = .done
        case "cancelled": self = .stop
        case "failed": self = .fail
        case "interrupted": self = .interrupted
        default: self = .queue
        }
    }

    var label: String {
        switch self {
        case .think: "Thinking"
        case .run: "Working"
        case .wait: "Waiting"
        case .pause: "Paused"
        case .interrupted: "Interrupted"
        case .done: "Done"
        case .fail: "Failed"
        case .stop: "Stopped"
        case .queue: "Queued"
        case .ask: "Needs an answer"
        }
    }

    var symbol: String {
        switch self {
        case .think: "ellipsis.bubble"
        case .run: "circle.dashed"
        case .wait: "moon.zzz"
        case .pause: "pause.fill"
        case .done: "checkmark"
        case .fail: "exclamationmark.triangle"
        case .stop: "stop.circle"
        case .interrupted: "slash.circle"
        case .queue: "ellipsis"
        case .ask: "circle.fill"
        }
    }
}

private struct HelixOnSelectionKey: EnvironmentKey {
    static let defaultValue: Color? = nil
}

extension EnvironmentValues {
    /// The ink for marks on a solid selected row, where hues would disappear.
    var helixOnSelection: Color? {
        get { self[HelixOnSelectionKey.self] }
        set { self[HelixOnSelectionKey.self] = newValue }
    }
}

/// The running ring and the static marks share an 18 × 12 layout slot.
struct HelixStrand: View {
    let state: HelixState
    var hue = HelixHue.mint
    var large = false
    var animateRunning = true
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.helixOnSelection) private var onSelection
    @Environment(\.helixLocalAccent) private var localAccent

    private var color: Color {
        if let onSelection { return onSelection }
        switch state {
        case .fail: return .helixBad
        case .ask, .interrupted: return .helixAmber
        case .think, .run, .done:
            return hue == .mint ? localAccent ?? hue.color : .helixOutput
        case .stop, .wait, .pause, .queue: return .helixMuted
        }
    }

    var body: some View {
        // The emblem identifies an agent. Only the overall activity ring turns.
        Group {
            if state == .run && hue == .mint && animateRunning && !reduceMotion {
                HelixVisibleMotion { visible in
                    HelixTurning(tone: color, moving: visible)
                }
            } else {
                Image(systemName: state.symbol)
                    .font(.system(size: state == .ask ? 6 : 12, weight: .medium))
                    .foregroundStyle(color)
                    .shadow(color: HelixStyle.current.glow ? color : .clear, radius: 2)
            }
        }
        .frame(width: 18, height: 12)
        .scaleEffect(large ? 2 : 1)
        .frame(width: large ? 36 : 18, height: large ? 24 : 12)
        .accessibilityHidden(true)
    }
}

private struct HelixTurning: NSViewRepresentable {
    let tone: Color
    let moving: Bool

    func makeNSView(context: Context) -> StrandView { StrandView() }
    func updateNSView(_ view: StrandView, context: Context) { view.configure(tone: tone, moving: moving) }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: StrandView, context: Context) -> CGSize? {
        nsView.intrinsicContentSize
    }

    final class StrandView: NSView {
        private let track = CAShapeLayer()
        private let arc = CAShapeLayer()
        private var tone: Color?
        private let style = HelixStyle.current
        private var moving = false

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            clipsToBounds = false
            let ring = CGRect(origin: .zero, size: intrinsicContentSize)
            let path = CGPath(ellipseIn: ring.insetBy(dx: 1.2, dy: 1.2), transform: nil)
            for shape in [track, arc] {
                shape.frame = ring
                shape.path = path
                shape.fillColor = nil
                shape.lineWidth = min(2, max(1.4, style.strand))
                layer?.addSublayer(shape)
            }
            arc.strokeStart = 0
            arc.strokeEnd = 0.31
            arc.lineCap = .round
            if style.glow {
                arc.shadowOpacity = 0.8
                arc.shadowRadius = 2
                arc.shadowOffset = .zero
            }
        }

        required init?(coder: NSCoder) { nil }

        override var intrinsicContentSize: NSSize { NSSize(width: 13, height: 13) }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            animate()
            viewDidChangeBackingProperties()
        }

        override func viewDidChangeBackingProperties() {
            super.viewDidChangeBackingProperties()
            let scale = window?.backingScaleFactor ?? 2
            for shape in [track, arc] { shape.contentsScale = scale }
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            paint()
        }

        func configure(tone: Color, moving: Bool) {
            guard tone != self.tone || moving != self.moving else { return }
            self.tone = tone
            self.moving = moving
            paint()
            animate()
        }

        private func paint() {
            guard let tone else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            track.opacity = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast ? 0.30 : 0.18
            let dash = style.strandDash
            arc.lineDashPattern = dash.isEmpty ? nil : dash.map { NSNumber(value: $0) }
            effectiveAppearance.performAsCurrentDrawingAppearance {
                let color = NSColor(tone).cgColor
                track.strokeColor = color
                arc.strokeColor = color
                arc.shadowColor = color
            }
            CATransaction.commit()
        }

        private func animate() {
            guard moving, window != nil else {
                arc.removeAnimation(forKey: "turn")
                return
            }
            guard arc.animation(forKey: "turn") == nil else { return }
            let turn = CABasicAnimation(keyPath: "transform.rotation.z")
            turn.fromValue = 0
            turn.toValue = -2 * Double.pi
            turn.duration = max(0.85, style.turn)
            turn.timingFunction = CAMediaTimingFunction(name: .linear)
            turn.repeatCount = .infinity
            arc.add(turn, forKey: "turn")
        }
    }
}

/// Small dots for the agents at work in a chat that isn't open.
struct HelixPips: View {
    let hues: [HelixHue]
    @Environment(\.helixOnSelection) private var onSelection

    var body: some View {
        HStack(spacing: 3) {
            ForEach(Array(hues.prefix(5).enumerated()), id: \.offset) { item in
                Circle().fill(onSelection ?? item.element.color).frame(width: 5, height: 5)
            }
        }
        .accessibilityHidden(true)
    }
}

/// The coil in one color, for the sidebar and other small places.
struct HelixCoil: Shape {
    var turns = 1.74
    var width: CGFloat = 7.5
    var gap: CGFloat = 3

    /// Samples left out of the clearance beside each joint, where a front turn
    /// runs into the back one. Cutting there would leave a notch in the bend.
    var joint = 14

    private static let standard = HelixCoil().outline()

    private func outline() -> Path {
        var runs: [(points: [CGPoint], front: Bool)] = []
        for step in 0...192 {
            let u = Double(step) / 192
            let angle = u * turns * 2 * .pi + .pi * 0.98
            let x = 23 * cos(angle), y = -33 * (0.5 - u) + 11.5 * sin(angle)
            let point = CGPoint(x: 32 + x * 0.97 - y * 0.2, y: 32 + x * 0.2 + y * 0.97)
            let front = sin(angle) > 0
            if runs.last?.front != front {
                // Neighboring runs share a point, so the bend stays whole.
                runs.append((runs.last.map { [$0.points[$0.points.count - 1]] } ?? [], front))
            }
            runs[runs.count - 1].points.append(point)
        }
        // The back turns pass behind the front ones with a clear gap.
        let round = StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round)
        let cut = StrokeStyle(lineWidth: width + 2 * gap, lineCap: .butt, lineJoin: .round)
        var mark = Path()
        for (index, run) in runs.enumerated() {
            var line = Path()
            line.addLines(run.points)
            var turn = line.strokedPath(round)
            // A front turn also yields to the one above it, where their ends come close.
            for (other, front) in runs.enumerated() where front.front && (!run.front || other < index) {
                let points = Array(front.points.dropFirst(other == index + 1 ? joint : 0)
                    .dropLast(other == index - 1 ? joint : 0))
                guard points.count > 1 else { continue }
                var over = Path()
                over.addLines(points)
                turn = turn.subtracting(over.strokedPath(cut))
            }
            mark = mark.union(turn)
        }
        return mark
    }

    func path(in rect: CGRect) -> Path {
        let mark = turns == 1.74 && width == 7.5 && gap == 3 && joint == 14 ? Self.standard : outline()
        let side = min(rect.width, rect.height)
        return mark.applying(CGAffineTransform(translationX: rect.midX - side / 2, y: rect.midY - side / 2)
            .scaledBy(x: side / 64, y: side / 64))
    }
}
