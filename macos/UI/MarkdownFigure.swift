import Charts
import SwiftUI

/// A Mermaid block as a drawing, with its source one click away.
struct MarkdownFigure: View {
    let diagram: MarkdownDiagram
    let source: String
    let commentary: Bool
    @Environment(\.helixShelfPart) private var part
    @State private var code = false

    /// Parsed once per source. A reply is laid out again on every resize.
    @MainActor private static var known: [String: MarkdownDiagram?] = [:]

    @MainActor static func diagram(_ language: String, _ source: String) -> MarkdownDiagram? {
        guard language.lowercased().hasPrefix("mermaid") else { return nil }
        if let found = known[source] { return found }
        if known.count > 100 { known = [:] }
        let result = MarkdownDiagram.parse(source)
        known[source] = .some(result)
        return result
    }

    var body: some View {
        if code {
            HelixCodeBlock(language: "mermaid", source: source, reveals: [])
                .overlay(alignment: .topTrailing) { toggle.padding(.top, 5).padding(.trailing, 38) }
        } else {
            VStack(spacing: 0) {
                switch diagram {
                case .flow(let flow): FlowView(flow: flow)
                case .sequence(let sequence): SequenceView(sequence: sequence)
                case .chart(let data): ChartFigure(data: data)
                }
            }
            .padding(14).padding(.top, 14)
            .frame(maxWidth: .infinity)
            .overlay(alignment: .topTrailing) { toggle.padding(5) }
            .background(Color.helixPanel, in: HelixShape(12))
            .overlay(HelixShape(12).strokeBorder(Color.helixFrame, lineWidth: HelixStyle.current.frame / 2))
            .textSelection(.disabled)
            .contextMenu { Button("Copy Source") { HelixFormat.copy(source) } }
        }
    }

    private var toggle: some View {
        HelixIconButton(code ? "chart.xyaxis.line" : "chevron.left.forwardslash.chevron.right", code ? "Show drawing" : "Show source", size: 24) {
            part?.kept = true
            code.toggle()
        }
            .foregroundStyle(Color.helixOutput)
    }
}

/// Fits the width by a small reduction first, then scrolls.
private struct FigureFrame<Content: View>: View {
    let size: CGSize
    @ViewBuilder let content: Content
    @State private var width: CGFloat = 0

    var body: some View {
        let scale = width > 0 ? min(1, max(0.74, width / max(size.width, 1))) : 1
        let drawn = content
            .frame(width: size.width, height: size.height)
            .scaleEffect(scale, anchor: .topLeading)
            .frame(width: size.width * scale, height: size.height * scale, alignment: .topLeading)
        Group {
            if width > 0, size.width * scale > width + 0.5 {
                ScrollView(.horizontal) { drawn.padding(.bottom, 10) }
            } else { drawn }
        }
        // Take the offered width even when the drawing is wider.
        .frame(minWidth: 0, maxWidth: .infinity)
        .clipped()
        .fixedSize(horizontal: false, vertical: true)
        .background { GeometryReader { proxy in Color.clear.onAppear { width = proxy.size.width }.onChange(of: proxy.size.width) { width = $1 } } }
    }
}

private enum FigureText {
    static let font = NSFont.systemFont(ofSize: 12.5)
    static let small = NSFont.systemFont(ofSize: 11.5)

    static func size(_ text: String, font: NSFont, width: CGFloat) -> CGSize {
        let box = (text as NSString).boundingRect(with: CGSize(width: width, height: .greatestFiniteMagnitude),
                                                  options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        return CGSize(width: ceil(box.width) + 1, height: ceil(box.height))
    }
}

// MARK: Flowchart

private struct FlowView: View {
    let flow: MarkdownDiagram.Flow
    @State private var width: CGFloat = 0
    @State private var hover: Int?

    static func size(_ node: MarkdownDiagram.Flow.Node) -> CGSize {
        if node.shape == .dot { return CGSize(width: 14, height: 14) }
        let text = FigureText.size(node.label, font: FigureText.font, width: 170)
        switch node.shape {
        case .diamond: return CGSize(width: max(70, text.width * 1.45 + 28), height: max(48, text.height * 1.7 + 24))
        case .circle: let side = max(48, max(text.width, text.height) + 24); return CGSize(width: side, height: side)
        case .hexagon, .pill: return CGSize(width: max(54, text.width + 36), height: text.height + 18)
        case .cylinder: return CGSize(width: max(54, text.width + 24), height: text.height + 28)
        default: return CGSize(width: max(44, text.width + 24), height: text.height + 18)
        }
    }

    private func layout(_ sideways: Bool) -> FlowLayout {
        FlowLayout(flow, sideways: sideways, measure: Self.size) { FigureText.size($0, font: FigureText.small, width: 130) }
    }

    var body: some View {
        let wide = layout(flow.sideways)
        // A left to right chart that would not fit reads better downwards.
        let turned = flow.sideways && width > 0 && wide.size.width * 0.74 > width
        let drawn = turned ? layout(false) : wide
        FigureFrame(size: CGSize(width: drawn.size.width + 4, height: drawn.size.height + 4)) {
            ZStack(alignment: .topLeading) {
                Canvas { context, _ in
                    context.translateBy(x: 2, y: 2)
                    for route in drawn.routes { draw(route, sideways: flow.sideways && !turned, in: context) }
                }
                ForEach(flow.nodes.indices, id: \.self) { index in
                    let node = flow.nodes[index], frame = drawn.frames[index].offsetBy(dx: 2, dy: 2)
                    Text(verbatim: node.label)
                        .font(.system(size: 12.5)).multilineTextAlignment(.center)
                        .foregroundStyle(Color.helixConversation)
                        .frame(maxWidth: 172)
                        .frame(width: frame.width, height: frame.height)
                        .background {
                            NodeShape(kind: node.shape).fill(node.shape == .dot ? Color.helixOutput : .helixSurface)
                            NodeShape(kind: node.shape).stroke(hover == index ? Color.helixMint : .helixControl.opacity(0.55), lineWidth: hover == index ? 1.6 : 1)
                        }
                        .contentShape(Rectangle())
                        .onHover { inside in if inside { hover = index } else if hover == index { hover = nil } }
                        .position(x: frame.midX, y: frame.midY)
                }
                ForEach(drawn.labels.keys.sorted(), id: \.self) { index in
                    Text(verbatim: flow.edges[index].label)
                        .font(.system(size: 11.5)).multilineTextAlignment(.center)
                        .foregroundStyle(Color.helixOutput)
                        .frame(width: FigureText.size(flow.edges[index].label, font: FigureText.small, width: 130).width + 2)
                        .padding(.horizontal, 3)
                        .background(Color.helixCanvas.opacity(0.92), in: RoundedRectangle(cornerRadius: 4))
                        .position(x: drawn.labels[index]!.x + 2, y: drawn.labels[index]!.y + 2)
                        .allowsHitTesting(false)
                }
            }
        }
        .background { GeometryReader { proxy in Color.clear.onAppear { width = proxy.size.width }.onChange(of: proxy.size.width) { width = $1 } } }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Diagram. " + flow.edges.map { edge in
            func name(_ i: Int) -> String { flow.nodes[i].label.isEmpty ? "start or end" : flow.nodes[i].label }
            return "\(name(edge.from)) to \(name(edge.to))" + (edge.label.isEmpty ? "" : ", \(edge.label)")
        }.joined(separator: ". "))
    }

    private func draw(_ route: FlowLayout.Route, sideways: Bool, in context: GraphicsContext) {
        let edge = flow.edges[route.edge], points = route.points
        guard let first = points.first, let last = points.last, points.count > 1 else { return }
        let near = hover == edge.from || hover == edge.to
        let color = near ? Color.helixMint : Color.helixControl.opacity(hover == nil ? 0.9 : 0.4)
        var path = Path()
        path.move(to: first)
        var start = first, end = last
        for (index, (a, b)) in zip(points, points.dropFirst()).enumerated() {
            // Leave and enter each layer at a right angle.
            let bend = sideways || edge.from == edge.to ? CGSize(width: (b.x - a.x) / 2, height: 0) : CGSize(width: 0, height: (b.y - a.y) / 2)
            let leave = CGPoint(x: a.x + bend.width, y: a.y + bend.height)
            end = CGPoint(x: b.x - bend.width, y: b.y - bend.height)
            if index == 0 { start = leave }
            path.addCurve(to: b, control1: leave, control2: end)
        }
        context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: edge.thick ? 2.2 : 1.2, lineCap: .round, dash: edge.dashed ? [4, 4] : []))
        if edge.head { arrow(at: last, from: end, color, context) }
        if edge.tail { arrow(at: first, from: start, color, context) }
    }

    private func arrow(at tip: CGPoint, from: CGPoint, _ color: Color, _ context: GraphicsContext) {
        let angle = atan2(tip.y - from.y, tip.x - from.x)
        var head = Path()
        head.move(to: tip)
        for side in [-0.42, 0.42] { head.addLine(to: CGPoint(x: tip.x - 8 * cos(angle + side), y: tip.y - 8 * sin(angle + side))) }
        head.closeSubpath()
        context.fill(head, with: .color(color))
    }
}

private struct NodeShape: Shape {
    let kind: MarkdownDiagram.Flow.Shape

    func path(in rect: CGRect) -> Path {
        switch kind {
        case .box: return Path(roundedRect: rect, cornerRadius: 5)
        case .round: return Path(roundedRect: rect, cornerRadius: 11)
        case .pill: return Path(roundedRect: rect, cornerRadius: rect.height / 2, style: .circular)
        case .circle, .dot: return Path(ellipseIn: rect)
        case .diamond:
            return Path { $0.addLines([CGPoint(x: rect.midX, y: rect.minY), CGPoint(x: rect.maxX, y: rect.midY), CGPoint(x: rect.midX, y: rect.maxY), CGPoint(x: rect.minX, y: rect.midY)]); $0.closeSubpath() }
        case .hexagon:
            let cut = min(12, rect.width / 4)
            return Path {
                $0.addLines([CGPoint(x: rect.minX + cut, y: rect.minY), CGPoint(x: rect.maxX - cut, y: rect.minY), CGPoint(x: rect.maxX, y: rect.midY),
                             CGPoint(x: rect.maxX - cut, y: rect.maxY), CGPoint(x: rect.minX + cut, y: rect.maxY), CGPoint(x: rect.minX, y: rect.midY)])
                $0.closeSubpath()
            }
        case .cylinder:
            let cap: CGFloat = 6
            return Path { path in
                path.move(to: CGPoint(x: rect.minX, y: rect.minY + cap))
                path.addQuadCurve(to: CGPoint(x: rect.maxX, y: rect.minY + cap), control: CGPoint(x: rect.midX, y: rect.minY - cap))
                path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY - cap))
                path.addQuadCurve(to: CGPoint(x: rect.minX, y: rect.maxY - cap), control: CGPoint(x: rect.midX, y: rect.maxY + cap))
                path.closeSubpath()
                path.move(to: CGPoint(x: rect.minX, y: rect.minY + cap))
                path.addQuadCurve(to: CGPoint(x: rect.maxX, y: rect.minY + cap), control: CGPoint(x: rect.midX, y: rect.minY + cap * 3))
            }
        }
    }
}

// MARK: Sequence

private struct SequenceView: View {
    let sequence: MarkdownDiagram.Sequence

    private struct Item: Identifiable {
        let id: Int
        let step: MarkdownDiagram.Sequence.Step
        let y: CGFloat
        let height: CGFloat
        var depth = 0
        var end: CGFloat = 0
    }

    private struct Plan {
        var centers: [CGFloat] = []
        var heads: [CGSize] = []
        var top: CGFloat = 0
        var items: [Item] = []
        var size = CGSize.zero
    }

    private var plan: Plan {
        var plan = Plan()
        plan.heads = sequence.actors.map { let size = FigureText.size($0, font: FigureText.font, width: 150); return CGSize(width: max(64, size.width + 22), height: size.height + 14) }
        plan.top = (plan.heads.map(\.height).max() ?? 30) + 14
        // Each gap holds the widest message between two neighbors.
        var gaps = zip(plan.heads, plan.heads.dropFirst()).map { ($0.width + $1.width) / 2 + 22 }
        var last: CGFloat = 0
        for case .message(let a, let b, let text, _, _) in sequence.steps {
            let need = FigureText.size(text, font: FigureText.small, width: 210).width + 26
            let (low, high) = (min(a, b), max(a, b))
            if low == high { if low < gaps.count { gaps[low] = max(gaps[low], need + 36) } else { last = max(last, need + 30) } }
            else {
                let have = gaps[low..<high].reduce(0, +)
                if have < need { for i in low..<high { gaps[i] += (need - have) / CGFloat(high - low) } }
            }
        }
        var x = (plan.heads.first?.width ?? 0) / 2 + 10
        for i in sequence.actors.indices { plan.centers.append(x); if i < gaps.count { x += gaps[i] } }
        let width = x + max((plan.heads.last?.width ?? 0) / 2, last) + 10
        var y = plan.top, open: [Int] = []
        for (index, step) in sequence.steps.enumerated() {
            var height: CGFloat = 0
            switch step {
            case .message(let a, let b, let text, _, _):
                height = FigureText.size(text, font: FigureText.small, width: 210).height + (a == b ? 34 : 20)
            case .note(let a, let b, let text):
                height = FigureText.size(text, font: FigureText.small, width: max(110, plan.centers[b] - plan.centers[a] + 40)).height + 24
            case .open(let title): height = title.isEmpty ? 10 : 28
            case .section: height = 30
            case .close: height = 12
            }
            plan.items.append(Item(id: index, step: step, y: y, height: height, depth: open.count))
            if case .open = step { open.append(plan.items.count - 1) }
            y += height
            if case .close = step, let start = open.popLast() { plan.items[start].end = y - 4 }
        }
        plan.size = CGSize(width: width, height: y + 10)
        return plan
    }

    var body: some View {
        let plan = plan
        FigureFrame(size: plan.size) {
            ZStack(alignment: .topLeading) {
                Canvas { context, size in
                    for x in plan.centers {
                        var line = Path()
                        line.move(to: CGPoint(x: x, y: plan.top - 12))
                        line.addLine(to: CGPoint(x: x, y: size.height))
                        context.stroke(line, with: .color(.helixControl.opacity(0.45)), style: StrokeStyle(lineWidth: 1, dash: [3, 4]))
                    }
                    for item in plan.items { draw(item, plan, context) }
                }
                ForEach(sequence.actors.indices, id: \.self) { index in
                    Text(verbatim: sequence.actors[index]).font(.system(size: 12.5, weight: .medium)).multilineTextAlignment(.center)
                        .foregroundStyle(Color.helixConversation)
                        .frame(width: plan.heads[index].width, height: plan.heads[index].height)
                        .background(Color.helixSurface, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(hue(index).opacity(0.75)))
                        .position(x: plan.centers[index], y: plan.heads[index].height / 2 + 1)
                }
                ForEach(plan.items) { words($0, plan) }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Sequence. " + sequence.steps.compactMap { step in
            switch step {
            case .message(let a, let b, let text, _, _): "\(sequence.actors[a]) to \(sequence.actors[b]): \(text)"
            case .note(_, _, let text): "Note: \(text)"
            case .open(let title), .section(let title): title.isEmpty ? nil : title
            case .close: nil
            }
        }.joined(separator: ". "))
    }

    private func hue(_ index: Int) -> Color { FigureInk.hues[index % FigureInk.hues.count] }

    @ViewBuilder private func words(_ item: Item, _ plan: Plan) -> some View {
        switch item.step {
        case .message(let a, let b, let text, _, _):
            let size = FigureText.size(text, font: FigureText.small, width: 210)
            let own = a == b
            Text(verbatim: text).font(.system(size: 11.5)).foregroundStyle(Color.helixConversation)
                .multilineTextAlignment(own ? .leading : .center).frame(width: size.width + 6)
                .position(x: own ? plan.centers[a] + 34 + size.width / 2 : (plan.centers[a] + plan.centers[b]) / 2, y: item.y + size.height / 2 + (own ? 9 : 2))
        case .note(let a, let b, let text):
            let width = max(110, plan.centers[b] - plan.centers[a] + 40)
            let middle = min(max((plan.centers[a] + plan.centers[b]) / 2, width / 2 + 8), max(plan.size.width - width / 2 - 8, width / 2))
            Text(verbatim: text).font(.system(size: 11.5)).foregroundStyle(Color.helixConversation).multilineTextAlignment(.center)
                .padding(.horizontal, 7).frame(width: width + 14, height: item.height - 10)
                .background(Color.helixCanvas, in: RoundedRectangle(cornerRadius: 5))
                .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Color.helixAmber.opacity(0.6)))
                .position(x: middle, y: item.y + item.height / 2)
        case .open(let title), .section(let title):
            Text(verbatim: title).font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixOutput).lineLimit(1)
                .padding(.horizontal, 5).background(Color.helixCanvas, in: RoundedRectangle(cornerRadius: 3))
                .frame(maxWidth: plan.size.width - 20 - CGFloat(item.depth) * 10, alignment: .leading)
                .offset(x: 8 + CGFloat(item.depth) * 5, y: item.y + 6)
        case .close: EmptyView()
        }
    }

    private func draw(_ item: Item, _ plan: Plan, _ context: GraphicsContext) {
        let edge = 3 + CGFloat(item.depth) * 5
        switch item.step {
        case .message(let a, let b, _, let dashed, let open):
            let y = item.y + item.height - 7, from = plan.centers[a], to = plan.centers[b]
            var path = Path()
            var tip = CGPoint(x: to, y: y), left = to > from
            if a == b {
                path.move(to: CGPoint(x: from, y: item.y + 6))
                path.addCurve(to: tip, control1: CGPoint(x: from + 36, y: item.y + 6), control2: CGPoint(x: from + 36, y: y))
                left = false
            } else {
                path.move(to: CGPoint(x: from, y: y))
                path.addLine(to: tip)
            }
            let color = hue(a)
            context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: 1.3, dash: dashed ? [4, 3] : []))
            tip.x += left ? -1 : 1
            var head = Path()
            let back = tip.x + (left ? -7 : 7)
            head.move(to: CGPoint(x: back, y: y - 4))
            head.addLine(to: tip)
            head.addLine(to: CGPoint(x: back, y: y + 4))
            if open { context.stroke(head, with: .color(color), lineWidth: 1.3) } else { head.closeSubpath(); context.fill(head, with: .color(color)) }
        case .open where item.end > 0:
            let box = CGRect(x: edge, y: item.y + 4, width: plan.size.width - edge * 2, height: item.end - item.y - 4)
            context.stroke(Path(roundedRect: box, cornerRadius: 6), with: .color(.helixControl.opacity(0.4)), lineWidth: 1)
        case .section:
            var line = Path()
            line.move(to: CGPoint(x: edge - 5, y: item.y + 3))
            line.addLine(to: CGPoint(x: plan.size.width - edge + 5, y: item.y + 3))
            context.stroke(line, with: .color(.helixControl.opacity(0.4)), style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
        default: break
        }
    }
}

private enum FigureInk {
    static var hues: [Color] { [.helixAzure, .helixMint, .helixAmber, .helixIris, .helixRose, .helixMoss] }
}

// MARK: Chart

private struct ChartFigure: View {
    let data: MarkdownDiagram.ChartData
    @State private var picked: String?

    private struct Point: Identifiable {
        let id: Int
        let index: Int
        let label: String
        let value: Double
    }

    private func points(_ series: MarkdownDiagram.ChartData.Series) -> [Point] {
        series.values.enumerated().map { Point(id: $0.offset, index: $0.offset, label: data.labels[$0.offset], value: $0.element) }
    }

    private func hue(_ index: Int) -> Color { FigureInk.hues[index % FigureInk.hues.count] }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !data.title.isEmpty {
                Text(verbatim: data.title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Color.helixConversation).padding(.trailing, 24)
            }
            if data.pie { pie } else { plot }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var pie: some View {
        let values = points(data.series[0]), total = values.map(\.value).reduce(0, +)
        return HStack(spacing: 24) {
            Chart(values) { point in
                SectorMark(angle: .value("Value", point.value), innerRadius: .ratio(0.58), angularInset: 1)
                    .cornerRadius(2)
                    .foregroundStyle(hue(point.index).opacity(point.index < 6 ? 1 : 0.55))
                    .accessibilityLabel(point.label)
                    .accessibilityValue("\(Int((point.value / total * 100).rounded()))%")
            }
            .chartLegend(.hidden)
            .frame(width: 150, height: 150)
            VStack(alignment: .leading, spacing: 6) {
                ForEach(values) { point in
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        RoundedRectangle(cornerRadius: 2).fill(hue(point.index).opacity(point.index < 6 ? 1 : 0.55)).frame(width: 9, height: 9)
                        Text(verbatim: point.label).foregroundStyle(Color.helixConversation)
                        Text((point.value / total).formatted(.percent.precision(.fractionLength(0...1)))).monospacedDigit().foregroundStyle(Color.helixOutput)
                    }
                    .font(.system(size: 12.5))
                    .help(point.value.formatted())
                }
            }
            Spacer(minLength: 0)
        }
    }

    private var plot: some View {
        VStack(alignment: .leading, spacing: 8) {
            Chart {
                ForEach(data.series.indices, id: \.self) { s in
                    ForEach(points(data.series[s])) { point in
                        if data.series[s].line {
                            LineMark(x: .value("Label", point.label), y: .value("Value", point.value), series: .value("Series", s))
                                .foregroundStyle(hue(s)).interpolationMethod(.monotone)
                            if data.labels.count <= 40 { PointMark(x: .value("Label", point.label), y: .value("Value", point.value)).foregroundStyle(hue(s)).symbolSize(24) }
                        } else {
                            BarMark(x: .value("Label", point.label), y: .value("Value", point.value), width: .ratio(0.6))
                                .foregroundStyle(hue(s)).cornerRadius(3)
                                .position(by: .value("Series", "\(s)"))
                                .opacity(picked == nil || picked == point.label ? 1 : 0.55)
                        }
                    }
                }
                if let picked {
                    RuleMark(x: .value("Label", picked)).foregroundStyle(Color.helixControl.opacity(0.35))
                        .annotation(position: .top, spacing: 0, overflowResolution: .init(x: .fit(to: .chart), y: .fit(to: .chart))) { tip(picked) }
                }
            }
            .chartXSelection(value: $picked)
            .chartYAxisLabel(data.axis)
            .chartYAxis { AxisMarks(position: .leading) { AxisGridLine().foregroundStyle(Color.helixLine); AxisValueLabel().foregroundStyle(Color.helixOutput) } }
            .chartXAxis { AxisMarks { AxisValueLabel().foregroundStyle(Color.helixOutput) } }
            .frame(height: 210)
            if data.series.contains(where: { !$0.name.isEmpty }) {
                HStack(spacing: 14) {
                    ForEach(data.series.indices, id: \.self) { s in
                        HStack(spacing: 6) {
                            RoundedRectangle(cornerRadius: 2).fill(hue(s)).frame(width: 9, height: 9)
                            Text(verbatim: data.series[s].name.isEmpty ? "Series \(s + 1)" : data.series[s].name).font(.system(size: 12)).foregroundStyle(Color.helixOutput)
                        }
                    }
                }
            }
        }
    }

    private func tip(_ label: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: label).foregroundStyle(Color.helixOutput)
            ForEach(data.series.indices, id: \.self) { s in
                if let index = data.labels.firstIndex(of: label), index < data.series[s].values.count {
                    Text(data.series[s].values[index].formatted()).fontWeight(.medium).monospacedDigit().foregroundStyle(data.series.count > 1 ? hue(s) : .helixConversation)
                }
            }
        }
        .font(.system(size: 11.5)).padding(6)
        .background(Color.helixPopover, in: RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.helixLine))
    }
}
