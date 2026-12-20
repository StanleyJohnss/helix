import AppKit
import SwiftUI
import UniformTypeIdentifiers
import WebKit

enum ArtifactFormat: String {
    case html, png, svg, csv

    var contentType: UTType {
        switch self {
        case .html: .html
        case .png: .png
        case .svg: .svg
        case .csv: .commaSeparatedText
        }
    }

    var label: String {
        switch self {
        case .html: "Interactive HTML"
        case .png: "PNG image"
        case .svg: "SVG image"
        case .csv: "Selected data as CSV"
        }
    }
}

extension Artifact {
    var formats: [ArtifactFormat] {
        switch content {
        case .chart, .simulation: [.html, .png, .svg, .csv]
        case .diagram: [.html, .png, .svg]
        case .mockup, .html: [.html, .png]
        }
    }

    @MainActor
    func save(_ format: ArtifactFormat, _ state: State, web: WKWebView?) async throws {
        let panel = NSSavePanel()
        panel.title = "Export \(format.label)"
        panel.allowedContentTypes = [format.contentType]
        panel.nameFieldStringValue = "Helix-\(kind.rawValue).\(format.rawValue)"
        panel.message = switch (kind, format) {
        case (.html, .html): "Save the original interactive page. Your local edits stay in Helix."
        case (.html, .png): "Save an image of the visible preview, including your edits."
        case (.mockup, _): "The preview includes the original sample values. Your edits stay in Helix."
        case (_, .html): "The interactive file includes all the data in this view, including unselected values."
        default: "Save the current selection."
        }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        try await exported(format, state, web: web).write(to: url, options: .atomic)
    }

    @MainActor
    func exported(_ format: ArtifactFormat, _ viewState: State, web: WKWebView? = nil) async throws -> Data {
        guard formats.contains(format) else { throw Invalid.manifest }
        let state = shareable(viewState)
        switch format {
        case .csv: return try Data(csv(state).utf8)
        case .html: return try Data(html(state).utf8)
        case .svg: return Data(snapshot(state).svg(title: title, description: description).utf8)
        case .png:
            if kind == .html {
                guard let web else { throw Invalid.manifest }
                let image = try await web.takeSnapshot(configuration: nil)
                guard let data = image.tiffRepresentation,
                      let bytes = NSBitmapImageRep(data: data)?.representation(using: .png, properties: [:])
                else { throw Invalid.manifest }
                return bytes
            }
            let drawing = snapshot(state)
            let renderer = ImageRenderer(content: ArtifactGraphic(drawing: drawing)
                .background(.white).environment(\.colorScheme, .light))
            renderer.scale = 2
            guard let image = renderer.cgImage,
                  let bytes = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
            else { throw Invalid.manifest }
            return bytes
        }
    }

    private func csv(_ state: State) throws -> String {
        let rows: [String]
        switch content {
        case .chart(let chart):
            let series = chart.series[state.series]
            let heading = chart.unit.isEmpty ? series.name : "\(series.name) (\(chart.unit))"
            rows = [csvText(chart.xAxis) + "," + csvText(heading)] + (state.start...state.end).map {
                csvText(chart.labels[$0]) + "," + exact(series.values[$0])
            }
        case .simulation(let sim):
            let heading = sim.outputUnit.isEmpty ? sim.yAxis : "\(sim.yAxis) (\(sim.outputUnit))"
            let parameter = sim.unit.isEmpty ? sim.parameter : "\(sim.parameter) (\(sim.unit))"
            let columns = [sim.xAxis, parameter, heading].map(csvText).joined(separator: ",")
            rows = [columns] + (0...sim.steps).map {
                "\($0),\(exact(sim.value(state.tick))),\(exact(sim.result(state.tick, at: $0)))"
            }
        default: throw Invalid.manifest
        }
        return rows.joined(separator: "\r\n") + "\r\n"
    }

    private func snapshot(_ state: State) -> ArtifactDrawing {
        let width: CGFloat = 900
        let height: CGFloat = switch content {
        case .html: 0 // Page exports use the live WebKit snapshot.
        case .chart, .simulation: 528
        case .diagram(let g): 560 + CGFloat((g.nodes.count + 1) / 2) * 28
        case .mockup(let m): 218 + CGFloat(m.fields.count + m.actions.count) * 41
        }
        var page = ArtifactDrawing(size: CGSize(width: width, height: height))
        let margin: CGFloat = 36
        let span = width - 2 * margin
        page.label(margin, 42, title, span, 24, .left, .text, bold: true)
        page.label(margin, 76, description, span, 14)
        page.label(margin, 112, selection(state), span, 15, .left, .accent, bold: true)
        let rect = CGRect(x: margin, y: 148, width: span, height: 345)
        switch content {
        case .html: break
        case .chart(let chart):
            page.plot(ArtifactPlot(chart: chart, state: state), in: rect)
        case .simulation(let sim):
            page.plot(ArtifactPlot(simulation: sim, state: state), in: rect)
        case .diagram(let graph):
            page.graph(graph, selected: state.node, in: rect)
            page.label(margin, 510, graph.nodes[state.node].detail, span, 14, .left, .text)
            for (i, node) in graph.nodes.enumerated() {
                let left = margin + CGFloat(i % 2) * span / 2
                page.label(left, 546 + CGFloat(i / 2) * 28, "\(i + 1). \(node.label)", span / 2, 13,
                           .left, state.node == i ? .accent : .secondary, bold: state.node == i)
            }
        case .mockup(let mockup):
            var y: CGFloat = 148
            for field in mockup.fields {
                page.stroke(margin, y - 19, width - margin, y - 19, .rule)
                page.label(margin, y, field.label, span * 0.33, 14)
                page.label(margin + span * 0.35, y, field.value, span * 0.65, 14, .left, .text)
                y += 41
            }
            for (i, action) in mockup.actions.enumerated() {
                page.stroke(margin, y - 19, width - margin, y - 19, .rule)
                page.label(margin, y, action.label, span * 0.33, 14, .left, .accent, bold: state.action == i)
                if state.action == i {
                    page.label(margin + span * 0.35, y, action.result, span * 0.65, 14, .left, .text)
                }
                y += 41
            }
            page.label(margin, y + 24, "Interactive preview · Sample values", span, 13)
        }
        return page
    }
}

/// Quote all text columns. A CSV parser removes the double quotes, so dangerous
/// formula prefixes must also be neutralized inside each cell.
private func csvText(_ input: String) -> String {
    let clean = input.precomposedStringWithCompatibilityMapping
        .unicodeScalars.drop { $0.properties.isWhitespace || $0.properties.isDefaultIgnorableCodePoint }
    let suspicious = clean.first.map { "=+-@".unicodeScalars.contains($0) } == true
    let prefix = suspicious || input.hasPrefix("\t") || input.hasPrefix("\n") || input.hasPrefix("\r") ? "'" : ""
    return "\"" + prefix + input.replacingOccurrences(of: "\"", with: "\"\"") + "\""
}

func artifactEscaped(_ s: String) -> String {
    s.replacingOccurrences(of: "&", with: "&amp;")
        .replacingOccurrences(of: "<", with: "&lt;")
        .replacingOccurrences(of: ">", with: "&gt;")
        .replacingOccurrences(of: "\"", with: "&quot;")
        .replacingOccurrences(of: "'", with: "&#39;")
}

private extension ArtifactDrawing {
    func svg(title: String, description: String) -> String {
        func hex(_ ink: Ink) -> String { String(format: "#%06X", ink.rgb) }
        func xy(_ points: [CGPoint]) -> String { points.map { "\($0.x),\($0.y)" }.joined(separator: " ") }
        let marks = shapes.map { shape -> String in
            switch shape {
            case .stroke(let p, let c, let w):
                return "<polyline points=\"\(xy(p))\" fill=\"none\" stroke=\"\(hex(c))\" stroke-width=\"\(w)\"/>"
            case .fill(let p, let c):
                return "<polygon points=\"\(xy(p))\" fill=\"\(hex(c))\"/>"
            case .dot(let p, let r, let c):
                return "<circle cx=\"\(p.x)\" cy=\"\(p.y)\" r=\"\(r)\" fill=\"\(hex(c))\"/>"
            case .label(let p, let text, let size, let align, let color, let bold):
                let anchor = align == .center ? "middle" : align == .left ? "start" : "end"
                return """
                <text x="\(p.x)" y="\(p.y)" font-size="\(size)" fill="\(hex(color))" text-anchor="\(anchor)" \
                dominant-baseline="central" font-weight="\(bold ? 600 : 400)">\(artifactEscaped(text))</text>
                """
            }
        }
        return """
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 \(size.width) \(size.height)" \
        font-family="system-ui,sans-serif" stroke-linejoin="round" stroke-linecap="round">
        <title>\(artifactEscaped(title))</title><desc>\(artifactEscaped(description))</desc>
        <rect width="100%" height="100%" fill="#fff"/>
        \(marks.joined(separator: "\n"))
        </svg>
        """
    }
}
