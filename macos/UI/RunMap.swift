import SwiftUI

/// One run over time. Astra is the braid at the top, agents branch from it
/// and merge back, commands are straight. A flat stretch means the model
/// was waiting and made no requests.
@MainActor struct HelixRunMap: View {
    struct Lane {
        let hue: HelixHue
        let from: Double
        let to: Double?
        let state: HelixState
        var row = 0
    }

    let start: Double
    let end: Double?
    let state: HelixState
    let waits: [(from: Double, to: Double?)]
    let lanes: [Lane]
    private let rows: Int
    private static let limit = 6

    /// Nil when the chat has no run, or when its work never left the main strand.
    init?(session: HelixSession) {
        guard session.current, let run = session.runs.last(where: { $0.string("parent").isEmpty }) else { return nil }
        let id = run.recordID
        let family = Set(session.runs.filter { $0.string("root_run", id) == id || $0.recordID == id }.map(\.recordID))
        let items = (HelixActivityItem.items(.subagent, in: session) + HelixActivityItem.items(.command, in: session))
            .filter { family.contains($0.run) && $0.record.number("started") >= run.number("started") }
            .sorted { $0.record.number("started") < $1.record.number("started") }
        guard !items.isEmpty else { return nil }
        start = Double(run.number("started"))
        end = run.isActive ? nil : Double(run.number("ended"))
        state = HelixState(run.string("status"))

        var pauses: [(from: Double, to: Double?)] = []
        for event in session.snapshot.rows("events") where event.string("run") == id {
            let at = Double(event.number("at"))
            if event.object("data").string("phase") == "waiting" {
                if pauses.last.map({ $0.to != nil }) ?? true { pauses.append((at, nil)) }
            } else if let last = pauses.last, last.to == nil {
                pauses[pauses.count - 1].to = at
            }
        }
        // Only a run that is waiting now can have an open wait.
        if state != .wait, pauses.last.map({ $0.to == nil }) ?? false { pauses[pauses.count - 1].to = end }
        waits = pauses

        var free: [Double] = [], placed: [Lane] = []
        for item in items {
            let from = Double(item.record.number("started"))
            let ended = item.record.number("ended")
            let to = item.active ? nil : Double(max(ended, item.record.number("started")))
            let row = free.firstIndex { $0 < from } ?? free.count
            guard row < Self.limit else { continue }
            if row == free.count { free.append(0) }
            free[row] = to ?? .infinity
            placed.append(Lane(hue: item.hue, from: from, to: to, state: item.glyph, row: row))
        }
        lanes = placed
        rows = free.count
    }

    var body: some View {
        TimelineView(.periodic(from: .now, by: end == nil ? 1 : 3600)) { frame in
            Canvas { context, size in draw(context, size, now: end ?? frame.date.timeIntervalSince1970) }
        }
        .frame(height: 24 + CGFloat(rows) * 17 + 20)
        .accessibilityElement()
        .accessibilityLabel("Run timeline")
        .accessibilityValue("\(lanes.count) agents and commands")
    }

    private func draw(_ context: GraphicsContext, _ size: CGSize, now: Double) {
        let inset: CGFloat = 6
        let span = max(end == nil ? 20 : 1, now - start), width = size.width - 2 * inset - 4
        func x(_ time: Double) -> CGFloat { inset + CGFloat(min(1, max(0, (time - start) / span))) * width }
        func smooth(_ value: CGFloat) -> CGFloat { let t = min(1, max(0, value)); return t * t * (3 - 2 * t) }
        func stroke(_ path: Path, _ color: Color, _ opacity: Double = 1) {
            context.stroke(path, with: .color(color.opacity(opacity)),
                           style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
        }
        func head(_ at: CGPoint, _ color: Color, _ state: HelixState) {
            if state == .wait {
                let ring = Path(ellipseIn: CGRect(x: at.x - 3, y: at.y - 3, width: 6, height: 6))
                context.fill(ring, with: .color(.helixSidebar))
                stroke(ring, color)
            } else {
                context.fill(Path(ellipseIn: CGRect(x: at.x - 2.6, y: at.y - 2.6, width: 5.2, height: 5.2)), with: .color(color))
            }
        }

        // The main strand flattens while it waits.
        let rootY: CGFloat = 12, last = x(now), color = Color.helixMint
        let flat = waits.map { (x($0.from), x($0.to ?? now)) }
        for (phase, opacity) in [(CGFloat.pi, 0.34), (0, 1.0)] {
            var path = Path()
            for px in stride(from: inset, through: last, by: 1) {
                var swing: CGFloat = smooth((px - inset) / 8) * smooth((last - px) / 5)
                for (from, to) in flat where to - from > 3 {
                    swing *= max(smooth((from + 5 - px) / 5), smooth((px - to + 5) / 5))
                }
                let point = CGPoint(x: px, y: rootY + 4.6 * swing * sin(px / 19 * 2 * .pi + phase))
                if px == inset { path.move(to: point) } else { path.addLine(to: point) }
            }
            stroke(path, color, opacity)
        }
        head(CGPoint(x: last, y: rootY), color, state)

        for lane in lanes {
            let y = 32 + 17 * CGFloat(lane.row), from = x(lane.from), to = max(from + 5, x(lane.to ?? now))
            let ink = lane.hue.color
            if lane.hue == .machine {
                var line = Path()
                line.move(to: CGPoint(x: from, y: y))
                line.addLine(to: CGPoint(x: to, y: y))
                context.stroke(line, with: .color(ink), style: StrokeStyle(lineWidth: 1.5, dash: lane.to == nil ? [4, 2.5] : []))
                let failed = lane.state == .fail
                context.fill(Path(CGRect(x: to - 2.5, y: y - 2.5, width: 5, height: 5)), with: .color(failed ? .helixBad : ink))
                continue
            }
            let bend = min(14, max(4, (to - from) / 3)), merges = lane.to != nil && lane.state == .done
            for (phase, opacity) in [(CGFloat.pi, 0.34), (0, 1.0)] {
                var path = Path()
                for px in stride(from: from, through: to, by: 1) {
                    let out = smooth((px - from) / bend), back = merges ? smooth((to - px) / bend) : 1
                    let near = min(out, back)
                    let swing = near * smooth((to - px) / 4) * (lane.state == .wait ? 0 : 1)
                    let point = CGPoint(x: px, y: rootY + (y - rootY) * near + 3.1 * swing * sin(px / 14 * 2 * .pi + phase))
                    if px == from { path.move(to: point) } else { path.addLine(to: point) }
                }
                stroke(path, ink, opacity)
            }
            if !merges { head(CGPoint(x: to, y: y), ink, lane.state) }
        }

        let y = size.height - 8
        for (at, anchor) in [(0.0, UnitPoint.leading), (0.5, .center), (1, .trailing)] {
            // Clock times say nothing inside a couple of minutes.
            let label = span < 180 ? Text(at == 0 ? "0s" : HelixFormat.elapsed(Int64((span * at).rounded())))
                : Text(Date(timeIntervalSince1970: start + span * at), style: .time)
            context.draw(label.font(.system(size: 10).monospacedDigit()).foregroundColor(.helixMuted),
                         at: CGPoint(x: inset + (width + 4) * at, y: y), anchor: anchor)
        }
    }
}
