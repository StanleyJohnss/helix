import SwiftUI

/// The 3D viewer: modes above, the drawing, and a drawer for values, parts
/// and what it takes to make the thing.
struct HelixSolidContainer: View {
    @ObservedObject var tab: HelixDocumentTab
    let workspace: HelixWorkspace
    @StateObject private var model: HelixSolidModel

    init(tab: HelixDocumentTab, workspace: HelixWorkspace) {
        self.tab = tab
        self.workspace = workspace
        let kept = tab.page as? HelixSolidModel ?? HelixSolidModel(tab)
        tab.page = kept
        _model = StateObject(wrappedValue: kept)
    }

    var body: some View {
        HelixSolidPanel(model: model, ask: ask, comment: { if let selection = tab.selection { tab.compose(selection) } })
            .onAppear {
                tab.viewer = model
                model.update()
            }
            .onChange(of: tab.revision) { model.update() }
            .onChange(of: tab.reveal) { model.update() }
    }

    private func ask() {
        guard let selection = model.pictured() else { return }
        workspace.ask(HelixContext(path: tab.path, title: tab.name, at: selection.at, quote: selection.text), tab.picture(for: selection))
        model.clearSelection()
    }
}

struct HelixSolidPanel: View {
    @ObservedObject var model: HelixSolidModel
    let ask: () -> Void
    let comment: () -> Void

    var body: some View {
        GeometryReader { space in
            let wide = space.size.width > 760
            VStack(spacing: 0) {
                HelixSolidBar(model: model, narrow: space.size.width < 520)
                if wide {
                    HStack(spacing: 0) {
                        stage
                        if model.drawer != nil {
                            Color.helixLine.frame(width: 1).accessibilityHidden(true)
                            HelixSolidDrawer(model: model).frame(width: 300)
                        }
                    }
                } else {
                    stage
                    if model.drawer != nil {
                        Color.helixLine.frame(height: 1).accessibilityHidden(true)
                        HelixSolidDrawer(model: model).frame(height: min(300, space.size.height * 0.45))
                    }
                }
            }
        }
        .background(Color.helixSidebar)
    }

    private var stage: some View {
        ZStack {
            HelixSolidCanvas(model: model)
            if !model.ready { ProgressView().controlSize(.small).helixStatus("solid.progress", "Building the model") }
            VStack(alignment: .leading, spacing: 8) {
                if let hit = model.chosen { HelixSolidCard(model: model, hit: hit, ask: ask, comment: comment) }
                if let measured = model.measured { HelixMeasureCard(measured: measured) }
                Spacer(minLength: 0)
                if let failure = model.failure {
                    Text(failure).font(.system(size: 12)).foregroundStyle(Color.helixBad).textSelection(.enabled).lineLimit(6)
                        .accessibilityIdentifier("helix.solid.failure")
                        .padding(.horizontal, 10).padding(.vertical, 7).modifier(HelixFloating())
                }
                HelixSolidStrip(model: model)
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        }
        .clipped()
    }
}

/// Modes, views and tools.
private struct HelixSolidBar: View {
    @ObservedObject var model: HelixSolidModel
    let narrow: Bool

    var body: some View {
        HStack(spacing: 2) {
            Menu {
                ForEach(model.modes) { mode in
                    Button { model.set(mode) } label: {
                        Label((model.mode == mode ? "✓ " : "") + mode.title, systemImage: mode.icon)
                    }
                }
            } label: {
                Label(model.mode.title, systemImage: model.mode.icon).labelStyle(.titleAndIcon)
            }
            .menuStyle(.borderlessButton).fixedSize()
            .padding(.horizontal, 6)
            .help("How the model is drawn")
            .accessibilityIdentifier("helix.solid.mode")
            .accessibilityLabel("Display mode")
            .accessibilityValue(model.mode.title)
            .accessibilityHint("Changes how the model is drawn.")
            Menu {
                ForEach(HelixSolidCamera.names, id: \.name) { view in Button(view.name.capitalized) { model.look(view.name) } }
                Divider()
                Button("Fit") { model.fit() }
            } label: { Text("View") }
                .menuStyle(.borderlessButton).fixedSize()
                .padding(.horizontal, 6)
                .help("Look from a side")
                .accessibilityIdentifier("helix.solid.view")
                .accessibilityLabel("View direction")
                .accessibilityHint("Looks at the model from a side or fits it in the view.")
            HelixIconButton("arrow.up.left.and.down.right.magnifyingglass", "Fit (F)", id: "solid.fit",
                            hint: "Frames the entire model.", size: 26) { model.fit() }
            HelixIconButton("ruler", "Measure between two points", id: "solid.measure",
                            hint: "Click two points or use Option and the arrow keys to move, then Return to pick a point.",
                            value: model.measuring ? "Measuring" : "Off",
                            size: 26, selected: model.measuring) {
                model.measuring.toggle()
                if model.measuring {
                    model.choose(nil)
                    if let view = model.view { view.window?.makeFirstResponder(view) }
                }
            }
            if !model.hidden.isEmpty {
                Button("Show All") { model.showAll() }.buttonStyle(.helixSoft).padding(.leading, 4)
                    .accessibilityIdentifier("helix.solid.showAll")
                    .accessibilityLabel("Show all parts")
            }
            Spacer(minLength: 4)
            ForEach(HelixSolidModel.Drawer.allCases.filter { $0 != .parameters || !model.scene.params.isEmpty }) { drawer in
                drawerButton(drawer)
            }
        }
        .font(.system(size: 12.5))
        .foregroundStyle(Color.helixConversation)
        .padding(.leading, 6).padding(.trailing, 8).frame(height: 34)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
        .disabled(!model.ready)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.solid.toolbar")
        .accessibilityLabel("3D model toolbar")
    }

    @ViewBuilder private func drawerButton(_ drawer: HelixSolidModel.Drawer) -> some View {
        let icon = drawer == .parameters ? "slider.horizontal.3" : drawer == .parts ? "list.bullet" : "hammer"
        let action = {
            model.drawer = model.drawer == drawer ? nil : drawer
            model.refreshMode()
        }
        if narrow {
            HelixIconButton(icon, drawer.rawValue, id: "solid.drawer.\(drawer.rawValue)",
                            hint: "Shows or hides this panel of model controls.",
                            value: model.drawer == drawer ? "Open" : "Closed",
                            size: 26, selected: model.drawer == drawer, action: action)
        } else {
            Button(action: action) {
                Text(drawer.rawValue).padding(.horizontal, 8).frame(height: 26)
                    .background(model.drawer == drawer ? Color.helixSelection : .clear, in: HelixShape(7, .continuous))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(model.drawer == drawer ? .isSelected : [])
            .accessibilityIdentifier("helix.solid.drawer." + drawer.rawValue)
            .accessibilityValue(model.drawer == drawer ? "Open" : "Closed")
            .accessibilityHint("Shows or hides this panel of model controls.")
        }
    }
}

private struct HelixSolidCard: View {
    @ObservedObject var model: HelixSolidModel
    let hit: HelixSolidHit
    let ask: () -> Void
    let comment: () -> Void

    var body: some View {
        if model.scene.parts.indices.contains(hit.part) {
            let part = model.scene.parts[hit.part]
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(verbatim: part.name).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    Spacer(minLength: 0)
                    HelixIconButton("xmark", "Clear selection", id: "solid.clearSelection",
                                    hint: "Clears the selected part.", size: 20, glyphSize: 10) { model.choose(nil) }
                }
                if part.faces.indices.contains(hit.face) {
                    Text(verbatim: part.faces[hit.face]).foregroundStyle(Color.helixMuted).lineLimit(1).truncationMode(.middle)
                }
                Text(verbatim: [part.material, HelixSolidFormat.mass(part.mass)].joined(separator: " · ")).foregroundStyle(Color.helixMuted)
                Text(verbatim: part.sizeText).foregroundStyle(Color.helixMuted).monospacedDigit()
                HStack(spacing: 4) {
                    Button("Ask Astra", action: ask)
                        .accessibilityIdentifier("helix.solid.ask")
                        .accessibilityHint("Adds this part and its picture to your message.")
                    Button("Comment", action: comment)
                        .accessibilityIdentifier("helix.solid.comment")
                        .accessibilityHint("Starts a comment on the selected part.")
                    Menu {
                        if model.scene.parts.count > 1 {
                            Button("Isolate") { model.isolate(part.id) }
                            Button("Hide") { model.toggle(part.id) }
                        }
                        Button("Zoom to Part") { model.fit(hit.part) }
                        Button("Copy Details") { HelixFormat.copy(model.tab?.selection?.text ?? part.name) }
                    } label: { Image(systemName: "ellipsis").frame(width: 16, height: 16) }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                        .accessibilityLabel("More for " + part.name)
                        .accessibilityIdentifier("helix.solid.more")
                        .accessibilityHint("Shows actions for this part.")
                }
                .buttonStyle(.helixSoft).padding(.top, 5)
            }
            .font(.system(size: 12))
            .padding(10).frame(width: 226, alignment: .leading)
            .modifier(HelixFloating())
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Selected part")
            .accessibilityIdentifier("helix.solid.selectedPart")
        }
    }
}

private struct HelixMeasureCard: View {
    let measured: HelixSolidModel.Measured

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            if let distance = measured.distance, let delta = measured.delta {
                Text(HelixSolidFormat.length(distance) + " mm").font(.system(size: 15, weight: .semibold))
                HStack(spacing: 10) {
                    ForEach(0..<3, id: \.self) { axis in
                        Text("Δ" + ["X", "Y", "Z"][axis] + " " + HelixSolidFormat.length(delta[axis]))
                    }
                }
                .foregroundStyle(Color.helixMuted)
                if let gap = measured.gap, abs(gap - distance) > 0.005 {
                    Text("Between the faces " + HelixSolidFormat.length(gap) + " mm").foregroundStyle(Color.helixMuted)
                }
            } else {
                Text("Choose the second point").foregroundStyle(Color.helixMuted)
            }
        }
        .font(.system(size: 12)).monospacedDigit()
        .padding(.horizontal, 10).padding(.vertical, 8)
        .modifier(HelixFloating())
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("helix.solid.measurement")
        .onChange(of: measured, initial: true) {
            let result = measured.distance.map { "Distance " + HelixSolidFormat.length($0) + " millimeters." }
            AccessibilityNotification.Announcement(result ?? "First point set. Choose the second point.").post()
        }
    }
}

/// What the mode needs: a slider, a scale or the clock.
private struct HelixSolidStrip: View {
    @ObservedObject var model: HelixSolidModel

    var body: some View {
        if let note = model.note {
            Text(note).font(.system(size: 12)).foregroundStyle(Color.helixMuted).textSelection(.enabled).lineLimit(5)
                .accessibilityIdentifier("helix.solid.note")
                .padding(.horizontal, 10).padding(.vertical, 7).modifier(HelixFloating())
        } else if let content {
            content
                .font(.system(size: 12)).monospacedDigit()
                .padding(.horizontal, 10).padding(.vertical, 7)
                .modifier(HelixFloating())
        } else if model.measuring, model.measured == nil {
            Text("Choose two points. Corners snap.").font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                .padding(.horizontal, 10).padding(.vertical, 7).modifier(HelixFloating())
        }
    }

    private var content: AnyView? {
        switch model.mode {
        case .section: AnyView(section)
        case .exploded: AnyView(HStack(spacing: 8) {
            Text("Apart").foregroundStyle(Color.helixMuted)
            Slider(value: $model.explode, in: 0...1).controlSize(.small).frame(maxWidth: 260).accessibilityLabel("Distance between parts")
                .accessibilityIdentifier("helix.solid.explode")
                .accessibilityValue("\(Int((model.explode * 100).rounded())) percent")
            Text("\(Int((model.explode * 100).rounded()))%").frame(width: 38, alignment: .trailing)
        })
        case .printing: AnyView(printing)
        case .stress: AnyView(stress)
        case .physics: AnyView(physics)
        default: nil
        }
    }

    private var section: some View {
        HStack(spacing: 8) {
            Picker("Axis", selection: Binding(get: { model.cut.axis }, set: { model.section($0) })) {
                ForEach(0..<3, id: \.self) { Text(["X", "Y", "Z"][$0]).tag($0) }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small).fixedSize()
            .accessibilityIdentifier("helix.solid.cut.axis")
            .accessibilityLabel("Cut axis")
            Slider(value: $model.cut.at, in: model.reach).controlSize(.small).frame(maxWidth: 240).accessibilityLabel("Place of the cut")
            .accessibilityIdentifier("helix.solid.cut.position")
            .accessibilityValue(HelixSolidFormat.number(Double(model.cut.at), 1) + " millimeters")
            Text(HelixSolidFormat.number(Double(model.cut.at), 1) + " mm").frame(width: 62, alignment: .trailing)
            HelixIconButton("arrow.left.and.right", "Show the other half", id: "solid.reverseCut",
                            hint: "Switches which side of the cut is visible.",
                            size: 22, glyphSize: 12) { model.cut.flipped.toggle() }
        }
    }

    private var printing: some View {
        HStack(spacing: 10) {
            if model.checking { ProgressView().controlSize(.mini).helixStatus("solid.printCheck", "Checking printability") }
            swatch(Color(nsColor: HelixTone.srgb(0xED592E)), "Needs support")
            swatch(Color(nsColor: HelixTone.srgb(0xFABD29)), "Thin wall")
        }
    }

    private func swatch(_ color: Color, _ title: String) -> some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 9, height: 9).accessibilityHidden(true)
            Text(title)
        }
    }

    private var stress: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                if model.scene.cases.count > 1 {
                    Picker("Load", selection: $model.load) {
                        ForEach(model.scene.cases.indices, id: \.self) { Text(model.scene.cases[$0].name).tag($0) }
                    }
                    .labelsHidden().controlSize(.small).fixedSize()
                    .accessibilityIdentifier("helix.solid.load")
                    .accessibilityLabel("Load case")
                    .accessibilityHint("Chooses the load to estimate stress.")
                } else if let only = model.scene.cases.first {
                    Text(verbatim: only.name).lineLimit(1)
                }
                Toggle("Bend ×" + HelixSolidFormat.number(model.exaggeration, 0), isOn: $model.bend).toggleStyle(.checkbox).controlSize(.small)
                    .accessibilityIdentifier("helix.solid.bend")
                    .accessibilityHint("Shows the estimated deformation at this magnification.")
            }
            if let strain = model.strain {
                HStack(spacing: 6) {
                    Text("0")
                    LinearGradient(colors: [Color(nsColor: HelixTone.srgb(0x2B47B8)), Color(nsColor: HelixTone.srgb(0x1FA1BF)),
                                            Color(nsColor: HelixTone.srgb(0x59BF59)), Color(nsColor: HelixTone.srgb(0xFACC33)),
                                            Color(nsColor: HelixTone.srgb(0xD92621))], startPoint: .leading, endPoint: .trailing)
                        .frame(width: 120, height: 8).clipShape(Capsule()).accessibilityHidden(true)
                    Text(HelixSolidFormat.number(strain.peak, 1) + " MPa")
                }
                Text("Safety factor \(HelixSolidFormat.number(strain.safety, 1)), bends \(HelixSolidFormat.number(strain.deflection, 2)) mm")
                    .foregroundStyle(strain.safety < 1 ? Color.helixBad : strain.safety < 2 ? Color.helixAmber : Color.helixConversation)
                ForEach(strain.warnings, id: \.self) { Text($0).foregroundStyle(Color.helixMuted).lineLimit(3) }
                Text("An estimate. Test anything that carries people or loads.").foregroundStyle(Color.helixMuted)
            } else {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini).accessibilityHidden(true)
                    Text("Calculating").helixStatus("solid.stress", "Calculating stress").foregroundStyle(Color.helixMuted)
                }
            }
        }
    }

    private var physics: some View {
        HStack(spacing: 6) {
            HelixIconButton(model.playing ? "pause.fill" : "play.fill", model.playing ? "Pause" : "Play", id: "solid.play",
                            hint: "Starts or pauses motion in the model.",
                            value: model.playing ? "Playing" : "Paused", size: 24, glyphSize: 12) {
                model.togglePlay()
            }
            HelixIconButton("arrow.counterclockwise", "Reset", id: "solid.reset",
                            hint: "Returns the motion to its starting position.",
                            size: 24, glyphSize: 12) { model.resetMotion() }
            VStack(alignment: .leading, spacing: 1) {
                if !model.motion.isEmpty { Text(model.motion).accessibilityIdentifier("helix.solid.motion") }
                Text("Click a part to push it, drag to pull").foregroundStyle(Color.helixMuted)
            }
        }
    }
}

private struct HelixSolidDrawer: View {
    @ObservedObject var model: HelixSolidModel

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    switch model.drawer {
                    case .parameters: parameters
                    case .parts: parts
                    case .build: HelixBuildList(model: model)
                    case nil: EmptyView()
                    }
                }
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .onChange(of: model.highlighted, initial: true) { if let name = model.highlighted { scroll.scrollTo(name, anchor: .center) } }
        }
        .font(.system(size: 12.5))
        .foregroundStyle(Color.helixConversation)
    }

    private var groups: [(String, [HelixSolidScene.Param])] {
        var result: [(String, [HelixSolidScene.Param])] = []
        // A formula without a label is a step of the calculation, not something to read.
        for param in model.scene.params where param.formula == nil || param.label != param.name || model.highlighted == param.name {
            if let index = result.firstIndex(where: { $0.0 == param.group }) { result[index].1.append(param) } else {
                result.append((param.group, [param]))
            }
        }
        return result
    }

    @ViewBuilder private var parameters: some View {
        ForEach(groups, id: \.0) { group, params in
            if !group.isEmpty {
                Text(verbatim: group).font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
                    .padding(.horizontal, 14).padding(.top, 8).padding(.bottom, 2).accessibilityAddTraits(.isHeader)
            }
            ForEach(params) { param in
                HelixParamRow(model: model, param: param)
                    .background(model.highlighted == param.name ? Color.helixSelection : .clear)
                    .id(param.name)
            }
        }
    }

    /// The swatch represents the model material, independent of the theme.
    private func materialColor(_ rgb: SIMD3<Float>) -> Color {
        func channel(_ value: Float) -> Int { Int((max(0, min(1, value)) * 255).rounded()) }
        return Color(nsColor: HelixTone.srgb(channel(rgb.x) << 16 | channel(rgb.y) << 8 | channel(rgb.z)))
    }

    private var parts: some View {
        ForEach(model.scene.parts) { part in
            let chosen = model.chosen.map { model.scene.parts[$0.part].id == part.id } == true, hidden = model.hidden.contains(part.id)
            HStack(spacing: 8) {
                RoundedRectangle(cornerRadius: 3)
                    .fill(materialColor(part.color))
                    .frame(width: 12, height: 12).accessibilityHidden(true)
                Button { model.choose(part: part.id) } label: {
                    HStack {
                        Text(verbatim: part.name).lineLimit(1)
                        Spacer(minLength: 6)
                        Text(verbatim: part.material + " · " + HelixSolidFormat.mass(part.mass)).foregroundStyle(Color.helixMuted).lineLimit(1)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .accessibilityIdentifier("helix.solid.part." + part.id)
                .accessibilityLabel(Text(verbatim: part.name))
                .accessibilityValue([hidden ? "Hidden" : "Visible", part.material, HelixSolidFormat.mass(part.mass)].joined(separator: ", "))
                .accessibilityHint("Selects this part in the model.")
                HelixIconButton(hidden ? "eye.slash" : "eye", (hidden ? "Show " : "Hide ") + part.name, id: "solid.visibility.\(part.id)",
                                hint: "Changes whether this part is visible in the model.",
                                value: hidden ? "Hidden" : "Visible", size: 22, glyphSize: 12) {
                    model.toggle(part.id)
                }
            }
            .opacity(hidden ? 0.5 : 1)
            .padding(.leading, 14).padding(.trailing, 8).frame(height: 28)
            .background(chosen ? Color.helixSelection : .clear)
        }
    }
}

private struct HelixParamRow: View {
    @ObservedObject var model: HelixSolidModel
    let param: HelixSolidScene.Param
    @State private var text = ""
    @FocusState private var typing: Bool

    private var value: Double { model.value(param) }

    var body: some View {
        VStack(spacing: 1) {
            HStack(spacing: 5) {
                Text(verbatim: param.label).lineLimit(1).help(param.formula.map { param.name + " = " + $0 } ?? param.name)
                Spacer(minLength: 6)
                if param.formula == nil {
                    TextField(param.label, text: $text)
                        .accessibilityIdentifier("helix.solid.parameter.\(param.id)")
                        .accessibilityHint("Return applies the value. Escape restores the previous value.")
                        .textFieldStyle(.plain).multilineTextAlignment(.trailing).monospacedDigit()
                        .focused($typing)
                        .padding(.horizontal, 6).frame(width: 62, height: 22)
                        .background(Color.helixTint, in: HelixShape(6, .continuous))
                        .onSubmit(enter)
                        .onExitCommand { show(); typing = false }
                        .onChange(of: typing) { if !typing { enter() } }
                } else {
                    Text(HelixSolidFormat.number(value, 3)).monospacedDigit().foregroundStyle(Color.helixMuted)
                }
                Text(verbatim: param.unit).foregroundStyle(Color.helixMuted).frame(width: 26, alignment: .leading)
            }
            if param.formula == nil, let low = param.min, let high = param.max, high > low {
                Slider(value: Binding(get: { min(high, max(low, value)) }, set: { model.attempt(param, $0) }), in: low...high) { active in
                    if !active { model.save(param) }
                }
                .controlSize(.small)
                .accessibilityLabel(param.label)
                .accessibilityIdentifier("helix.solid.slider.\(param.id)")
                .accessibilityValue(HelixSolidFormat.number(value, 3) + " " + param.unit)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 4)
        .onChange(of: value, initial: true) { if !typing { show() } }
    }

    private func show() { text = HelixSolidFormat.number(value, 3) }

    private func enter() {
        guard let next = Double(text.replacingOccurrences(of: ",", with: ".")), next.isFinite,
              text != HelixSolidFormat.number(value, 3) else { return show() }
        model.attempt(param, next, typed: true)
        model.save(param)
        show()
    }
}

/// The parts list, what the printer will say, and files to make it from.
private struct HelixBuildList: View {
    @ObservedObject var model: HelixSolidModel

    private func number(_ value: Any?, _ digits: Int = 1) -> String { HelixSolidFormat.number(HelixSolidPart.double(value) ?? 0, digits) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                ForEach(["stl", "3mf", "step", "glb"], id: \.self) { type in
                    Button(type.uppercased()) { Task { await model.export(type) } }.accessibilityLabel("Export " + type.uppercased())
                        .accessibilityIdentifier("helix.solid.export.\(type)")
                }
                if let exported = model.exported {
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([exported]) }
                        .accessibilityIdentifier("helix.solid.revealExport")
                        .accessibilityLabel("Show exported file in Finder")
                }
            }
            .buttonStyle(.helixSoft)
            if let report = model.report {
                let warnings = report.strings("warnings")
                if warnings.isEmpty {
                    Label("Ready to print. Walls, overhangs and fits look fine.", systemImage: "checkmark.circle")
                } else {
                    ForEach(warnings, id: \.self) { warning in
                        Label { Text(verbatim: warning).textSelection(.enabled) } icon: {
                            Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.helixAmber).accessibilityHidden(true)
                        }
                    }
                }
                if let bill = report["bill"] as? [String: Any] { list(bill) }
                fits(report.rows("fits"))
            } else if model.note == nil {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini).accessibilityHidden(true)
                    Text("Checking the model").accessibilityIdentifier("helix.solid.report").foregroundStyle(Color.helixMuted)
                }
            }
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func list(_ bill: [String: Any]) -> some View {
        header("Parts list")
        ForEach(Array(bill.rows("rows").enumerated()), id: \.offset) { _, row in
            HStack(alignment: .firstTextBaseline) {
                Text(verbatim: "\(row.number("count")) × " + row.string("name")).lineLimit(1)
                Spacer(minLength: 6)
                Text(verbatim: (row.flag("bought") ? "Buy" : row.string("material")) + " · "
                     + HelixSolidFormat.mass(HelixSolidPart.double(row["mass_g"]) ?? 0))
                    .foregroundStyle(Color.helixMuted).lineLimit(1)
            }
        }
        Text("Total " + HelixSolidFormat.mass(HelixSolidPart.double(bill["mass_g"]) ?? 0)).foregroundStyle(Color.helixMuted)
        let steps = bill.strings("steps")
        if !steps.isEmpty {
            header("Steps")
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in Text(verbatim: "\(index + 1). \(step)") }
        }
    }

    @ViewBuilder private func fits(_ rows: [[String: Any]]) -> some View {
        if !rows.isEmpty {
            header("Fits")
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                HStack {
                    Text(verbatim: row.string("a") + " – " + row.string("b")).lineLimit(1)
                    Spacer(minLength: 6)
                    Text(number(row["gap_mm"], 2) + " mm").foregroundStyle(Color.helixMuted)
                }
            }
        }
    }

    private func header(_ title: String) -> some View {
        Text(title).font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted).padding(.top, 4)
            .accessibilityAddTraits(.isHeader)
    }
}
