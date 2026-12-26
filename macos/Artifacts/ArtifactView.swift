import SwiftUI

/// One controller per artifact revision. Inline and expanded content share it.
/// Only the surrounding chat can submit a follow-up, never a rendered control.
struct ArtifactView: View {
    let artifact: [String: Any]
    let onFollowUp: (String) -> Void
    @StateObject private var model: ArtifactController
    @State private var expanded = false
    /// Offers to open the object beside the chat, given the artifact as it is now.
    private var onDock: (([String: Any]) -> Void)?
    private var docked = false

    init(artifact: [String: Any], onState: @escaping ([String: Any]) -> Void,
         onFollowUp: @escaping (String) -> Void, onDock: (([String: Any]) -> Void)? = nil) {
        self.artifact = artifact
        self.onFollowUp = onFollowUp
        self.onDock = onDock
        _model = StateObject(wrappedValue: ArtifactController(artifact, save: onState))
    }

    private init(artifact: [String: Any], model: ArtifactController, onFollowUp: @escaping (String) -> Void) {
        self.artifact = artifact
        self.onFollowUp = onFollowUp
        docked = true
        _model = StateObject(wrappedValue: model)
    }

    /// A side panel keeps its own model. Recreate an evicted page from the
    /// latest saved state, with the same isolation as in the chat.
    static func panel(artifact: [String: Any], onState: @escaping ([String: Any]) -> Void,
                      onFollowUp: @escaping (String) -> Void)
        -> (view: () -> AnyView, live: () -> Bool, wake: () -> Void, park: () -> Bool) {
        let model = ArtifactController(artifact, save: onState)
        return ({ AnyView(ArtifactView(artifact: artifact, model: model, onFollowUp: onFollowUp)) },
                { model.browser != nil },
                { if model.document?.kind == .html, model.browser == nil { model.reloadPage() } },
                { model.park() })
    }

    var body: some View {
        if docked {
            Group {
                if let doc = model.document { panel(doc, large: true) }
                else { fallback }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .onAppear { model.browser?.showExpanded(true) }
            .onDisappear { model.pause() }
        } else {
            inline
        }
    }

    private var inline: some View {
        Group {
            if let doc = model.document {
                panel(doc, large: false)
                    .onChange(of: expanded) { _, showing in model.browser?.showExpanded(showing) }
                    .sheet(isPresented: $expanded) {
                        let panel = panel(doc, large: true)
                            .frame(minWidth: 460, idealWidth: 880, maxWidth: .infinity,
                                   minHeight: 360, idealHeight: 650, maxHeight: .infinity)
                            .background(Color(nsColor: .windowBackgroundColor))
                        if #available(macOS 15, *), doc.kind == .html {
                            panel.presentationSizing(.fitted)
                        } else {
                            panel
                        }
                    }
            } else {
                fallback
            }
        }
        .background(Color.primary.opacity(0.022), in: HelixShape(14))
        .overlay(HelixShape(14).stroke(Color.primary.opacity(0.13)))
        .onDisappear { model.pause() }
    }

    private func panel(_ doc: Artifact, large: Bool) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: doc.kind.icon).foregroundStyle(.secondary).accessibilityHidden(true)
                Text(verbatim: doc.title).font(.headline).lineLimit(3).help(doc.title).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Menu {
                    let selection = doc.selection(model.state)
                    Button(selection.isEmpty ? "Add title to chat" : "Add selection to chat", systemImage: "text.bubble") {
                        expanded = false
                        onFollowUp(selection.isEmpty ? doc.title : doc.title + " · " + selection)
                    }
                    if doc.kind == .html {
                        Button("Reload preview", systemImage: "arrow.clockwise") { model.reloadPage() }
                    }
                    Button("Reset", systemImage: "arrow.counterclockwise") { model.reset() }
                    if let onDock {
                        Button("Open in side panel", systemImage: "sidebar.right") {
                            var current = artifact
                            current["state"] = doc.dictionary(model.state)
                            expanded = false
                            onDock(current)
                        }
                    }
                    Divider()
                    ForEach(doc.formats, id: \.self) { format in
                        Button("Export \(format.label)…") { model.export(format) }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle").font(.system(size: 15))
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Options and export").help("Options and export")
                if docked {
                    EmptyView()
                } else if large {
                    Button("Done") { expanded = false }.keyboardShortcut(.cancelAction)
                } else {
                    Button { expanded = true } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .frame(width: 24, height: 24).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).accessibilityLabel("Expand").help("Expand")
                }
            }
            if large && doc.kind != .html {
                ScrollView { content(doc, large: true) }
            } else {
                content(doc, large: large)
            }
        }
        .padding(large ? 24 : 15)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func content(_ doc: Artifact, large: Bool) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(verbatim: doc.description)
                .font(.callout).foregroundStyle(.secondary).lineLimit(large && doc.kind != .html ? nil : 3)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                .help(doc.description)
            if let warning = model.warning {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .font(.callout).foregroundStyle(.secondary)
            }
            ArtifactBody(doc: doc, model: model, large: large)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var fallback: some View {
        let manifest = artifact["manifest"] as? [String: Any]
        let description = String((manifest?["description"] as? String ?? "").prefix(2048))
        return VStack(alignment: .leading, spacing: 10) {
            Label("Preview unavailable", systemImage: "exclamationmark.triangle").font(.headline)
            Text("Helix couldn’t open this version. Its data may be incomplete.")
                .foregroundStyle(.secondary)
            Text(verbatim: description).textSelection(.enabled)
            Button("Try again") { model.load(artifact) }
        }
        .padding(15).frame(maxWidth: .infinity, alignment: .leading)
    }
}

private extension Artifact.Kind {
    var icon: String {
        switch self {
        case .html: "chevron.left.forwardslash.chevron.right"
        case .chart: "chart.xyaxis.line"
        case .diagram: "point.3.connected.trianglepath.dotted"
        case .simulation: "slider.horizontal.3"
        case .mockup: "macwindow"
        }
    }
}

@MainActor
private final class ArtifactController: ObservableObject {
    @Published private(set) var document: Artifact?
    @Published private(set) var state = Artifact.State()
    @Published private(set) var browser: ArtifactBrowser?
    @Published private(set) var playing = false
    @Published private(set) var warning: String?
    private var playback: Task<Void, Never>?
    private var pending: Task<Void, Never>?
    private var stored = Artifact.State()
    private let save: ([String: Any]) -> Void

    init(_ envelope: [String: Any], save: @escaping ([String: Any]) -> Void) {
        self.save = save
        load(envelope)
    }

    func load(_ envelope: [String: Any]) {
        guard let doc = try? Artifact(envelope) else { return }
        document = doc
        let raw = envelope["state"] as? [String: Any] ?? [:]
        if let restored = try? doc.restore(raw) {
            state = restored
        } else {
            state = doc.initial
            warning = "The saved selection is incompatible. Showing the initial view."
        }
        stored = state
        reloadPage()
    }

    func park() -> Bool {
        guard let browser, browser.web.window == nil, !browser.interacted else { return false }
        pause()
        browser.onState = nil
        self.browser = nil
        return true
    }

    func reloadPage() {
        guard let doc = document, let next = ArtifactBrowser(document: doc, state: state) else { return }
        next.showExpanded(browser?.showingExpanded == true)
        browser?.onState = nil
        next.onState = { [weak self] state in
            self?.update(delayed: true) { $0 = state }
        }
        browser = next
    }

    func update(delayed: Bool = false, _ edit: (inout Artifact.State) -> Void) {
        var changed = state
        edit(&changed)
        guard changed != state else { return }
        warning = nil
        state = changed
        pending?.cancel()
        if delayed {
            pending = Task { [weak self] in
                do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
                self?.flush()
            }
        } else { flush() }
    }

    func edit(_ field: Int, _ text: String) {
        guard let doc = document else { return }
        var next = state
        next.fields[field] = text
        guard text.utf8.count <= 512, (try? doc.restore(doc.dictionary(next))) != nil else {
            warning = "Use at most 512 bytes of plain text per field."
            return
        }
        update(delayed: true) { $0 = next }
    }

    func flush() {
        guard let doc = document, state != stored else { return }
        stored = state
        save(doc.dictionary(state))
    }

    func pause() {
        playback?.cancel()
        playback = nil
        playing = false
        pending?.cancel()
        flush()
    }

    func play(_ sim: Artifact.Simulation) {
        if playing { pause(); return }
        if state.index == sim.steps { state.index = 0 }
        playing = true
        playback = Task { [weak self] in
            // Local playback never persists an event per frame.
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(max(40, 5000 / sim.steps))) } catch { return }
                guard let self, self.playing else { return }
                self.state.index = min(sim.steps, self.state.index + 1)
                if self.state.index == sim.steps { self.pause(); return }
            }
        }
    }

    func reset() {
        guard let doc = document else { return }
        pause()
        let repair = warning != nil && state == doc.initial
        warning = nil
        update { $0 = doc.initial }
        reloadPage()
        if repair { save(doc.dictionary(state)) }
    }

    func export(_ format: ArtifactFormat) {
        guard let doc = document else { return }
        pause()
        Task {
            do { try await doc.save(format, state, web: browser?.web) }
            catch { warning = "Helix couldn’t export the preview. Check the destination and available space." }
        }
    }
}

private struct ArtifactBody: View {
    let doc: Artifact
    @ObservedObject var model: ArtifactController
    let large: Bool
    private var s: Artifact.State { model.state }

    var body: some View {
        switch doc.content {
        case .html:
            if let browser = model.browser {
                ArtifactWebPreview(browser: browser, large: large, retry: model.reloadPage)
            }
        case .chart(let chart): chartControls(chart)
        case .diagram(let graph): graphControls(graph)
        case .simulation(let sim): simulationControls(sim)
        case .mockup(let mockup): mockupControls(mockup)
        }
    }

    private func chartControls(_ chart: Artifact.Chart) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if chart.series.count > 1 {
                Picker("Series", selection: Binding(get: { s.series }, set: { i in model.update { $0.series = i } })) {
                    ForEach(chart.series.indices, id: \.self) { i in
                        Text(verbatim: chart.series[i].name).tag(i)
                    }
                }.pickerStyle(.menu)
            } else {
                Text(verbatim: chart.series[0].name).font(.callout.weight(.medium))
            }
            if chart.labels.count > 1 {
                HStack(spacing: 14) {
                    datePicker(chart, from: true)
                    datePicker(chart, from: false)
                }
            }
            graphic(height: large ? 365 : 223)
            point(label: chart.labels[s.index], value: exact(chart.series[s.series].values[s.index], chart.unit),
                  range: s.start...s.end)
            if large { table(ArtifactPlot(chart: chart, state: s)) }
        }
    }

    private func table(_ plot: ArtifactPlot) -> some View {
        LazyVStack(spacing: 2) {
            Divider().padding(.vertical, 5)
            HStack {
                Text(verbatim: plot.xAxis)
                Spacer()
                Text(verbatim: plot.unit.isEmpty ? plot.yAxis : "\(plot.yAxis) (\(plot.unit))")
            }
            .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            .padding(.horizontal, 9)
            ForEach(plot.labels.indices, id: \.self) { offset in
                let index = plot.first + offset
                Button { setIndex(index) } label: {
                    HStack(spacing: 12) {
                        Text(verbatim: plot.labels[offset])
                        Spacer()
                        Text(verbatim: exact(plot.values[offset])).monospacedDigit()
                    }
                    .padding(.horizontal, 9).padding(.vertical, 6)
                    .background(index == s.index ? Color.helixMint.opacity(0.13) : Color.clear,
                                in: HelixShape(6))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(index == s.index ? .isSelected : [])
            }
        }
    }

    private func datePicker(_ chart: Artifact.Chart, from: Bool) -> some View {
        let range = Binding<Int>(get: { from ? s.start : s.end }, set: { i in
            model.update {
                if from { $0.start = i; $0.end = max(i, $0.end) }
                else { $0.end = i; $0.start = min(i, $0.start) }
                $0.index = max($0.start, min($0.index, $0.end))
            }
        })
        return Picker(from ? "From" : "To", selection: range) {
            ForEach(chart.labels.indices, id: \.self) { i in
                Text(verbatim: chart.labels[i]).tag(i)
            }
        }.pickerStyle(.menu)
    }

    private func point(label: String, value: String, range: ClosedRange<Int>) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Text(verbatim: value).font(.body.weight(.semibold)).monospacedDigit().textSelection(.enabled)
            }
            Spacer()
            if range.lowerBound != range.upperBound {
                Button { setIndex(s.index - 1) } label: { Image(systemName: "chevron.left") }
                    .disabled(s.index <= range.lowerBound).help("Previous point").accessibilityLabel("Previous point")
                Button { setIndex(s.index + 1) } label: { Image(systemName: "chevron.right") }
                    .disabled(s.index >= range.upperBound).help("Next point").accessibilityLabel("Next point")
            }
        }
    }

    private func setIndex(_ index: Int) {
        if model.playing { model.pause() }
        model.update { $0.index = max($0.start, min($0.end, index)) }
    }

    private func graphControls(_ graph: Artifact.Diagram) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Node", selection: Binding(get: { s.node }, set: { i in model.update { $0.node = i } })) {
                ForEach(graph.nodes.indices, id: \.self) { i in
                    Text(verbatim: "\(i + 1). \(graph.nodes[i].label)").tag(i)
                }
            }.pickerStyle(.menu)
            graphic(height: large ? 355 : graph.nodes.count == 1 ? 110 : 254)
            Text(verbatim: graph.nodes[s.node].label).font(.body.weight(.semibold))
            if !graph.nodes[s.node].detail.isEmpty {
                Text(verbatim: graph.nodes[s.node].detail).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            connections(graph, incoming: true)
            connections(graph, incoming: false)
            if large {
                Divider()
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 210), alignment: .leading)], spacing: 8) {
                    ForEach(graph.nodes.indices, id: \.self) { i in
                        Button { model.update { $0.node = i } } label: {
                            Text(verbatim: "\(i + 1). \(graph.nodes[i].label)")
                                .fontWeight(i == s.node ? .semibold : .regular)
                                .multilineTextAlignment(.leading)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(i == s.node ? .isSelected : [])
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func connections(_ graph: Artifact.Diagram, incoming: Bool) -> some View {
        let links = graph.links(s.node, incoming: incoming)
        if !links.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(incoming ? "From" : "To").foregroundStyle(.secondary).frame(width: 40, alignment: .leading)
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(links, id: \.self) { i in
                        Button { model.update { $0.node = i } } label: {
                            Text(verbatim: "\(i + 1). \(graph.nodes[i].label)")
                        }.buttonStyle(.link)
                    }
                }
            }
        }
    }

    private func simulationControls(_ sim: Artifact.Simulation) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(verbatim: sim.parameter).font(.callout.weight(.medium))
                Spacer()
                Text(verbatim: simulationValue(sim.value(s.tick), sim.unit)).monospacedDigit()
            }
            let tick = Binding<Double>(get: { Double(s.tick) }, set: { tick in
                guard let index = Int(exactly: tick.rounded()) else { return }
                model.update(delayed: true) { $0.tick = max(0, min(sim.intervals, index)) }
            })
            Group {
                if sim.intervals <= 24 {
                    Slider(value: tick, in: 0...Double(sim.intervals), step: 1) { active in
                        if !active { model.flush() }
                    }
                } else {
                    Slider(value: tick, in: 0...Double(sim.intervals)) { active in
                        if !active { model.flush() }
                    }
                }
            }
            .accessibilityLabel(sim.parameter).accessibilityValue(simulationValue(sim.value(s.tick), sim.unit))
            .accessibilityAdjustableAction { direction in
                tick.wrappedValue += direction == .increment ? 1 : -1
            }
            graphic(height: large ? 342 : 205)
            point(label: "\(sim.xAxis) \(s.index)", value: simulationValue(sim.result(s.tick, at: s.index), sim.outputUnit),
                  range: 0...sim.steps)
            HStack {
                Button { model.play(sim) } label: {
                    Label(model.playing ? "Pause" : s.index == sim.steps ? "Replay" : "Play",
                          systemImage: model.playing ? "pause.fill" : "play.fill")
                }
                Button("Reset") { model.reset() }
            }
            if large { table(ArtifactPlot(simulation: sim, state: s)) }
        }
    }

    private func mockupControls(_ mockup: Artifact.Mockup) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("Preview only. Use sample data. Field edits stay in this chat.", systemImage: "lock")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            ForEach(mockup.fields.indices, id: \.self) { i in
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: mockup.fields[i].label).font(.callout.weight(.medium))
                    TextField("", text: Binding(get: { s.fields[i] }, set: { model.edit(i, $0) }))
                        .textFieldStyle(.roundedBorder).accessibilityLabel(mockup.fields[i].label)
                }
            }
            ForEach(mockup.actions.indices, id: \.self) { i in
                Button { model.update { $0.action = i } } label: {
                    HStack {
                        Text(verbatim: mockup.actions[i].label)
                            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                        if s.action == i { Image(systemName: "checkmark") }
                    }
                    .padding(.vertical, 6).padding(.horizontal, 10)
                    .background((s.action == i ? Color.helixMint : Color.primary)
                        .opacity(s.action == i ? 0.17 : 0.075), in: HelixShape(8))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(s.action == i ? .isSelected : [])
            }
            if let i = s.action {
                Divider()
                Text(verbatim: mockup.actions[i].result).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .textBackgroundColor), in: HelixShape(10))
    }

    private func graphic(height: CGFloat) -> some View {
        GeometryReader { g in
            let drawing = scene(CGSize(width: max(185, g.size.width), height: height))
            ArtifactGraphic(drawing: drawing)
                .contentShape(Rectangle())
                .onTapGesture { position in
                    guard let i = drawing.hit(position) else { return }
                    if case .diagram = doc.content { model.update { $0.node = i } }
                    else { setIndex(i) }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(doc.selection(s))
                .accessibilityAddTraits(.isImage)
        }
        .frame(height: height)
    }

    private func scene(_ size: CGSize) -> ArtifactDrawing {
        var drawing = ArtifactDrawing(size: size)
        let rect = CGRect(origin: .zero, size: size)
        switch doc.content {
        case .chart(let chart): drawing.plot(ArtifactPlot(chart: chart, state: s), in: rect)
        case .simulation(let sim): drawing.plot(ArtifactPlot(simulation: sim, state: s), in: rect)
        case .diagram(let graph): drawing.graph(graph, selected: s.node, in: rect)
        case .mockup, .html: break
        }
        return drawing
    }
}
