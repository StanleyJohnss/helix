import AppKit
import SwiftUI

/// One run over time. Astra is the braid at the top, agents branch from it
/// and merge back, commands are straight. A flat stretch means the model
/// was waiting and made no requests.
@MainActor struct HelixRunMap: View {
    struct Lane: Equatable {
        let id: String
        let hue: HelixHue
        let from: Double
        let to: Double?
        let state: HelixState
        let command: Bool
        var row = 0
        /// The row of the agent this work branches from, or nil for Astra.
        var parent: Int?
    }

    struct Model: Equatable {
        let start: Double
        let end: Double?
        let state: HelixState
        let waits: [ClosedRange<Double>]
        let openWait: Double?
        let lanes: [Lane]
        let rows: Int
    }

    static let root = "root"
    let model: Model
    /// The strand under the pointer here or in the rows below.
    var hot: Binding<String?> = .constant(nil)
    var pick: (String) -> Void = { _ in }
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var enabled

    /// Nil when the chat has no run, or when its work never left the main strand.
    init?(session: HelixSession, run: HelixObject, family: [HelixObject], items: [HelixActivityItem],
          hot: Binding<String?>, pick: @escaping (String) -> Void) {
        let id = run.recordID
        let members = Set(family.map(\.recordID))
        let items = items.filter { members.contains($0.run) && $0.record.number("started") >= run.number("started") }
            .sorted { $0.record.number("started") < $1.record.number("started") }
        guard !items.isEmpty else { return nil }
        let end = run.isActive ? nil : Double(run.number("ended"))
        let state = HelixState(run.string("status"))

        var waits: [ClosedRange<Double>] = []
        var open: Double?
        for event in session.events where event.string("run") == id {
            let at = Double(event.number("at"))
            if event.object("data").string("phase") == "waiting" {
                open = open ?? at
            } else if let from = open {
                waits.append(from...max(from, at))
                open = nil
            }
        }
        // Only a run that is waiting now can have an open wait.
        if state != .wait, let from = open {
            waits.append(from...max(from, end ?? from))
            open = nil
        }

        var free: [Double] = [], placed: [Lane] = [], rows: [String: Int] = [:]
        for item in items {
            let from = Double(item.record.number("started"))
            let to = item.active ? nil : Double(max(item.record.number("ended"), item.record.number("started")))
            let row = free.firstIndex { $0 <= from } ?? free.count
            if row == free.count { free.append(0) }
            free[row] = to ?? .infinity
            let command = item.kind == .command
            let owner = command ? item.run : item.record.string("parent")
            placed.append(Lane(id: item.id, hue: item.hue, from: from, to: to, state: item.glyph,
                               command: command, row: row, parent: rows[owner]))
            if !command { rows[item.id] = row }
        }
        model = Model(start: Double(run.number("started")), end: end, state: state, waits: waits,
                      openWait: open, lanes: placed, rows: free.count)
        self.hot = hot
        self.pick = pick
    }

    var body: some View {
        HelixVisibleMotion { visible in
            if visible && enabled && model.end == nil {
                // A fixed start and whole seconds keep other updates from redrawing it.
                TimelineView(.periodic(from: Date(timeIntervalSince1970: model.start), by: 1)) { frame in
                    chart(at: frame.date.timeIntervalSince1970.rounded(.down), moving: !reduceMotion)
                }
            } else {
                chart(at: model.end ?? Date.now.timeIntervalSince1970.rounded(.down), moving: false)
            }
        }
        .frame(height: 24 + CGFloat(model.rows) * 17 + 20)
        .accessibilityElement()
        .accessibilityLabel("Run timeline")
        .accessibilityValue("\(model.lanes.count) agents and commands")
    }

    private func chart(at now: Double, moving: Bool) -> some View {
        ZStack {
            Canvas { context, size in axis(context, size, now: now) }
            HelixBraid(model: model, now: now, hot: hot, enabled: enabled, moving: moving,
                       reduceMotion: reduceMotion, pick: pick)
        }
    }

    private static let scales: [Double] = [20, 30, 45, 60, 90, 120, 180, 300, 450, 600, 900, 1200, 1800, 2700, 3600,
                                           5400, 7200, 10800, 14400, 21600, 32400, 43200, 64800, 86400]

    /// A live run keeps one scale until it runs out of room, so finished work
    /// stays in place and only the head advances. Stretching the map to the
    /// edge every second would make all of it drift.
    static func span(_ elapsed: Double, live: Bool) -> Double {
        guard live else { return max(1, elapsed) }
        if let scale = scales.first(where: { $0 >= elapsed }) { return scale }
        return (elapsed / 43200).rounded(.up) * 43200
    }

    private func axis(_ context: GraphicsContext, _ size: CGSize, now: Double) {
        let live = model.end == nil, elapsed = max(0, now - model.start)
        let span = Self.span(elapsed, live: live)
        let step = [60.0, 120, 300, 600, 1800, 3600, 7200, 21600, 86400].first { span / $0 <= 5 } ?? 604800
        var ticks: [(at: Double, label: String)] = [
            (0, Date(timeIntervalSince1970: model.start).formatted(date: .omitted, time: .shortened))
        ]
        // Leave room for the first and last labels.
        for at in stride(from: step, to: span, by: step) where at / span > 0.2 && at / span < 0.82 {
            ticks.append((at, at < 3600 ? "\(Int(at / 60))m" : (at / 3600).formatted() + "h"))
        }
        // The head carries its own mark. Its label appears once it clears the start time.
        if live { ticks.removeAll { $0.at > 0 && abs($0.at - elapsed) / span < 0.13 } }
        let ending = !live || elapsed / span > 0.24
        if ending { ticks.append((live ? elapsed : span, live ? "now" : HelixFormat.elapsed(Int64(span)))) }
        for (index, tick) in ticks.enumerated() {
            let x = HelixBraidView.left + tick.at / span * (size.width - HelixBraidView.left - HelixBraidView.right)
            let last = ending && index == ticks.count - 1
            if !last || !live {
                context.fill(Path(CGRect(x: x, y: 2, width: 1, height: size.height - 20)), with: .color(.helixLine))
            }
            let edge = last && x > size.width - 24
            context.draw(Text(tick.label).font(.system(size: 10.5).monospacedDigit()).foregroundColor(.helixMuted),
                         at: CGPoint(x: edge ? size.width - 1 : x, y: size.height - 8),
                         anchor: edge ? .trailing : index == 0 ? .leading : .center)
        }
    }
}

private struct HelixBraid: NSViewRepresentable {
    let model: HelixRunMap.Model
    let now: Double
    let hot: Binding<String?>
    let enabled: Bool
    let moving: Bool
    let reduceMotion: Bool
    let pick: (String) -> Void

    func makeNSView(context: Context) -> HelixBraidView { HelixBraidView() }
    func updateNSView(_ view: HelixBraidView, context: Context) {
        view.hover = { hot.wrappedValue = $0 }
        view.pick = pick
        // Behind a detail page the map stands still after one last update.
        guard enabled || view.enabled else { return }
        view.enabled = enabled
        view.configure(model: model, now: now, moving: moving, animated: !reduceMotion)
        view.focus(hot.wrappedValue, animated: !reduceMotion)
    }
}

/// Paths are rebuilt when time or the run moves on, at most once a second.
/// Everything that loops in between runs on the compositor.
private final class HelixBraidView: NSView {
    static let left: CGFloat = 3, right: CGFloat = 12
    private static let rootY: CGFloat = 12
    private static let turn: CFTimeInterval = 1.5

    var hover: (String?) -> Void = { _ in }
    var pick: (String) -> Void = { _ in }
    var enabled = true
    private var model: HelixRunMap.Model?
    private var now = 0.0
    private var moving = false
    private var hot: String?
    private var built = CGSize.zero
    private var strands: [(id: String, layer: CALayer, hit: CGPath)] = []
    /// A shared start keeps the phase steady across rebuilds.
    private let origin = CACurrentMediaTime()

    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
    }

    required init?(coder: NSCoder) { nil }

    func configure(model: HelixRunMap.Model, now: Double, moving: Bool, animated: Bool) {
        guard model != self.model || now != self.now || moving != self.moving else { return }
        if animated, let last = self.model, last.start == model.start,
           HelixRunMap.span(self.now - last.start, live: last.end == nil) != HelixRunMap.span(now - model.start, live: model.end == nil) {
            let fade = CATransition()
            fade.duration = 0.35
            layer?.add(fade, forKey: "scale")
        }
        self.model = model
        self.now = now
        self.moving = moving
        build()
    }

    func focus(_ id: String?, animated: Bool) {
        let known = strands.contains { $0.id == id } ? id : nil
        guard known != hot else { return }
        hot = known
        CATransaction.begin()
        if animated { CATransaction.setAnimationDuration(0.16) } else { CATransaction.setDisableActions(true) }
        for strand in strands { strand.layer.opacity = known == nil || strand.id == known ? 1 : 0.22 }
        CATransaction.commit()
    }

    override func layout() {
        super.layout()
        if bounds.size != built { build() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        build()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        build()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        build()
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                       owner: self))
    }

    private func strand(at event: NSEvent) -> String? {
        let point = convert(event.locationInWindow, from: nil)
        return strands.reversed().first { $0.hit.contains(point) }?.id
    }

    override func mouseMoved(with event: NSEvent) {
        guard enabled else { return }
        let id = strand(at: event)
        if let id, id != HelixRunMap.root { NSCursor.pointingHand.set() } else { NSCursor.arrow.set() }
        if id != hot { hover(id) }
    }

    override func mouseExited(with event: NSEvent) {
        guard enabled else { return }
        NSCursor.arrow.set()
        hover(nil)
    }

    override func mouseDown(with event: NSEvent) {
        if let id = strand(at: event), id != HelixRunMap.root { pick(id) }
    }

    private func build() {
        built = bounds.size
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        strands.forEach { $0.layer.removeFromSuperlayer() }
        strands = []
        guard window != nil, let model, bounds.width > Self.left + Self.right else { return }
        effectiveAppearance.performAsCurrentDrawingAppearance { draw(model) }
    }

    private func draw(_ model: HelixRunMap.Model) {
        let span = HelixRunMap.span(now - model.start, live: model.end == nil)
        let width = bounds.width - Self.left - Self.right
        func x(_ time: Double) -> CGFloat { Self.left + CGFloat(min(1, max(0, (time - model.start) / span))) * width }
        func smooth(_ value: CGFloat) -> CGFloat { let t = min(1, max(0, value)); return t * t * (3 - 2 * t) }
        func laneY(_ row: Int) -> CGFloat { Self.rootY + 20 + CGFloat(row) * 17 }
        let background = NSColor(Color.helixSidebar).cgColor

        // Lanes are drawn last to first and Astra on top, each over a halo that
        // cuts whatever it crosses.
        for lane in model.lanes.reversed() {
            let start = x(lane.from), stop = max(start + 2, x(lane.to ?? now))
            let base = lane.parent.map(laneY) ?? Self.rootY, y = laneY(lane.row)
            let bend = 9 + abs(y - base) * 0.16
            let merges = !lane.command && lane.state == .done
            let center = { (px: CGFloat) -> CGFloat in
                var u = smooth((px - start) / bend)
                if merges { u = min(u, smooth((stop - px) / bend)) }
                return base + (y - base) * u
            }
            let amplitude = { (px: CGFloat) -> CGFloat in
                lane.command ? 0 : 3.1 * min(smooth((px - start - 5) / 16), lane.to == nil ? 1 : smooth((stop - 5 - px) / 16))
            }
            let color = NSColor(lane.command && lane.state == .fail ? .helixBad : lane.hue.color).cgColor
            add(lane.id, from: start, to: stop, center: center, amplitude: amplitude, length: 14, color: color,
                background: background, halo: true, single: lane.command, state: lane.state,
                square: lane.command || lane.state == .stop)
        }

        let finish = model.end ?? now
        var work: [(from: Double, to: Double)] = [], from = model.start
        for wait in model.waits {
            work.append((from, wait.lowerBound))
            from = wait.upperBound
        }
        work.append((from, model.openWait ?? finish))
        let amplitude = { (px: CGFloat) -> CGFloat in
            guard let part = work.first(where: { px >= x($0.from) - 0.5 && px <= x($0.to) + 0.5 }) else { return 0 }
            let a = x(part.from), b = x(part.to)
            let ramp = min(9, max(1, (b - a) / 3))
            return 4.6 * min(smooth((px - a) / ramp), part.to >= finish ? 1 : smooth((b - px) / ramp))
        }
        add(HelixRunMap.root, from: Self.left, to: x(finish), center: { _ in Self.rootY }, amplitude: amplitude,
            length: 19, color: NSColor(Color.helixMint).cgColor, background: background, halo: false, single: false,
            state: model.state, square: model.state == .stop)

        for strand in strands { strand.layer.opacity = hot == nil || strand.id == hot ? 1 : 0.22 }
    }

    private func add(_ id: String, from: CGFloat, to: CGFloat, center: (CGFloat) -> CGFloat,
                     amplitude: (CGFloat) -> CGFloat, length: CGFloat, color: CGColor, background: CGColor,
                     halo: Bool, single: Bool, state: HelixState, square: Bool) {
        let group = CALayer()
        let count = max(2, Int(((to - from) / 1.25).rounded(.up)))
        let points = (0...count).map { step -> (x: CGFloat, y: CGFloat, k: CGFloat) in
            let x = from + (to - from) * CGFloat(step) / CGFloat(count)
            return (x, center(x), amplitude(x))
        }
        func path(_ side: CGFloat, _ phase: CGFloat) -> CGPath {
            let path = CGMutablePath()
            for (index, point) in points.enumerated() {
                let swing = point.k * sin((point.x - from) / length * 2 * .pi - phase)
                let next = CGPoint(x: point.x, y: point.y + side * swing)
                if index == 0 { path.move(to: next) } else { path.addLine(to: next) }
            }
            return path
        }
        func shape(_ line: CGPath, _ ink: CGColor, width: CGFloat = 1.5) -> CAShapeLayer {
            let layer = CAShapeLayer()
            layer.path = line
            layer.fillColor = nil
            layer.strokeColor = ink
            layer.lineWidth = width
            layer.lineCap = .round
            layer.lineJoin = .round
            layer.contentsScale = window?.backingScaleFactor ?? 2
            group.addSublayer(layer)
            return layer
        }
        func loop(_ animation: CAAnimation, on layer: CALayer, duration: CFTimeInterval) {
            animation.duration = duration
            animation.repeatCount = .infinity
            animation.beginTime = origin
            animation.isRemovedOnCompletion = false
            layer.add(animation, forKey: "loop")
        }

        let middle = path(0, 0)
        if halo { _ = shape(middle, background, width: 5) }
        let live = state == .run && moving
        for (side, opacity) in [(CGFloat(-1), Float(0.4)), (1, 1)] where !single || side == 1 {
            let strand = shape(path(side, 0), color)
            strand.opacity = opacity
            if single {
                guard state == .run else { continue }
                strand.lineDashPattern = [4, 2.5]
                if live {
                    let tick = CABasicAnimation(keyPath: "lineDashPhase")
                    tick.fromValue = 0
                    tick.toValue = -13
                    loop(tick, on: strand, duration: 0.9)
                }
            } else if live {
                let turn = CAKeyframeAnimation(keyPath: "path")
                // Core Animation blends the paths in straight lines. Fewer steps would make the braid pulse.
                turn.values = (0...16).map { path(side, CGFloat($0) * .pi / 8) }
                loop(turn, on: strand, duration: Self.turn)
            }
        }

        let head = CGPoint(x: to, y: center(to))
        func dot(_ radius: CGFloat) -> CGPath {
            CGPath(ellipseIn: CGRect(x: -radius, y: -radius, width: 2 * radius, height: 2 * radius), transform: nil)
        }
        if live && !single {
            let ping = CAShapeLayer()
            ping.path = dot(3)
            ping.position = head
            ping.fillColor = color
            ping.opacity = 0
            group.addSublayer(ping)
            let grow = CABasicAnimation(keyPath: "transform.scale")
            grow.fromValue = 1
            grow.toValue = 3.4
            let fade = CABasicAnimation(keyPath: "opacity")
            fade.fromValue = 0.4
            fade.toValue = 0
            let pulse = CAAnimationGroup()
            pulse.animations = [grow, fade]
            pulse.timingFunction = CAMediaTimingFunction(controlPoints: 0.16, 1, 0.3, 1)
            loop(pulse, on: ping, duration: 2)
        }
        let mark = CAShapeLayer()
        mark.position = head
        mark.fillColor = color
        if square {
            mark.path = CGPath(roundedRect: CGRect(x: -2.5, y: -2.5, width: 5, height: 5),
                               cornerWidth: 1.2, cornerHeight: 1.2, transform: nil)
        } else if state == .wait {
            mark.path = dot(3)
            mark.fillColor = background
            mark.strokeColor = color
            mark.lineWidth = 1.5
        } else {
            mark.path = dot(2.6)
        }
        group.addSublayer(mark)
        layer?.addSublayer(group)
        strands.append((id, group, middle.copy(strokingWithWidth: 14, lineCap: .round, lineJoin: .round, miterLimit: 4)))
    }
}
