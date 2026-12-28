import SwiftUI

/// Times are service timestamps. Keep one horizontal scale even when commands
/// outlive the lead, and pack non-overlapping intervals onto the same track.
struct HelixBraid {
    struct Branch {
        let item: HelixActivityItem
        let parent: String
        let start: Int64
        let end: Int64?
        let lane: Int
    }

    let start: Int64
    let leadEnd: Int64?
    let state: HelixState
    let branches: [Branch]
    let tracks: [String: Int]
    let waits: [ClosedRange<Int64>]
    let count: Int

    @MainActor init?(root: HelixObject, items: [HelixActivityItem], in session: HelixSession) {
        let owner = root.recordID
        let current = items.filter {
            $0.record.number("started") > 0 && ($0.run == owner || session.run(id: $0.run)?.string("root_run") == owner)
        }.sorted { a, b in
            (a.record.number("started"), a.event.number("id")) < (b.record.number("started"), b.event.number("id"))
        }
        guard !current.isEmpty, root.number("started") > 0 else { return nil }
        start = root.number("started")
        leadEnd = root.isActive ? nil : max(start, root.number("ended"))
        state = HelixState(root.string("status"))
        var lanes: [Int64] = []
        var placed: [Branch] = []
        var positions: [String: Int] = [:]
        for item in current {
            let from = max(start, item.record.number("started"))
            let to = item.active ? nil : max(from, item.record.number("ended"))
            // Seconds can tie even when the events were distinct. Give
            // simultaneous short tasks separate, selectable paths.
            let lane = lanes.firstIndex { $0 < from } ?? lanes.count
            if lane == lanes.count { lanes.append(0) }
            lanes[lane] = to ?? .max
            positions[item.id] = lane
            let parent = item.kind == .command ? item.run : item.record.string("parent")
            placed.append(Branch(item: item, parent: parent, start: from, end: to, lane: lane))
        }
        branches = placed
        tracks = positions
        count = lanes.count

        var resting: Int64?
        var pauses: [ClosedRange<Int64>] = []
        for event in session.events where event.string("run") == owner && event.string("kind") == "status" {
            let at = event.number("at")
            switch event.object("data").string("phase") {
            case "waiting": resting = at
            case "resume", "timer":
                if let since = resting { pauses.append(since...max(since, at)) }
                resting = nil
            default: break
            }
        }
        if let resting { pauses.append(resting...max(resting, leadEnd ?? .max)) }
        waits = pauses
    }

    var live: Bool { leadEnd == nil || branches.contains { $0.end == nil } }
}

/// Draw at clock boundaries only. The list handles keyboard navigation and
/// VoiceOver actions, so every interval also has an ordinary, named row.
@MainActor struct HelixActivityBraid: View {
    let model: HelixBraid
    let visible: Bool
    @Binding var highlight: String?
    let open: (HelixActivityItem) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private let lead: CGFloat = 12
    private let pitch: CGFloat = 21

    var body: some View {
        HelixVisibleMotion { onScreen in
            if model.live && visible && onScreen {
                TimelineView(.periodic(from: .now, by: 1)) { clock in
                    plot(Int64(clock.date.timeIntervalSince1970))
                }
            } else {
                plot(Int64(Date.now.timeIntervalSince1970))
            }
        }
        .frame(height: lead + pitch * CGFloat(model.count) + 32)
        .padding(.vertical, 8)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Task timeline")
        .accessibilityValue(description)
        .accessibilityIdentifier("helix.activity.timeline")
    }

    private var description: String {
        let labels = model.branches.map { branch in
            let delay = branch.start - model.start
            let offset = delay > 0 ? HelixFormat.elapsed(delay) + " after start" : "at start"
            return branch.item.name + ", " + offset + ", " + branch.item.state
        }
        return (["Lead task, " + model.state.label] + labels).joined(separator: ". ")
    }

    private func y(_ lane: Int?) -> CGFloat { lead + CGFloat((lane ?? -1) + 1) * pitch }

    private func plot(_ now: Int64) -> some View {
        let leadEnd = model.leadEnd ?? max(now, model.start)
        let end = model.branches.reduce(max(leadEnd, model.start + 1)) { max($0, $1.end ?? max(now, $1.start)) }
        let duration = end - model.start
        return GeometryReader { frame in
            let width = max(1, frame.size.width - 16)
            let x: (Int64) -> CGFloat = { 7 + width * CGFloat($0 - model.start) / CGFloat(duration) }
            ZStack(alignment: .topLeading) {
                Canvas { context, size in
                    let bottom = size.height - 20
                    for tick in [CGFloat(0), 0.5, 1] {
                        let axis = 7 + tick * width
                        var line = Path()
                        line.move(to: CGPoint(x: axis, y: 2))
                        line.addLine(to: CGPoint(x: axis, y: bottom))
                        context.stroke(line, with: .color(.helixLine), style: StrokeStyle(lineWidth: 1, dash: [2, 3]))
                    }
                    for branch in model.branches.reversed() {
                        let item = branch.item
                        let command = item.kind == .command
                        let color = command && item.glyph == .fail ? Color.helixBad : item.hue.color
                        let a = x(branch.start), b = x(branch.end ?? now)
                        let interval = span(a, b, width)
                        strand(&context, start: interval.lowerBound, end: interval.upperBound,
                               parent: y(model.tracks[branch.parent]), lane: y(branch.lane),
                               state: item.glyph, command: command, ink: color,
                               highlighted: highlight == item.id, dim: highlight != nil && highlight != item.id)
                    }
                    strand(&context, start: x(model.start), end: x(leadEnd), parent: lead, lane: lead,
                           state: model.state, ink: .helixMint, waits: model.waits.map {
                               x(min(leadEnd, $0.lowerBound))...x(min(leadEnd, $0.upperBound))
                           })
                }
                ForEach(model.branches, id: \.item.id) { branch in
                    let interval = span(x(branch.start), x(branch.end ?? now), width)
                    Color.clear
                        .frame(width: interval.upperBound - interval.lowerBound, height: pitch)
                        .contentShape(Rectangle())
                        .offset(x: interval.lowerBound, y: y(branch.lane) - pitch / 2)
                        .onHover { inside in
                            if inside { highlight = branch.item.id }
                            else if highlight == branch.item.id { highlight = nil }
                        }
                        .onTapGesture { open(branch.item) }
                        .help(branch.item.label + " · " + branch.item.state)
                }
                HStack {
                    Text("0s")
                    Spacer()
                    Text(HelixFormat.elapsed(duration))
                }
                .font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
                .frame(maxHeight: .infinity, alignment: .bottom)
            }
        }
    }

    /// A job under a second still needs a visible split and a pointer target.
    private func span(_ a: CGFloat, _ b: CGFloat, _ width: CGFloat) -> ClosedRange<CGFloat> {
        let from = min(a, max(7, width + 7 - 20))
        return from...max(from + 20, b)
    }

    private func strand(_ context: inout GraphicsContext, start: CGFloat, end: CGFloat,
                        parent: CGFloat, lane: CGFloat, state: HelixState, command: Bool = false,
                        ink: Color, highlighted: Bool = false, dim: Bool = false,
                        waits: [ClosedRange<CGFloat>] = []) {
        let length = max(1, end - start)
        let fork = min(length / 3, 11 + abs(parent - lane) / 7)
        let joins = !command && state == .done
        var a = Path(), b = Path()
        let n = max(2, Int(ceil(length)))
        var point = CGPoint.zero
        var waitIndex = 0
        func ease(_ distance: CGFloat) -> CGFloat {
            let t = min(1, max(0, distance / fork))
            return t * t * (3 - 2 * t)
        }
        for index in 0...n {
            let offset = length * CGFloat(index) / CGFloat(n)
            let x = start + offset
            let ramp = min(ease(offset), joins ? ease(length - offset) : 1)
            let center = parent + (lane - parent) * ramp
            while waitIndex < waits.count && waits[waitIndex].upperBound < x { waitIndex += 1 }
            let flat = command || (waitIndex < waits.count && waits[waitIndex].contains(x))
            let amplitude: CGFloat = flat ? 0 : (lane == lead ? 4 : 3) * min(ramp, ease(length - offset))
            let delta = amplitude * sin(offset * .pi / (lane == lead ? 10 : 8))
            point = CGPoint(x: x, y: center + delta)
            if index == 0 { a.move(to: point); b.move(to: point) }
            else { a.addLine(to: point); b.addLine(to: CGPoint(x: x, y: center - delta)) }
        }
        let tone = GraphicsContext.Shading.color(ink.opacity(dim ? 0.35 : 1))
        let line = StrokeStyle(lineWidth: highlighted ? 2 : 1.35, lineCap: .round, dash: command ? [3, 3] : [])
        if !command { context.stroke(b, with: .color(ink.opacity(dim ? 0.14 : 0.48)), style: line) }
        context.stroke(a, with: tone, style: line)
        let box = CGRect(x: point.x - 3, y: point.y - 3, width: 6, height: 6)
        if command || state == .stop {
            context.fill(Path(roundedRect: box, cornerRadius: 1), with: tone)
        } else if [.wait, .pause, .queue].contains(state) {
            context.fill(Path(ellipseIn: box), with: .color(.helixSurface))
            context.stroke(Path(ellipseIn: box), with: tone, lineWidth: 1.5)
        } else {
            if !reduceMotion && (state == .run || state == .think) {
                context.fill(Path(ellipseIn: box.insetBy(dx: -3, dy: -3)), with: .color(ink.opacity(0.16)))
            }
            context.fill(Path(ellipseIn: box), with: tone)
        }
    }
}
