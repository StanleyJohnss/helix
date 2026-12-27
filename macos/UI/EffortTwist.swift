import SwiftUI

/// The double helix behind the effort control. The part up to the knob is wound
/// and colored, the rest lies slack, and more effort winds it higher.
struct HelixWinding {
    /// Where the colored part ends, in points from the leading edge.
    var x: CGFloat
    var phase: CGFloat = 0
    /// How fast the knob moves, from 0 to 1.
    var energy: CGFloat = 0
    /// How much the knob is held, from 0 to 1.
    var press: CGFloat = 0
    /// How far the knob is pulled past the last stop, from 0 to 1.
    var stretch: CGFloat = 0
    /// How much of the Persistent colors covers the theme's.
    var night: CGFloat = 0
    /// Seconds since each stop was crossed, and where.
    var waves: [(age: CGFloat, x: CGFloat)] = []

    var period: CGFloat = 32
    var line: CGFloat = 2
    /// Height of the wound part at the first and at the last stop.
    var reach: ClosedRange<CGFloat> = 5.5...9
    var slack: CGFloat = 2.5
    var rungs = true
    /// The knob, where the strands meet, and the light around them need room
    /// that the button does not have.
    var roomy = true

    private static let night = [Color(nsColor: HelixTone.srgb(0x80B3FF)), Color(nsColor: HelixTone.srgb(0x9E8FFF)),
                                Color(nsColor: HelixTone.srgb(0xDBA8FF))]
    /// Persistent on a light button.
    private static let dusk = [Color(nsColor: HelixTone.srgb(0x3375E6)), Color(nsColor: HelixTone.srgb(0x6652DB)),
                               Color(nsColor: HelixTone.srgb(0x9957DB))]

    static func shading(_ colors: [Color], width: CGFloat) -> GraphicsContext.Shading {
        .linearGradient(Gradient(colors: colors), startPoint: .zero, endPoint: CGPoint(x: width, y: 0))
    }

    static func colors(night: Bool, dark: Bool) -> [Color] {
        night ? (dark ? self.night : dusk) : HelixStyle.current.twist
    }

    private struct Point {
        let x, y, other: CGFloat
        let depth, otherDepth: CGFloat
    }

    private static func ease(_ value: CGFloat) -> CGFloat {
        let t = max(0, min(1, value))
        return t * t * (3 - 2 * t)
    }

    private func points(_ size: CGSize) -> [Point] {
        let tall = reach.lowerBound + (reach.upperBound - reach.lowerBound) * max(0, min(1, x / size.width))
        var angle = phase
        return stride(from: CGFloat(0), through: size.width, by: 1).map { at in
            let wound = Self.ease((x - at) / 14 + 0.5)
            angle += 2 * .pi / (period * (1.9 - 0.9 * wound))
            var height = slack + (tall - slack) * wound
            let near = (at - x) / 30
            height += energy * 5 * exp(-near * near) * (0.35 + 0.65 * wound)
            for wave in waves {
                let far = (at - (wave.x - wave.age * 330)) / 16
                height += 4 * exp(-far * far) * exp(-wave.age * 2.6) * wound
            }
            if roomy { height *= 0.25 + 0.75 * Self.ease(abs(at - x) / 18) }
            height *= Self.ease(min(at, size.width - at) / 9)
            // Off half a turn, so the grooves are uneven as in the molecule.
            return Point(x: at, y: size.height / 2 + sin(angle) * height, other: size.height / 2 + sin(angle + 2.7) * height,
                         depth: cos(angle), otherDepth: cos(angle + 2.7))
        }
    }

    /// Ribbons that swell toward the viewer. `front` picks the near half turns.
    private func ribbon(_ points: [Point], second: Bool, front: Bool) -> Path {
        var path = Path()
        var run: [(CGPoint, CGFloat)] = []
        func close() {
            defer { run = [] }
            guard run.count > 1 else { return }
            var upper: [CGPoint] = [], lower: [CGPoint] = []
            for index in run.indices {
                let (point, width) = run[index]
                let before = run[max(0, index - 1)].0, after = run[min(run.count - 1, index + 1)].0
                let dx = after.x - before.x, dy = after.y - before.y, length = max(0.001, hypot(dx, dy))
                let across = CGPoint(x: -dy / length * width / 2, y: dx / length * width / 2)
                upper.append(CGPoint(x: point.x + across.x, y: point.y + across.y))
                lower.append(CGPoint(x: point.x - across.x, y: point.y - across.y))
            }
            path.addLines(upper + lower.reversed())
            path.closeSubpath()
        }
        for point in points {
            let depth = second ? point.otherDepth : point.depth
            let item = (CGPoint(x: point.x, y: second ? point.other : point.y), line * (0.9 + 0.45 * depth))
            if (depth >= 0) == front { run.append(item) } else if !run.isEmpty { run.append(item); close() }
        }
        close()
        return path
    }

    private func strands(_ context: GraphicsContext, _ points: [Point], _ shading: GraphicsContext.Shading, rungs: Bool,
                         far: Double = 0.42) {
        var back = context
        back.opacity = far
        back.fill(ribbon(points, second: false, front: false), with: shading)
        back.fill(ribbon(points, second: true, front: false), with: shading)
        if rungs {
            for index in stride(from: 6, to: points.count, by: 6) {
                let point = points[index]
                guard abs(point.y - point.other) > 3 else { continue }
                var rung = Path()
                rung.move(to: CGPoint(x: point.x, y: point.y))
                rung.addLine(to: CGPoint(x: point.x, y: point.other))
                back.stroke(rung, with: shading, lineWidth: max(0.75, line * 0.45))
            }
        }
        context.fill(ribbon(points, second: false, front: true), with: shading)
        context.fill(ribbon(points, second: true, front: true), with: shading)
    }

    /// `glow` blends the theme's colors into the night ones.
    func draw(_ context: GraphicsContext, size: CGSize, rest: Color, night: CGFloat, dark: Bool) {
        let points = points(size)
        let style = HelixStyle.current
        var slackSide = context
        slackSide.clip(to: Path(CGRect(x: x, y: -40, width: size.width - x + 1, height: size.height + 80)))
        strands(slackSide, points, .color(rest), rungs: false, far: 0.75)
        guard x > 0 else { return }

        var lit = context
        lit.clip(to: Path(CGRect(x: -20, y: -40, width: x + 20, height: size.height + 80)))
        if night < 1 {
            // A print offset or a split channel, which speed pulls apart.
            for echo in style.echo {
                var ghost = lit
                ghost.opacity = 0.7 * (1 - night)
                let pull = 0.7 + energy * 1.8
                ghost.translateBy(x: echo.x * pull, y: echo.y * pull)
                strands(ghost, points, .color(echo.color), rungs: false)
            }
        }
        for (colors, share) in [(Self.colors(night: false, dark: dark), 1 - night), (Self.colors(night: true, dark: dark), night)] where share > 0 {
            var layer = lit
            layer.opacity = share
            let light = max(style.glow ? 0.5 : 0, dark ? energy * 0.8 : 0, dark ? night * 0.5 : 0)
            if roomy, light > 0.02 {
                layer.addFilter(.shadow(color: (colors.last ?? .white).opacity(light), radius: 3 + energy * 4))
            }
            layer.drawLayer { strands($0, points, Self.shading(colors, width: size.width), rungs: rungs) }
        }
        // Light runs back along the strands from every stop that was crossed.
        for wave in waves {
            let center = wave.x - wave.age * 330
            guard center > -30 else { continue }
            var flash = lit
            flash.opacity = exp(-wave.age * 2.2)
            flash.clip(to: Path(CGRect(x: center - 26, y: -40, width: 52, height: size.height + 80)))
            let tint: Color = dark || night > 0.5 ? .white : HelixStyle.current.colors.ink
            strands(flash, points, .linearGradient(Gradient(colors: [tint.opacity(0), tint, tint.opacity(0)]),
                                                   startPoint: CGPoint(x: center - 26, y: 0),
                                                   endPoint: CGPoint(x: center + 26, y: 0)), rungs: false)
        }
    }

    /// A round bead in every theme. It takes the color of the place it is at.
    func knob(_ context: GraphicsContext, size: CGSize, diameter: CGFloat, focused: Bool) {
        let middle = size.height / 2
        let grown = diameter + press * 2
        func disc(_ wide: CGFloat) -> Path {
            let rect = CGRect(x: x - wide / 2 - stretch * 10, y: middle - wide / 2, width: wide + stretch * 10, height: wide)
            return HelixStyle.current.corner == .painted ? HelixShape(wide / 2).path(in: rect) : Capsule().path(in: rect)
        }
        let colors = Self.colors(night: night >= 0.6, dark: true)
        let shading = Self.shading(colors, width: size.width)
        var halo = context
        halo.opacity = (focused ? 0.16 : 0) + 0.2 * press + 0.12 * energy
        halo.fill(disc(grown + 8 + energy * 8), with: shading)
        for wave in waves where wave.age < 0.55 {
            let t = wave.age / 0.55
            var ring = context
            ring.opacity = (1 - t) * 0.7
            for spark in 0..<8 {
                let angle = CGFloat(spark) / 8 * 2 * .pi + wave.x
                let far = grown / 2 + 3 + (1 - (1 - t) * (1 - t)) * (9 + CGFloat(spark % 3) * 4)
                let dot = (1 - t) * 2.4
                ring.fill(Path(ellipseIn: CGRect(x: wave.x + cos(angle) * far - dot / 2, y: middle + sin(angle) * far * 0.8 - dot / 2,
                                                 width: dot, height: dot)), with: shading)
            }
        }
        var bead = context
        bead.addFilter(.shadow(color: .black.opacity(0.28), radius: 2.5, y: 1))
        bead.fill(disc(grown), with: Self.shading(Self.colors(night: false, dark: true), width: size.width))
        let eye = grown * (0.36 - press * 0.06)
        let core = Path(ellipseIn: CGRect(x: x - eye / 2 - stretch * 5, y: middle - eye / 2, width: eye, height: eye))
        context.fill(core, with: .color(.helixPopover))
        guard night > 0 else { return }
        var cover = context
        cover.opacity = night
        cover.fill(disc(grown), with: Self.shading(Self.colors(night: true, dark: true), width: size.width))
        cover.fill(core, with: .color(Color(nsColor: HelixTone.srgb(0x141240))))
    }
}

/// Moves the coil. The knob follows the pointer and springs to its stop, the
/// strands turn with it like a screw and spin down after it is let go.
final class HelixWindingMotion {
    private(set) var coil: HelixWinding?
    private var last: Date?
    private var speed: CGFloat = 0
    private var spin: CGFloat = 0
    private var stop: String?

    /// Whether nothing would change on the next frame.
    private(set) var settled = true

    func step(_ now: Date, target: CGFloat, width: CGFloat, stop value: String, stretch: CGFloat = 0, night: CGFloat = 0,
              held: Bool, turning: Bool, still: Bool) -> HelixWinding {
        guard var next = coil, !still else {
            let next = HelixWinding(x: target, press: held ? 1 : 0, stretch: stretch, night: night)
            (coil, stop, last, speed, spin, settled) = (next, value, still ? nil : now, 0, 0, !turning || still)
            return next
        }
        // After a pause the clock starts again instead of jumping.
        let elapsed = CGFloat(max(0, now.timeIntervalSince(last ?? now)))
        last = now
        if value != stop {
            stop = value
            next.waves.append((0, target))
            next.waves = next.waves.suffix(4)
        }
        let dt = min(elapsed, 0.05) / 4
        if dt > 0 {
            for _ in 0..<4 {
                let before = next.x
                if held {
                    next.x += (target - next.x) * (1 - exp(-dt * 55))
                    speed += ((next.x - before) / dt - speed) * min(1, dt * 30)
                } else {
                    speed += (340 * (target - next.x) - 31 * speed) * dt
                    // A flick may pass the last stop a little, never leave the track.
                    next.x = max(min(-4, before), min(max(width + 4, before), before + speed * dt))
                    speed = (next.x - before) / dt
                }
                let drive = max(-16, min(16, speed * 0.055)) + (turning ? 1.4 : 0)
                spin += (drive - spin) * (1 - exp(-dt * (abs(drive) > abs(spin) ? 20 : 2.4)))
                next.phase -= spin * dt
                let force = min(1, abs(speed) / 420)
                next.energy += (force - next.energy) * (1 - exp(-dt * (force > next.energy ? 18 : 3.2)))
                next.press += ((held ? 1 : 0) - next.press) * (1 - exp(-dt * 16))
                next.stretch += (stretch - next.stretch) * (1 - exp(-dt * (held ? 55 : 14)))
                next.night += (night - next.night) * (1 - exp(-dt * (held ? 30 : 12)))
            }
            next.phase = next.phase.truncatingRemainder(dividingBy: 2 * .pi)
            next.waves = next.waves.map { ($0.age + min(elapsed, 0.05), $0.x) }.filter { $0.age < 1.2 }
        }
        settled = !held && !turning && next.waves.isEmpty && abs(target - next.x) < 0.05 && abs(speed) < 1
            && abs(spin) < 0.12 && next.energy < 0.01 && next.press < 0.01
            && abs(stretch - next.stretch) < 0.01 && abs(night - next.night) < 0.01
        if settled {
            next.x = target
            next.energy = 0
            next.press = 0
            next.stretch = stretch
            next.night = night
        }
        coil = next
        return next
    }

    /// The next frame counts from its own time.
    func rest() { last = nil }
}

/// The track of the effort control. It redraws only while something moves.
struct HelixWindingTrack: View {
    /// Room for the halo and sparks around the strands.
    static let bleed: CGFloat = 24
    let x: CGFloat
    let stop: String
    let stretch: CGFloat
    let held: Bool
    let focused: Bool
    let size: CGSize
    let knob: CGFloat
    let night: CGFloat
    @State private var motion = HelixWindingMotion()
    @State private var live = false
    @Environment(\.helixWindowVisible) private var windowVisible
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme

    private var turning: Bool { stop == "persistent" && !reduceMotion }

    var body: some View {
        TimelineView(.animation(paused: !live || !windowVisible)) { timeline in
            let coil = motion.step(timeline.date, target: x, width: size.width, stop: stop, stretch: stretch, night: night,
                                   held: held, turning: turning, still: reduceMotion)
            Canvas { context, _ in
                context.translateBy(x: Self.bleed, y: Self.bleed)
                Self.paint(context, coil, size: size, knob: knob, dark: scheme == .dark, focused: focused)
            }
            .onChange(of: timeline.date) {
                if motion.settled { live = false; motion.rest() }
            }
        }
        .frame(width: size.width + 2 * Self.bleed, height: size.height + 2 * Self.bleed)
        .padding(-Self.bleed)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .onAppear { live = turning }
        .onChange(of: x) { wake() }
        .onChange(of: stop) { wake() }
        .onChange(of: held) { wake() }
        .onChange(of: reduceMotion) { wake() }
    }

    private func wake() { if !reduceMotion { live = true } }

    static func paint(_ context: GraphicsContext, _ coil: HelixWinding, size: CGSize, knob: CGFloat, dark: Bool, focused: Bool) {
        var coil = coil
        coil.line = max(1.6, HelixStyle.current.strand * 1.25)
        coil.draw(context, size: size, rest: coil.night >= 0.6 ? .white.opacity(0.45) : .helixMuted.opacity(0.5), night: coil.night, dark: dark)
        coil.knob(context, size: size, diameter: knob, focused: focused)
    }
}

/// The same strands in the composer's button, one turn for each level.
struct HelixTwistBar: View, Animatable {
    let size: CGSize
    let turn: CGFloat
    var lit: CGFloat
    /// How much of the Persistent colors covers the theme's.
    var glow: CGFloat = 0
    @Environment(\.colorScheme) private var scheme

    var animatableData: AnimatablePair<CGFloat, CGFloat> {
        get { .init(lit, glow) }
        set { (lit, glow) = (newValue.first, newValue.second) }
    }

    var body: some View {
        Canvas { context, size in
            let half = size.height / 2 - 1
            HelixWinding(x: lit, period: turn * 2, line: 1.5, reach: half...half, slack: half * 0.55, rungs: false, roomy: false)
                .draw(context, size: size, rest: .helixMuted.opacity(0.5), night: glow, dark: scheme == .dark)
        }
        .frame(width: size.width, height: size.height)
        .accessibilityHidden(true)
    }
}
