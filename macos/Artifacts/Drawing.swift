import CoreText
import SwiftUI

/// The on-screen chart, exported PNG and vector SVG use the same coordinates.
/// Only trusted geometry and escaped literal labels cross into an export.
struct ArtifactDrawing {
    enum Ink {
        case text, secondary, rule, line, accent, shade, surface, white

        var rgb: Int {
            switch self {
            case .text: 0x182332
            case .secondary: 0x556371
            case .rule: 0xdde4ec
            case .line: 0x98a9bc
            case .accent: 0x1663be
            case .shade: 0xe5f1ff
            case .surface, .white: 0xffffff
            }
        }

        func color(dark: Bool) -> Color {
            let value: Int
            if !dark { value = rgb }
            else {
                value = switch self {
                case .text: 0xeaf0f6
                case .secondary: 0xafbccb
                case .rule: 0x3b424b
                case .line: 0x768392
                case .accent: 0x68afff
                case .shade: 0x1c3551
                case .surface: 0x202328
                case .white: 0x102338
                }
            }
            return Color(red: Double(value >> 16) / 255,
                         green: Double(value >> 8 & 255) / 255,
                         blue: Double(value & 255) / 255)
        }
    }

    enum Align { case left, center, right }

    enum Shape {
        case stroke([CGPoint], Ink, CGFloat)
        case fill([CGPoint], Ink)
        case dot(CGPoint, CGFloat, Ink)
        case label(CGPoint, String, CGFloat, Align, Ink, Bool)
    }

    let size: CGSize
    var shapes: [Shape] = []
    private(set) var centers: [CGPoint] = []
    private(set) var points: [CGPoint] = []
    private(set) var first = 0

    init(size: CGSize) { self.size = size }

    /// Use the selected range only. The data never runs a model calculation.
    mutating func plot(_ plot: ArtifactPlot, in bounds: CGRect) {
        let rect = bounds.insetBy(dx: 8, dy: 0)
        let x0 = rect.minX + 63, x1 = rect.maxX - 5
        let y0 = rect.minY + 32, y1 = rect.maxY - 51
        let low = plot.values.min() ?? 0, high = plot.values.max() ?? 0
        let spanY = high - low
        let narrow = spanY > 0 && spanY < max(abs(high), abs(low)) * 0.02
        let baseline = narrow ? plot.values.first ?? 0 : 0
        let pad = high == low ? max(1, abs(high) * 0.06) : spanY * 0.075
        let minY = low - baseline - pad, maxY = high - baseline + pad
        var yLabel = plot.unit.isEmpty ? plot.yAxis : "\(plot.yAxis) (\(plot.unit))"
        if narrow { yLabel = "Δ from \(exact(baseline)) · " + yLabel }
        label(rect.minX, rect.minY + 10, yLabel, rect.width, bold: true)
        var ticks = Set<String>()
        for i in 0...4 {
            let position = Double(i) / 4
            let y = y1 - position * (y1 - y0)
            let value = minY + position * (maxY - minY)
            let tick = String(format: "%.4g", value)
            if ticks.insert(tick).inserted {
                stroke(x0, y, x1, y, .rule)
                label(x0 - 7, y, tick, 61, 10, .right)
            }
        }
        first = plot.first
        let last = plot.values.count - 1
        guard last >= 0 else { return }
        for (i, value) in plot.values.enumerated() {
            let x = last == 0 ? (x0 + x1) / 2 : x0 + (x1 - x0) * Double(i) / Double(last)
            let y = y1 - (value - baseline - minY) / (maxY - minY) * (y1 - y0)
            points.append(CGPoint(x: x, y: y))
        }
        if last > 0 {
            let positions = points + [CGPoint(x: x1, y: y1), CGPoint(x: x0, y: y1)]
            shapes.append(.fill(positions, .shade))
            shapes.append(.stroke(points, .accent, 2))
        }
        if points.count <= 28 {
            for point in points { shapes.append(.dot(point, 2.8, .accent)) }
        }
        let pick = points[plot.index - first]
        stroke(pick.x, pick.y, pick.x, y1, .accent)
        shapes.append(.dot(pick, 6.5, .surface))
        shapes.append(.dot(pick, 5, .accent))
        let span = x1 - x0
        let intervals = min(last, max(1, Int(span / 112)))
        let spacing = span * CGFloat(last / max(1, intervals)) / CGFloat(max(1, last))
        for i in 0...intervals {
            let index = Int((Double(i * last) / Double(max(1, intervals))).rounded())
            let anchor: Align = last == 0 ? .center : index == 0 ? .left : index == last ? .right : .center
            let textWidth = last == 0 ? span : spacing * (anchor == .center ? 0.88 : 0.45)
            label(points[index].x, y1 + 13, plot.labels[index], textWidth, 11, anchor, keepEnd: true)
        }
        label((x0 + x1) / 2, y1 + 35, plot.xAxis, span, 12, .center, bold: true)
    }

    mutating func graph(_ graph: Artifact.Diagram, selected: Int, in bounds: CGRect) {
        let count = graph.nodes.count
        let showLabels = count <= 6
        let radius: CGFloat = count < 11 ? 17 : count < 18 ? 13 : 10
        let rx = bounds.width / 2 - (showLabels ? 55 : 22)
        let ry = bounds.height / 2 - (showLabels ? 50 : 22)
        for index in graph.nodes.indices {
            let angle = 2 * Double.pi * Double(index) / Double(count) - (count == 2 ? Double.pi : Double.pi / 2)
            centers.append(count == 1 ? CGPoint(x: bounds.midX, y: bounds.midY) :
                            CGPoint(x: bounds.midX + rx * CGFloat(cos(angle)), y: bounds.midY + ry * CGFloat(sin(angle))))
        }
        let connected = { (e: Artifact.Diagram.Edge) in e.from == selected || e.to == selected }
        for active in [false, true] {
            for edge in graph.edges where active == connected(edge) {
                let from = centers[edge.from], to = centers[edge.to]
                let alpha = atan2(to.y - from.y, to.x - from.x)
                let ink: Ink = active ? .accent : .line
                let width: CGFloat = active ? 2 : 1
                let tip = CGPoint(x: to.x - (radius + 2) * cos(alpha), y: to.y - (radius + 2) * sin(alpha))
                stroke(from.x, from.y, tip.x, tip.y, ink, width)
                for a in [alpha - 0.52, alpha + 0.52] {
                    stroke(tip.x, tip.y, tip.x - 6 * cos(a), tip.y - 6 * sin(a), ink, width)
                }
            }
        }
        for (index, point) in centers.enumerated() {
            let active = index == selected
            shapes.append(.dot(point, radius + 1.3, active ? .accent : .line))
            shapes.append(.dot(point, radius, active ? .accent : .surface))
            label(point.x, point.y, String(index + 1), radius * 2, count < 18 ? 12 : 10,
                  .center, active ? .white : .text, bold: true)
            if showLabels {
                let dy = point.y < bounds.midY ? -radius - 13 : radius + 13
                label(point.x, point.y + dy, graph.nodes[index].label, 96,
                      11, .center, active ? .accent : .text, bold: active)
            }
        }
    }

    func hit(_ position: CGPoint) -> Int? {
        if let i = points.indices.min(by: {abs(points[$0].x - position.x) < abs(points[$1].x - position.x)}) {
            return first + i
        }
        return centers.indices.filter { centers[$0].distance(position) < 24 }
            .min { centers[$0].distance(position) < centers[$1].distance(position) }
    }

    mutating func stroke(_ x: CGFloat, _ y: CGFloat, _ x2: CGFloat, _ y2: CGFloat, _ color: Ink, _ width: CGFloat = 1) {
        shapes.append(.stroke([CGPoint(x: x, y: y), CGPoint(x: x2, y: y2)], color, width))
    }

    mutating func label(_ x: CGFloat, _ y: CGFloat, _ text: String, _ width: CGFloat, _ size: CGFloat = 12,
                        _ align: Align = .left, _ color: Ink = .secondary, bold: Bool = false, keepEnd: Bool = false) {
        let line = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let font = CTFontCreateUIFontForLanguage(bold ? .emphasizedSystem : .system, size, nil)
            ?? CTFontCreateWithName("Helvetica" as CFString, size, nil)
        func fits(_ text: String) -> Bool {
            let attributes = [NSAttributedString.Key(kCTFontAttributeName as String): font]
            let textLine = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
            return CTLineGetTypographicBounds(textLine, nil, nil, nil) <= width
        }
        var clipped = line
        if !fits(line) {
            func shortened(_ count: Int) -> String {
                let end = keepEnd ? count / 2 : 0
                return String(line.prefix(count - end)) + "…" + String(line.suffix(end))
            }
            var low = 0, high = line.count
            while high - low > 1 {
                let middle = (low + high) / 2
                if fits(shortened(middle)) { low = middle } else { high = middle }
            }
            clipped = shortened(low)
        }
        shapes.append(.label(CGPoint(x: x, y: y), clipped, size, align, color, bold))
    }
}

private extension CGPoint {
    func distance(_ other: CGPoint) -> CGFloat { hypot(x - other.x, y - other.y) }
}

struct ArtifactPlot {
    let labels: [String]
    let values: [Double]
    let unit: String
    let xAxis: String
    let yAxis: String
    let first: Int
    let index: Int

    init(chart: Artifact.Chart, state s: Artifact.State) {
        labels = Array(chart.labels[s.start...s.end])
        values = Array(chart.series[s.series].values[s.start...s.end])
        unit = chart.unit
        xAxis = chart.xAxis
        yAxis = chart.yAxis
        first = s.start
        index = s.index
    }

    init(simulation sim: Artifact.Simulation, state s: Artifact.State) {
        labels = (0...sim.steps).map(String.init)
        values = (0...sim.steps).map { sim.result(s.tick, at: $0) }
        unit = sim.outputUnit
        xAxis = sim.xAxis
        yAxis = sim.yAxis
        first = 0
        index = s.index
    }
}

struct ArtifactGraphic: View {
    let drawing: ArtifactDrawing
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        Canvas { c, _ in
            for shape in drawing.shapes {
                switch shape {
                case .stroke(let points, let color, let width):
                    var path = Path()
                    path.addLines(points)
                    c.stroke(path, with: .color(color.color(dark: dark)),
                             style: StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round))
                case .fill(let points, let color):
                    var path = Path()
                    path.addLines(points)
                    path.closeSubpath()
                    c.fill(path, with: .color(color.color(dark: dark)))
                case .dot(let point, let r, let color):
                    let rect = CGRect(x: point.x - r, y: point.y - r, width: 2 * r, height: 2 * r)
                    c.fill(Path(ellipseIn: rect), with: .color(color.color(dark: dark)))
                case .label(let point, let text, let size, let align, let color, let bold):
                    let label = Text(verbatim: text).font(.system(size: size, weight: bold ? .semibold : .regular))
                        .foregroundColor(color.color(dark: dark))
                    c.draw(label, at: point, anchor: align == .center ? .center : align == .left ? .leading : .trailing)
                }
            }
        }
        .frame(width: drawing.size.width, height: drawing.size.height)
    }
}
