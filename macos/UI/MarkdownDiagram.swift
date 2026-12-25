import SwiftUI

/// The Mermaid that models write most: flowcharts, states, sequences, pies
/// and XY charts. Anything else stays a code block.
enum MarkdownDiagram: Equatable {
    case flow(Flow)
    case sequence(Sequence)
    case chart(ChartData)

    struct Flow: Equatable {
        enum Shape { case box, round, pill, circle, diamond, hexagon, cylinder, dot }
        struct Node: Equatable { var id: String; var label: String; var shape: Shape }
        struct Edge: Equatable { var from: Int; var to: Int; var label = ""; var dashed = false; var thick = false; var head = true; var tail = false }
        var nodes: [Node] = []
        var edges: [Edge] = []
        var sideways = false
        var reversed = false
    }

    struct Sequence: Equatable {
        enum Step: Equatable {
            case message(from: Int, to: Int, text: String, dashed: Bool, open: Bool)
            case note(from: Int, to: Int, text: String)
            case open(String)
            case section(String)
            case close
        }
        var actors: [String] = []
        var steps: [Step] = []
    }

    struct ChartData: Equatable {
        struct Series: Equatable { var name: String; var values: [Double]; var line: Bool }
        var title = ""
        var pie = false
        var labels: [String] = []
        var series: [Series] = []
        var axis = ""
    }

    static func parse(_ source: String) -> MarkdownDiagram? {
        guard source.utf8.count <= 32_768 else { return nil }
        var lines = source.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("%%") }
        // Front matter can hold a title or settings.
        if lines.first == "---", let end = lines.dropFirst().firstIndex(of: "---") { lines.removeSubrange(0...end) }
        guard let first = lines.first else { return nil }
        let head = first.split(separator: " ").first.map(String.init) ?? ""
        let body = Array(lines.dropFirst())
        switch head.lowercased() {
        case "graph", "flowchart": return FlowParser.parse(first, body)
        case "statediagram", "statediagram-v2": return FlowParser.states(body)
        case "sequencediagram": return sequence(body)
        case "pie": return pie(first, body)
        case "xychart-beta", "xychart": return xy(first, body)
        default: return nil
        }
    }

    static func clean(_ text: some StringProtocol) -> String {
        var text = text.trimmingCharacters(in: .whitespaces)
        if text.count > 1, text.hasPrefix("\""), text.hasSuffix("\"") { text = String(text.dropFirst().dropLast()) }
        text = text.replacingOccurrences(of: "<br\\s*/?>", with: "\n", options: [.regularExpression, .caseInsensitive])
            .replacingOccurrences(of: "</?(?:b|i|strong|em|u|small|code)>", with: "", options: [.regularExpression, .caseInsensitive])
        for (name, value) in ["#quot;": "\"", "&quot;": "\"", "&amp;": "&", "&lt;": "<", "&gt;": ">", "&nbsp;": " ", "\\n": "\n", "**": "", "`": ""] {
            text = text.replacingOccurrences(of: name, with: value)
        }
        return String(text.prefix(240))
    }

    // MARK: Flowcharts

    private enum FlowParser {
        static let shapes: [(open: String, close: String, shape: Flow.Shape)] = [
            ("(((", ")))", .circle), ("((", "))", .circle), ("([", "])", .pill), ("[[", "]]", .box), ("[(", ")]", .cylinder), ("{{", "}}", .hexagon),
            ("[/", "/]", .box), ("[\\", "\\]", .box), ("[/", "\\]", .box), ("[\\", "/]", .box), ("[", "]", .box), ("(", ")", .round), ("{", "}", .diamond), (">", "]", .box)
        ]
        // A label ends on a visible character and a dotted arrow starts at the
        // first of its dots, so long runs of spaces or dots are read once.
        static let link = try! NSRegularExpression(pattern:
            #"^\s*(<|x|o)?(?:(--|==|-\.)\s*([^\s>|.=-](?:[^|]*?[^\s|])??)\s*(-{2,}|={2,}|(?<!\.)\.++-)(>|x(?=\s)|o(?=\s))?|(-{2,}|={2,}|-\.+-)(>|x(?=\s)|o(?=\s))?)\s*(?:\|([^|]*)\|)?\s*"#)

        static func parse(_ first: String, _ body: [String]) -> MarkdownDiagram? {
            var flow = Flow()
            let opening = statements(first)
            let words = opening[0].split(separator: " ").map(String.init)
            let direction = words.count > 1 ? words[1].uppercased() : "TD"
            flow.sideways = direction == "LR" || direction == "RL"
            flow.reversed = direction == "RL" || direction == "BT"
            var index: [String: Int] = [:]
            let rest = (words.count > 2 ? [words[2...].joined(separator: " ")] : []) + opening.dropFirst()
            let ignored = ["subgraph", "end", "classdef", "class", "style", "linkstyle", "click", "direction", "acctitle", "accdescr"]
            for line in (rest + body).flatMap(statements) {
                let head = line.split(whereSeparator: { $0 == " " || $0 == ":" }).first?.lowercased() ?? ""
                if ignored.contains(head) { continue }
                var text = Substring(line)
                guard var left = group(&text, &flow, &index) else { return nil }
                while !text.trimmingCharacters(in: .whitespaces).isEmpty {
                    let piece = String(text)
                    guard let match = link.firstMatch(in: piece, range: NSRange(piece.startIndex..., in: piece)) else { return nil }
                    func part(_ i: Int) -> String? { Range(match.range(at: i), in: piece).map { String(piece[$0]) } }
                    text = Substring(piece[Range(match.range, in: piece)!.upperBound...])
                    guard let right = group(&text, &flow, &index) else { return nil }
                    let line = part(2) ?? part(6) ?? "", arrow = part(5) ?? part(7)
                    guard flow.edges.count + left.count * right.count <= 120 else { return nil }
                    for a in left {
                        for b in right {
                            flow.edges.append(.init(from: a, to: b, label: clean(part(8) ?? part(3) ?? ""), dashed: line.hasPrefix("-."),
                                                    thick: line.hasPrefix("=="), head: arrow != nil, tail: part(1) != nil))
                        }
                    }
                    left = right
                }
                guard flow.nodes.count <= 60, flow.edges.count <= 120 else { return nil }
            }
            return flow.nodes.isEmpty ? nil : .flow(flow)
        }

        /// A semicolon separates statements outside of labels.
        static func statements(_ line: String) -> [String] {
            var result = [""], quoted = false, depth = 0
            for c in line {
                if c == "\"" { quoted.toggle() }
                if "[({".contains(c) { depth += 1 }
                if "])}".contains(c) { depth -= 1 }
                if c == ";", !quoted, depth <= 0 { result.append("") } else { result[result.count - 1].append(c) }
            }
            return result.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        }

        static func group(_ text: inout Substring, _ flow: inout Flow, _ index: inout [String: Int]) -> [Int]? {
            var result: [Int] = []
            repeat {
                text = text.drop { $0 == " " || $0 == "&" }
                var id = ""
                while let c = text.first, c.isLetter || c.isNumber || c == "_" || c == "." ||
                        (c == "-" && !text.hasPrefix("--") && !text.hasPrefix("-.") && text.dropFirst().first.map { $0.isLetter || $0.isNumber } == true) {
                    id.append(c)
                    text.removeFirst()
                }
                guard !id.isEmpty, result.count < 60 else { return nil }
                var label: String?, shape = Flow.Shape.box
                for item in shapes where text.hasPrefix(item.open) {
                    let inner = text.dropFirst(item.open.count)
                    // Brackets in a quoted label belong to the label.
                    var from = inner.startIndex
                    if inner.first == "\"", let quote = inner.dropFirst().firstIndex(of: "\"") { from = quote }
                    guard let end = inner.range(of: item.close, range: from..<inner.endIndex) else { continue }
                    label = clean(inner[..<end.lowerBound])
                    shape = item.shape
                    text = inner[end.upperBound...]
                    break
                }
                if text.hasPrefix(":::") { text = text.dropFirst(3).drop { $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" } }
                if let known = index[id] {
                    if let label { flow.nodes[known].label = label; flow.nodes[known].shape = shape }
                    result.append(known)
                } else {
                    index[id] = flow.nodes.count
                    result.append(flow.nodes.count)
                    flow.nodes.append(.init(id: id, label: label ?? id, shape: shape))
                }
                text = text.drop { $0 == " " }
            } while text.first == "&"
            return result
        }

        static func states(_ body: [String]) -> MarkdownDiagram? {
            var flow = Flow()
            var index: [String: Int] = [:]
            func node(_ name: String, end: Bool) -> Int {
                let dot = name == "[*]", key = dot ? (end ? "[*]end" : "[*]") : name
                if let known = index[key] { return known }
                index[key] = flow.nodes.count
                flow.nodes.append(.init(id: key, label: dot ? "" : name, shape: dot ? .dot : .round))
                return flow.nodes.count - 1
            }
            for line in body {
                if line.hasPrefix("direction") { flow.sideways = line.hasSuffix("LR"); continue }
                if let arrow = line.range(of: "-->") {
                    let rest = line[arrow.upperBound...].split(separator: ":", maxSplits: 1)
                    guard let target = rest.first else { return nil }
                    let from = node(line[..<arrow.lowerBound].trimmingCharacters(in: .whitespaces), end: false)
                    let to = node(target.trimmingCharacters(in: .whitespaces), end: true)
                    flow.edges.append(.init(from: from, to: to, label: rest.count > 1 ? clean(rest[1]) : ""))
                } else if line.hasPrefix("state "), let name = line.range(of: " as "),
                          name.lowerBound >= line.index(line.startIndex, offsetBy: 6) {
                    let id = node(line[name.upperBound...].trimmingCharacters(in: .whitespaces), end: false)
                    flow.nodes[id].label = clean(line[line.index(line.startIndex, offsetBy: 6)..<name.lowerBound])
                } else if let colon = line.firstIndex(of: ":") {
                    let id = node(line[..<colon].trimmingCharacters(in: .whitespaces), end: false)
                    flow.nodes[id].label = clean(line[line.index(after: colon)...])
                } else if line.contains("{") || line == "}" || line.hasPrefix("note") || line == "--" { return nil }
            }
            return flow.edges.isEmpty || flow.nodes.count > 60 ? nil : .flow(flow)
        }
    }

    // MARK: Sequences

    private static let arrows = [("-->>", true, false), ("->>", false, false), ("--x", true, false), ("-x", false, false), ("--)", true, true), ("-)", false, true), ("-->", true, true), ("->", false, true)]

    private static func sequence(_ body: [String]) -> MarkdownDiagram? {
        var result = Sequence()
        var index: [String: Int] = [:]
        func actor(_ name: some StringProtocol) -> Int {
            let name = name.trimmingCharacters(in: CharacterSet(charactersIn: " +-"))
            if let known = index[name] { return known }
            index[name] = result.actors.count
            result.actors.append(clean(name))
            return result.actors.count - 1
        }
        var depth = 0
        for line in body {
            let words = line.split(separator: " ", maxSplits: 1).map(String.init)
            let head = words[0].lowercased(), rest = words.count > 1 ? words[1] : ""
            switch head {
            case "participant", "actor", "create":
                let parts = (head == "create" ? rest.split(separator: " ", maxSplits: 1).last.map(String.init) ?? "" : rest).components(separatedBy: " as ")
                let id = actor(parts[0])
                if parts.count > 1 { result.actors[id] = clean(parts[1]) }
                continue
            case "loop", "alt", "opt", "par", "critical", "break", "rect":
                depth += 1
                result.steps.append(.open(head == "rect" ? "" : clean(head == "alt" || head == "par" ? rest : "\(head.capitalized) \(rest)")))
                continue
            case "else", "and", "option": result.steps.append(.section(clean(rest.isEmpty ? head.capitalized : rest))); continue
            case "end":
                if depth > 0 { depth -= 1; result.steps.append(.close) }
                continue
            case "activate", "deactivate", "autonumber", "title", "box", "destroy", "links", "link": continue
            case "note":
                guard let colon = rest.firstIndex(of: ":") else { continue }
                var place = String(rest[..<colon])
                for word in ["over ", "left of ", "right of "] where place.lowercased().hasPrefix(word) { place = String(place.dropFirst(word.count)) }
                let ids = place.split(separator: ",").map { actor($0) }
                if let a = ids.min(), let b = ids.max() { result.steps.append(.note(from: a, to: b, text: clean(rest[rest.index(after: colon)...]))) }
                continue
            default: break
            }
            guard let (range, arrow) = arrows.lazy.compactMap({ item in line.range(of: item.0).map { ($0, item) } }).first else { return nil }
            let target = line[range.upperBound...].split(separator: ":", maxSplits: 1)
            guard let to = target.first else { return nil }
            let from = actor(line[..<range.lowerBound])
            result.steps.append(.message(from: from, to: actor(to), text: target.count > 1 ? clean(target[1]) : "", dashed: arrow.1, open: arrow.2))
        }
        while depth > 0 { result.steps.append(.close); depth -= 1 }
        guard (1...12).contains(result.actors.count), (1...120).contains(result.steps.count) else { return nil }
        return .sequence(result)
    }

    // MARK: Charts

    /// Swift also reads "inf", "nan" and numbers that overflow an axis.
    private static func drawable(_ value: Double) -> Bool { value.isFinite && abs(value) <= 1e100 }

    private static func pie(_ first: String, _ body: [String]) -> MarkdownDiagram? {
        var data = ChartData(pie: true)
        if let title = first.range(of: "title ") { data.title = clean(first[title.upperBound...]) }
        var values: [Double] = []
        for line in body {
            if line.hasPrefix("title ") { data.title = clean(line.dropFirst(6)); continue }
            guard let colon = line.lastIndex(of: ":"), let value = Double(line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)), value >= 0 else { continue }
            data.labels.append(clean(line[..<colon]))
            values.append(value)
        }
        guard (1...24).contains(values.count), values.allSatisfy(drawable), values.reduce(0, +) > 0 else { return nil }
        data.series = [.init(name: "", values: values, line: false)]
        return .chart(data)
    }

    private static func xy(_ first: String, _ body: [String]) -> MarkdownDiagram? {
        var data = ChartData()
        func list(_ line: String) -> [String]? {
            guard let a = line.firstIndex(of: "["), let b = line.lastIndex(of: "]"), a < b else { return nil }
            return line[line.index(after: a)..<b].split(separator: ",").map { clean($0) }
        }
        func name(_ line: String, _ word: String) -> String {
            let text = line.dropFirst(word.count).trimmingCharacters(in: .whitespaces)
            if text.hasPrefix("\"") { return String(text.dropFirst().prefix { $0 != "\"" }) }
            return String(text.prefix { $0 != "[" && !$0.isNumber }).trimmingCharacters(in: .whitespaces)
        }
        for line in body {
            if line.hasPrefix("title") { data.title = clean(line.dropFirst(5)) }
            else if line.hasPrefix("x-axis") { data.labels = list(line) ?? [] }
            else if line.hasPrefix("y-axis") { data.axis = name(line, "y-axis") }
            else if line.hasPrefix("bar") || line.hasPrefix("line") {
                let word = line.hasPrefix("bar") ? "bar" : "line"
                guard let values = list(line)?.map({ Double($0) }), values.allSatisfy({ $0.map(drawable) == true }) else { return nil }
                data.series.append(.init(name: name(line, word), values: values.compactMap { $0 }, line: word == "line"))
            }
        }
        let count = data.series.map(\.values.count).max() ?? 0
        guard (1...200).contains(count), data.series.count <= 8 else { return nil }
        while data.labels.count < count { data.labels.append("\(data.labels.count + 1)") }
        return .chart(data)
    }
}

// MARK: Layout

/// Layers, then order, then positions, as in most tools for directed graphs.
struct FlowLayout {
    struct Route { let edge: Int; let points: [CGPoint] }
    var frames: [CGRect] = []
    var routes: [Route] = []
    var labels: [Int: CGPoint] = [:]
    var size = CGSize.zero

    init(_ flow: MarkdownDiagram.Flow, sideways: Bool, measure: (MarkdownDiagram.Flow.Node) -> CGSize, label: (String) -> CGSize) {
        let count = flow.nodes.count
        let sizes = flow.nodes.map(measure)
        func across(_ size: CGSize) -> CGFloat { sideways ? size.height : size.width }
        func along(_ size: CGSize) -> CGFloat { sideways ? size.width : size.height }

        // Turn around the edges that close a cycle.
        var out = Array(repeating: [Int](), count: count)
        for edge in flow.edges where edge.from != edge.to { out[edge.from].append(edge.to) }
        var state = Array(repeating: 0, count: count), back = Set<[Int]>()
        func visit(_ node: Int) {
            state[node] = 1
            for next in out[node] {
                if state[next] == 0 { visit(next) } else if state[next] == 1 { back.insert([node, next]) }
            }
            state[node] = 2
        }
        let targets = Set(flow.edges.map(\.to))
        for node in 0..<count where !targets.contains(node) && state[node] == 0 { visit(node) }
        for node in 0..<count where state[node] == 0 { visit(node) }
        let links = flow.edges.map { back.contains([$0.from, $0.to]) ? ($0.to, $0.from) : ($0.from, $0.to) }

        var layer = Array(repeating: 0, count: count)
        for _ in 0..<max(1, count) {
            var moved = false
            for (a, b) in links where a != b && layer[b] < layer[a] + 1 { layer[b] = layer[a] + 1; moved = true }
            if !moved { break }
        }
        // Bring a source next to its first target.
        for node in 0..<count where !links.contains(where: { $0.1 == node && $0.0 != node }) {
            if let next = links.filter({ $0.0 == node && $0.1 != node }).map({ layer[$0.1] }).min() { layer[node] = next - 1 }
        }

        // Long edges pass through a point in each layer between their ends.
        var slot: [(layer: Int, width: CGFloat)] = (0..<count).map { (layer[$0], across(sizes[$0])) }
        var chains: [[Int]] = []
        var segments: [(Int, Int)] = []
        for (a, b) in links {
            var chain = [a]
            if a != b {
                for level in layer[a] + 1..<max(layer[a] + 1, layer[b]) { slot.append((level, 10)); chain.append(slot.count - 1) }
                chain.append(b)
                segments.append(contentsOf: zip(chain, chain.dropFirst()))
            }
            chains.append(chain)
        }
        let depth = (slot.map(\.layer).max() ?? 0) + 1
        var rows = Array(repeating: [Int](), count: depth)
        for item in slot.indices { rows[slot[item].layer].append(item) }
        var up = Array(repeating: [Int](), count: slot.count), down = up
        for (a, b) in segments { down[a].append(b); up[b].append(a) }

        var place = Array(repeating: 0.0, count: slot.count)
        func number() { for row in rows { for (i, item) in row.enumerated() { place[item] = Double(i) } } }
        func crossings() -> Int {
            var total = 0
            for level in 0..<max(0, depth - 1) {
                let lines = rows[level].flatMap { a in down[a].map { (place[a], place[$0]) } }
                for i in lines.indices { for j in lines.indices.dropFirst(i + 1) where (lines[i].0 - lines[j].0) * (lines[i].1 - lines[j].1) < 0 { total += 1 } }
            }
            return total
        }
        number()
        var best = rows, fewest = crossings()
        for round in 0..<12 where fewest > 0 {
            let levels = round % 2 == 0 ? Array(rows.indices) : rows.indices.reversed()
            for level in levels {
                let near = round % 2 == 0 ? up : down
                let keys = Dictionary(uniqueKeysWithValues: rows[level].map { item in
                    (item, near[item].isEmpty ? place[item] : near[item].map { place[$0] }.reduce(0, +) / Double(near[item].count))
                })
                rows[level] = rows[level].enumerated().sorted { (keys[$0.element]!, $0.offset) < (keys[$1.element]!, $1.offset) }.map(\.element)
                for (i, item) in rows[level].enumerated() { place[item] = Double(i) }
            }
            let now = crossings()
            if now < fewest { fewest = now; best = rows }
        }
        rows = best

        // Pull each item to the middle of its neighbors, keeping the order.
        let gap: CGFloat = sideways ? 18 : 24
        var x = Array(repeating: CGFloat(0), count: slot.count)
        for row in rows {
            var at: CGFloat = 0
            for item in row { x[item] = at + slot[item].width / 2; at += slot[item].width + gap }
        }
        for round in 0..<24 {
            for level in round % 2 == 0 ? Array(rows.indices) : rows.indices.reversed() {
                let row = rows[level]
                var wish = row.map { item -> CGFloat in
                    let near = up[item] + down[item]
                    return near.isEmpty ? x[item] : near.map { x[$0] }.reduce(0, +) / CGFloat(near.count)
                }
                // Resolve overlaps from both sides and take the middle.
                var right = wish, left = wish
                for i in row.indices.dropFirst() { right[i] = max(right[i], right[i - 1] + (slot[row[i - 1]].width + slot[row[i]].width) / 2 + gap) }
                for i in row.indices.dropLast().reversed() { left[i] = min(left[i], left[i + 1] - (slot[row[i + 1]].width + slot[row[i]].width) / 2 - gap) }
                for i in row.indices { wish[i] = (right[i] + left[i]) / 2; x[row[i]] = wish[i] }
            }
        }
        let low = slot.indices.map { x[$0] - slot[$0].width / 2 }.min() ?? 0
        let high = slot.indices.map { x[$0] + slot[$0].width / 2 }.max() ?? 0

        var tops: [CGFloat] = [], heights: [CGFloat] = [], y: CGFloat = 0
        for level in 0..<depth {
            let height = rows[level].filter { $0 < count }.map { along(sizes[$0]) }.max() ?? 0
            let widest = flow.edges.indices.filter { !flow.edges[$0].label.isEmpty && links[$0].0 != links[$0].1 && layer[links[$0].0] == level }
                .map { along(label(flow.edges[$0].label)) }.max() ?? 0
            tops.append(y)
            heights.append(height)
            y += height + max(34, widest + 26)
            if level == depth - 1 { y = tops[level] + height }
        }
        func point(_ across: CGFloat, _ along: CGFloat) -> CGPoint {
            let along = flow.reversed ? y - along : along
            return sideways ? CGPoint(x: along, y: across - low) : CGPoint(x: across - low, y: along)
        }
        for node in 0..<count {
            let center = point(x[node], tops[layer[node]] + heights[layer[node]] / 2)
            frames.append(CGRect(x: center.x - sizes[node].width / 2, y: center.y - sizes[node].height / 2, width: sizes[node].width, height: sizes[node].height))
        }
        size = sideways ? CGSize(width: y, height: high - low) : CGSize(width: high - low, height: y)
        for (index, chain) in chains.enumerated() {
            guard chain.count > 1 else {
                // A loop at one node leaves on its right side.
                let frame = frames[chain[0]]
                routes.append(Route(edge: index, points: [CGPoint(x: frame.maxX, y: frame.midY - 7), CGPoint(x: frame.maxX + 22, y: frame.midY), CGPoint(x: frame.maxX, y: frame.midY + 7)]))
                size.width = max(size.width, frame.maxX + 24)
                continue
            }
            var points: [CGPoint] = []
            for (i, item) in chain.enumerated() {
                let level = slot[item].layer, start = tops[level], inset = item < count ? (heights[level] - along(sizes[item])) / 2 : 0
                if i > 0 { points.append(point(x[item], start + inset)) }
                if i < chain.count - 1 { points.append(point(x[item], start + heights[level] - inset)) }
            }
            if back.contains([flow.edges[index].from, flow.edges[index].to]) { points.reverse() }
            routes.append(Route(edge: index, points: points))
            if !flow.edges[index].label.isEmpty {
                let middle = points.count / 2
                labels[index] = CGPoint(x: (points[middle - 1].x + points[middle].x) / 2, y: (points[middle - 1].y + points[middle].y) / 2)
            }
        }
    }
}
