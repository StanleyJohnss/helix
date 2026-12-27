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

/// Keep the status in one slot as a task changes stage.
struct HelixStrand: View {
    let state: HelixState
    var large = false
    var animateRunning = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.helixOnSelection) private var onSelection

    private var color: Color {
        if let onSelection { return onSelection }
        switch state {
        case .fail: return .helixBad
        case .ask, .interrupted: return .helixAmber
        case .done: return HelixAccent.Preset.green.color
        case .think, .run, .stop, .wait, .pause, .queue: return .helixMuted
        }
    }

    @ViewBuilder private var mark: some View {
        switch state {
        case .think: HelixCoil().fill().frame(width: 17, height: 17)
        case .run:
            if let cube = HelixStatusFrames.cube.still {
                Image(decorative: cube, scale: HelixStatusAnimation.scale).renderingMode(.template)
            } else {
                Image(systemName: "cube")
            }
        case .wait: Image(systemName: "moon.zzz")
        case .pause: Image(systemName: "pause.fill")
        case .done: Image(systemName: "flag.checkered")
        case .fail: Image(systemName: "exclamationmark.triangle")
        case .stop: Image(systemName: "stop.circle")
        case .interrupted: Image(systemName: "slash.circle")
        case .queue: Image(systemName: "ellipsis")
        case .ask: Image(systemName: "circle.fill")
        }
    }

    var body: some View {
        Group {
            if animateRunning && !reduceMotion && (state == .think || state == .run) {
                HelixVisibleMotion { visible in
                    HelixTurning(frames: state == .think ? .coil : .cube, tone: color, moving: visible)
                }
            } else {
                mark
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
    let frames: HelixStatusFrames
    let tone: Color
    let moving: Bool

    func makeNSView(context: Context) -> StrandView { StrandView() }
    func updateNSView(_ view: StrandView, context: Context) { view.configure(frames: frames, tone: tone, moving: moving) }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: StrandView, context: Context) -> CGSize? {
        nsView.intrinsicContentSize
    }

    final class StrandView: NSView {
        private let ink = CALayer()
        private let stencil = CALayer()
        private var frames: HelixStatusFrames?
        private var tone: Color?
        private var moving = false
        private var loading: Task<Void, Never>?

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            clipsToBounds = false
            ink.frame = CGRect(origin: .zero, size: intrinsicContentSize)
            stencil.frame = ink.bounds
            ink.mask = stencil
            layer?.addSublayer(ink)
            if HelixStyle.current.glow {
                layer?.shadowOpacity = 0.8
                layer?.shadowRadius = 2
                layer?.shadowOffset = .zero
            }
        }

        required init?(coder: NSCoder) { nil }

        override var intrinsicContentSize: NSSize {
            NSSize(width: HelixStatusAnimation.side, height: HelixStatusAnimation.side)
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            animate()
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            paint()
        }

        func configure(frames: HelixStatusFrames, tone: Color, moving: Bool) {
            if self.tone != tone {
                self.tone = tone
                paint()
            }
            guard self.frames !== frames || self.moving != moving else { return }
            self.frames = frames
            self.moving = moving
            animate()
        }

        private func paint() {
            guard let tone else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            effectiveAppearance.performAsCurrentDrawingAppearance {
                let color = NSColor(tone).cgColor
                ink.backgroundColor = color
                layer?.shadowColor = color
            }
            CATransaction.commit()
        }

        private func animate() {
            loading?.cancel()
            stencil.removeAnimation(forKey: "turn")
            guard let frames else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            stencil.contents = frames.still
            CATransaction.commit()
            guard moving, window != nil else { return }
            loading = Task { [weak self] in
                let images = await frames.loop.value
                guard !Task.isCancelled, let self, !images.isEmpty else { return }
                let turn = CAKeyframeAnimation(keyPath: "contents")
                turn.values = images
                turn.calculationMode = .discrete
                turn.duration = max(0.85, HelixStyle.current.turn)
                turn.repeatCount = .infinity
                stencil.add(turn, forKey: "turn")
            }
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
