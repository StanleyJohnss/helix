import Foundation

/// Each revision contains either a self-contained web page or native data.
struct Artifact {
    enum Kind: String { case html, chart, diagram, simulation, mockup }

    enum Content {
        case html(Page), chart(Chart), diagram(Diagram), simulation(Simulation), mockup(Mockup)
    }

    struct Page {
        static let manifestLimit = 4 * 1024 * 1024
        static let stateLimit = 128 * 1024
        let html: String
        let css: String
        let js: String
    }

    struct Chart {
        struct Series {
            let name: String
            let values: [Double]
        }
        let labels: [String]
        let series: [Series]
        let unit: String
        let xAxis: String
        let yAxis: String
    }

    struct Diagram {
        struct Node {
            let label: String
            let detail: String
        }
        struct Edge: Hashable {
            let from: Int
            let to: Int
        }
        let nodes: [Node]
        let edges: [Edge]

        func links(_ node: Int, incoming: Bool) -> [Int] {
            edges.compactMap { edge in
                if incoming && edge.to == node { return edge.from }
                if !incoming && edge.from == node { return edge.to }
                return nil
            }
        }
    }

    struct Simulation {
        enum Formula: String { case linear, compound, projectile }
        let formula: Formula
        let parameter: String
        let unit: String
        let lower: Double
        let increment: Double
        let intervals: Int
        let initial: Int
        let base: Double
        let steps: Int
        let xAxis: String
        let yAxis: String
        let outputUnit: String

        func value(_ tick: Int) -> Double { lower + increment * Double(tick) }

        func result(_ tick: Int, at step: Int) -> Double {
            let t = Double(step)
            let p = value(tick)
            switch formula {
            case .linear: return base + p * t
            case .compound: return base * pow(1 + p / 100, t)
            case .projectile: return max(0, base + p * t - 4.905 * t * t)
            }
        }
    }

    struct Mockup {
        struct Field { let label: String, value: String }
        struct Action { let label: String, result: String }
        let fields: [Field]
        let actions: [Action]
    }

    /// View state belongs to this revision. It never changes the original data.
    struct State: Equatable {
        var series = 0
        var start = 0
        var end = 0
        var index = 0
        var node = 0
        var tick = 0
        var action: Int?
        var fields: [String] = []
        var pageJSON = Data("{}".utf8)
        var pageSelection = ""
    }

    let id: String
    let revision: Int
    let title: String
    let description: String
    let kind: Kind
    let content: Content
    let manifestJSON: Data
    let initial: State

    enum Invalid: Error {
        case manifest, state
    }

    init(_ envelope: [String: Any]) throws {
        let metadata: Set<String> = ["entrypoint", "resources", "state_version", "exports"]
        let manifest = try AValue(envelope["manifest"]).object(metadata.union(["type", "title", "description", "data"]))
        id = try AValue(envelope["artifact_id"]).text(128)
        revision = try AValue(envelope["revision"]).integer(1...Int(Int32.max))
        title = try manifest.text("title", 128)
        description = try manifest.text("description", 2048)
        guard let kind = Kind(rawValue: try manifest.text("type", 16)) else { throw Invalid.manifest }
        self.kind = kind
        manifestJSON = try AValue.encoded(manifest, limit: kind == .html ? Page.manifestLimit : 128 * 1024)
        let data = AValue(manifest["data"])
        var state = State()
        switch kind {
        case .html:
            let d = try data.object(["html", "css", "js"])
            content = try .html(Page(html: d.text("html", Page.manifestLimit),
                                     css: d.optional("css", Page.manifestLimit),
                                     js: d.optional("js", Page.manifestLimit)))
        case .chart:
            let d = try data.object(["labels", "series", "unit", "xAxis", "yAxis"])
            let labels = try d.array("labels", 1...512).map { try $0.text(80) }
            let count = labels.count
            let series = try d.array("series", 1...8).map { item in
                let s = try item.object(["name", "values"])
                return try Chart.Series(name: s.text("name", 80),
                                        values: s.array("values", count...count).map { try $0.number() })
            }
            state.end = count - 1
            state.index = state.end
            content = try .chart(Chart(labels: labels, series: series, unit: d.optional("unit", 32),
                                       xAxis: d.optional("xAxis", 80, "Period"),
                                       yAxis: d.optional("yAxis", 80, "Value")))
        case .diagram:
            let d = try data.object(["nodes", "edges"])
            // Swift compares canonical Unicode equivalents as equal. IDs are
            // opaque bytes in the service and the offline renderer.
            var ids: [Data: Int] = [:]
            let nodes = try d.array("nodes", 1...24).enumerated().map { index, item in
                let node = try item.object(["id", "label", "detail"])
                let id = try Data(node.text("id", 80).utf8)
                guard ids[id] == nil else { throw Invalid.manifest }
                ids[id] = index
                return try Diagram.Node(label: node.text("label", 80), detail: node.text("detail", 1024, empty: true))
            }
            let edges = try d.array("edges", 0...96).map { item in
                let edge = try item.object(["from", "to"])
                guard let from = ids[try Data(edge.text("from", 80).utf8)],
                      let to = ids[try Data(edge.text("to", 80).utf8)],
                      from != to else { throw Invalid.manifest }
                return Diagram.Edge(from: from, to: to)
            }
            guard Set(edges).count == edges.count else { throw Invalid.manifest }
            content = .diagram(Diagram(nodes: nodes, edges: edges))
        case .simulation:
            let d = try data.object(["parameter", "min", "max", "step", "initial", "base",
                                     "steps", "formula", "unit", "xAxis", "yAxis", "outputUnit"])
            let lo = try d.requiredNumber("min"), hi = try d.requiredNumber("max")
            let step = try d.requiredNumber("step"), value = try d.requiredNumber("initial")
            guard lo < hi, step > 0, lo + step > lo, (lo...hi).contains(value),
                  let formula = Simulation.Formula(rawValue: try d.text("formula", 32)) else { throw Invalid.manifest }
            let count = (hi - lo) / step
            let start = (value - lo) / step
            guard (1...1000).contains(count.rounded()), abs(count - count.rounded()) < 1e-7,
                  abs(start - start.rounded()) < 1e-7 else { throw Invalid.manifest }
            let projectile = formula == .projectile
            let sim = try Simulation(formula: formula, parameter: d.text("parameter", 80),
                                     unit: d.optional("unit", 32, projectile ? "m/s" : formula == .compound ? "%" : ""),
                                     lower: lo, increment: step, intervals: Int(count.rounded()),
                                     initial: Int(start.rounded()), base: d.requiredNumber("base"),
                                     steps: AValue(d["steps"]).integer(1...365),
                                     xAxis: d.optional("xAxis", 80, projectile ? "Seconds" : "Step"),
                                     yAxis: d.optional("yAxis", 80, projectile ? "Height" : "Value"),
                                     outputUnit: d.optional("outputUnit", 32, projectile ? "m" : ""))
            for tick in [0, sim.intervals] {
                guard abs(sim.result(tick, at: sim.steps)) <= 1e24 else { throw Invalid.manifest }
            }
            state.end = sim.steps
            state.tick = sim.initial
            state.index = sim.steps
            content = .simulation(sim)
        case .mockup:
            let d = try data.object(["fields", "actions"])
            let fields = try d.array("fields", 0...8).map { item in
                let f = try item.object(["label", "value"])
                return try Mockup.Field(label: f.text("label", 80), value: f.text("value", 512, empty: true))
            }
            let actions = try d.array("actions", 1...6).map { item in
                let a = try item.object(["label", "result"])
                return try Mockup.Action(label: a.text("label", 80), result: a.text("result", 1024))
            }
            state.fields = fields.map(\.value)
            content = .mockup(Mockup(fields: fields, actions: actions))
        }
        initial = state
        // Earlier local records omitted the service-generated metadata.
        if kind == .html || !metadata.isDisjoint(with: manifest.keys) {
            let entrypoint = kind == .html ? "webkit.html" : "native." + kind.rawValue
            guard manifest["entrypoint"] as? String == entrypoint,
                  (manifest["resources"] as? [Any])?.isEmpty == true,
                  (try? AValue(manifest["state_version"]).integer(1...1)) == 1,
                  manifest["exports"] as? [String] == formats.map(\.rawValue) else { throw Invalid.manifest }
        }
    }

    func restore(_ raw: [String: Any]) throws -> State {
        guard !raw.isEmpty else { return initial }
        _ = try AValue.encoded(raw, limit: kind == .html ? Page.stateLimit : 8192)
        guard (try? AValue(raw["version"]).integer(1...1)) == 1 else { throw Invalid.state }
        var result = initial
        switch content {
        case .html:
            _ = try AValue(raw).object(["version", "value", "selection"])
            guard let value = raw["value"] as? [String: Any] else { throw Invalid.state }
            result.pageJSON = try AValue.encoded(value, limit: Page.stateLimit)
            result.pageSelection = try raw.optional("selection", 512)
        case .chart(let chart):
            _ = try AValue(raw).object(["version", "series", "start", "end", "index"])
            result.series = try AValue(raw["series"]).integer(0...(chart.series.count - 1))
            result.start = try AValue(raw["start"]).integer(0...(chart.labels.count - 1))
            result.end = try AValue(raw["end"]).integer(result.start...(chart.labels.count - 1))
            result.index = try AValue(raw["index"]).integer(result.start...result.end)
        case .diagram(let diagram):
            _ = try AValue(raw).object(["version", "node"])
            result.node = try AValue(raw["node"]).integer(0...(diagram.nodes.count - 1))
        case .simulation(let sim):
            _ = try AValue(raw).object(["version", "tick", "index"])
            result.tick = try AValue(raw["tick"]).integer(0...sim.intervals)
            result.index = try AValue(raw["index"]).integer(0...sim.steps)
        case .mockup(let mockup):
            _ = try AValue(raw).object(["version", "action", "fields"])
            let count = mockup.fields.count
            result.fields = try raw.array("fields", count...count).map { try $0.text(512, empty: true) }
            if raw["action"] != nil {
                result.action = try AValue(raw["action"]).integer(0...(mockup.actions.count - 1))
            }
        }
        return result
    }

    func dictionary(_ s: State) -> [String: Any] {
        var value: [String: Any] = ["version": 1]
        switch content {
        case .html:
            value["value"] = try? JSONSerialization.jsonObject(with: s.pageJSON)
            if !s.pageSelection.isEmpty { value["selection"] = s.pageSelection }
        case .chart:
            value["series"] = s.series
            value["start"] = s.start
            value["end"] = s.end
            value["index"] = s.index
        case .diagram:
            value["node"] = s.node
        case .simulation:
            value["tick"] = s.tick
            value["index"] = s.index
        case .mockup:
            value["fields"] = s.fields
            if let action = s.action { value["action"] = action }
        }
        return value
    }

    func shareable(_ s: State) -> State {
        // An arbitrary page may mix editable fields and selections in the same object.
        if kind == .html { return initial }
        var copy = s
        copy.fields = initial.fields
        return copy
    }

    func selection(_ state: State) -> String {
        switch content {
        case .html: return state.pageSelection
        case .chart(let chart):
            let series = chart.series[state.series]
            let period = "\(chart.labels[state.start]) – \(chart.labels[state.end])"
            return "\(series.name) · \(period) · \(chart.labels[state.index]) = \(exact(series.values[state.index], chart.unit))"
        case .diagram(let diagram):
            let node = diagram.nodes[state.node]
            return node.label
        case .simulation(let sim):
            return "\(sim.parameter) = \(simulationValue(sim.value(state.tick), sim.unit)) · \(sim.xAxis) \(state.index) = \(simulationValue(sim.result(state.tick, at: state.index), sim.outputUnit))"
        case .mockup(let mockup):
            return state.action.map { mockup.actions[$0].label } ?? "Preview"
        }
    }
}

private struct AValue {
    let raw: Any?
    init(_ raw: Any?) { self.raw = raw }

    static func encoded(_ object: [String: Any], limit: Int) throws -> Data {
        guard JSONSerialization.isValidJSONObject(object) else { throw Artifact.Invalid.manifest }
        let data = try JSONSerialization.data(withJSONObject: object, options: [.withoutEscapingSlashes, .sortedKeys])
        guard data.count <= limit else { throw Artifact.Invalid.manifest }
        return data
    }

    func object(_ allowed: Set<String>) throws -> [String: Any] {
        guard let object = raw as? [String: Any], Set(object.keys).isSubset(of: allowed) else {
            throw Artifact.Invalid.manifest
        }
        return object
    }

    func number() throws -> Double {
        guard let n = raw as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
              abs(n.doubleValue) <= 1e12 else { throw Artifact.Invalid.manifest }
        return n.doubleValue
    }

    func integer(_ range: ClosedRange<Int>) throws -> Int {
        guard let n = Int(exactly: try number()), range.contains(n) else { throw Artifact.Invalid.manifest }
        return n
    }

    func text(_ max: Int, empty: Bool = false) throws -> String {
        guard let s = raw as? String, s.utf8.count <= max,
              empty || !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !s.unicodeScalars.contains(where: {
                  $0.value == 0xfffe || $0.value == 0xffff ||
                  ($0.properties.generalCategory == .control && ![9, 10, 13].contains($0.value))
              }) else { throw Artifact.Invalid.manifest }
        return s
    }
}

private extension Dictionary where Key == String, Value == Any {
    func array(_ name: String, _ range: ClosedRange<Int>) throws -> [AValue] {
        guard let values = self[name] as? [Any], range.contains(values.count) else { throw Artifact.Invalid.manifest }
        return values.map(AValue.init)
    }

    func text(_ name: String, _ max: Int, empty: Bool = false) throws -> String {
        try AValue(self[name]).text(max, empty: empty)
    }

    func optional(_ name: String, _ max: Int, _ fallback: String = "") throws -> String {
        self[name] == nil || self[name] is NSNull ? fallback : try text(name, max, empty: true)
    }

    func requiredNumber(_ name: String) throws -> Double { try AValue(self[name]).number() }
}

/// Swift's shortest round-tripping decimal, without an unnecessary decimal suffix.
func exact(_ value: Double, _ unit: String = "") -> String {
    let raw = String(value)
    let number = raw.hasSuffix(".0") ? String(raw.dropLast(2)) : raw
    return unit.isEmpty ? number : number + " " + unit
}

/// Trim floating-point noise on the slider. CSV retains the computed value.
func simulationValue(_ value: Double, _ unit: String) -> String {
    let number = String(format: "%.8g", value)
    return unit.isEmpty ? number : number + " " + unit
}
