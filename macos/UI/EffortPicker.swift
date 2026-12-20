import AppKit
import SwiftUI

/// Keep the button center (and therefore the popover anchor) still when an
/// effort label changes width. Only the model name may truncate in a split view.
struct HelixEffortLabel: View {
    let model: String
    let effort: String
    let presented: Bool
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 7) {
            Text(verbatim: model).lineLimit(1).truncationMode(.tail)
            ZStack(alignment: .leading) {
                ForEach(EffortScale.fixedLevels + ["persistent", ""], id: \.self) { level in
                    Text(HelixEffortPicker.label(level)).hidden()
                }
                Text(HelixEffortPicker.label(effort))
                    .foregroundStyle(effort == "persistent" ? Color.helixPersistent : .helixControl)
                    .contentTransition(.opacity)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: effort)
            }
            .fixedSize()
        }
        .font(.system(size: 13))
        .frame(height: 28)
        .background {
            RoundedRectangle(cornerRadius: 8).fill(Color.helixTint)
                .padding(.horizontal, -6)
                .opacity(hovering || presented ? 1 : 0)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovering || presented)
        }
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
    }
}

@MainActor
struct HelixEffortPicker: View {
    let model: HelixObject
    let models: [HelixObject]
    @Binding var selection: String
    var canChange = true
    let chooseModel: (String) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @GestureState private var drag: EffortScale.Point?
    @State private var returnEffort: String?
    @State private var hoveringInfinity = false
    @FocusState private var focused: Bool

    nonisolated static func label(_ value: String) -> String {
        switch value {
        case "none": "None"
        case "minimal": "Minimal"
        case "low": "Low"
        case "medium": "Medium"
        case "high": "High"
        case "xhigh": "Extra high"
        case "max": "Max"
        case "persistent": "Persistent"
        default: "Default"
        }
    }

    private var scale: EffortScale { EffortScale(model: model, selection: selection) }
    private var enabled: Bool { canChange && !model.flag("unavailable") }
    private var fade: Animation? { reduceMotion ? nil : .easeInOut(duration: 0.32) }
    private var modelName: String { model.string("display_name", model.string("slug", "Choose model")) }

    var body: some View {
        let scale = scale
        let point = enabled ? drag ?? scale.rest : scale.rest
        let persistent = point.value == "persistent" && scale.persistent != false
        let ink = persistent ? Color.white : .helixConversation
        let secondary = persistent ? Color.white.opacity(0.83) : .helixOutput
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                HelixIconButton("bolt", "Use the lowest available effort", size: 26) {
                    choose(scale.steps[0])
                }
                .disabled(!enabled || scale.steps[0].isEmpty)
                Text(model.flag("unavailable") ? "Model unavailable" : Self.label(point.value))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(ink)
                    .frame(maxWidth: .infinity)
                    .contentTransition(.opacity)
                HelixIconButton("arrow.counterclockwise", "Reset to model default", size: 26) {
                    choose("")
                }
                .disabled(!enabled || selection.isEmpty)
            }
            .foregroundStyle(secondary)
            modelMenu
                .foregroundStyle(secondary)
                .frame(height: 22)
            Group {
                if scale.options == [""] && !scale.unavailable && enabled {
                    Text("This model sets its own effort.")
                        .font(.callout).foregroundStyle(secondary).frame(height: 34)
                } else {
                    HStack(spacing: 12) {
                        track(scale, point: point, persistent: persistent)
                        persistentButton(scale, selected: persistent)
                    }
                    .opacity(enabled ? 1 : 0.65)
                }
            }
            .padding(.top, 11)
            if !canChange {
                Text("Model and effort are fixed for this task.")
                    .font(.callout).foregroundStyle(secondary).padding(.top, 6)
            } else if model.flag("unavailable") || scale.unavailable {
                Text(model.flag("unavailable") ? "Choose an available model." : "Choose an available effort.")
                    .font(.callout).foregroundStyle(secondary).padding(.top, 6)
            }
        }
        .padding(.horizontal, 15)
        .padding(.vertical, 12)
        .frame(width: 288)
        .background {
            Color.helixSurface
            PersistentSky(active: persistent).opacity(persistent ? 1 : 0)
        }
        .animation(fade, value: persistent)
        .onAppear { focused = enabled }
        .onChange(of: model.string("slug")) { returnEffort = nil }
        .onChange(of: persistent) { _, active in
            if active && drag != nil { haptic() }
        }
    }

    private var modelMenu: some View {
        Menu {
            Picker("Model", selection: Binding(get: { model.string("slug") }, set: { chooseModel($0) })) {
                if model.flag("unavailable") {
                    Text(verbatim: modelName + " (unavailable)").tag(model.slug).disabled(true)
                }
                ForEach(models, id: \.slug) { item in
                    Text(verbatim: item.string("display_name", item.slug)).tag(item.slug)
                }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } label: {
            HStack(spacing: 5) {
                Text(verbatim: modelName).font(.system(size: 13)).lineLimit(1)
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
            }
            .padding(.horizontal, 6)
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .menuIndicator(.hidden)
        .buttonStyle(.plain)
        .disabled(!canChange || models.isEmpty)
        .accessibilityLabel("Model")
        .accessibilityValue(modelName)
        .help(canChange ? "Choose a model from your ChatGPT plan" : modelName)
    }

    private func choose(_ value: String) {
        guard enabled else { return }
        if value == "persistent" {
            guard scale.persistent != false else { return }
            if selection != "persistent" { returnEffort = selection }
        }
        selection = value
    }

    private func haptic() {
        NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
    }

    private func persistentButton(_ scale: EffortScale, selected: Bool) -> some View {
        Button {
            if !selected { haptic() }
            let previous = returnEffort.flatMap { scale.steps.contains($0) ? $0 : nil }
            choose(selected ? previous ?? "" : "persistent")
            focused = true
        } label: {
            Image(systemName: "infinity")
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(selected ? Color.indigo : .helixConversation)
                .frame(width: 34, height: 34)
                .background(selected ? Color.white : Color.primary.opacity(hoveringInfinity ? 0.17 : 0.10), in: Circle())
                .shadow(color: selected ? .purple.opacity(0.75) : .clear, radius: 7)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled || scale.persistent == false)
        .onHover { hoveringInfinity = $0 && enabled && scale.persistent != false }
        .accessibilityLabel("Persistent")
        .accessibilityAddTraits(selected ? [.isSelected] : [])
        .help(scale.persistentHint)
    }

    private func track(_ scale: EffortScale, point: EffortScale.Point, persistent: Bool) -> some View {
        let blue = Color(red: 0.05, green: 0.49, blue: 0.99)
        let fill = persistent ? [Color.cyan, .blue, .indigo, .purple] : [blue, blue]
        return ZStack(alignment: .leading) {
            Capsule().fill(Color.primary.opacity(0.14))
                .frame(width: EffortScale.span + 10, height: 10)
                .offset(x: EffortScale.start - 5)
            Capsule().fill(LinearGradient(colors: fill, startPoint: .leading, endPoint: .trailing))
                .frame(width: point.x - EffortScale.start + 10, height: 10)
                .offset(x: EffortScale.start - 5)
                .shadow(color: persistent ? .blue.opacity(0.8) : .clear, radius: 5)
            ForEach(scale.steps.indices, id: \.self) { index in
                let x = scale.x(of: index)
                Circle()
                    .fill(x <= point.x ? Color.white.opacity(0.9) : Color.primary.opacity(0.35))
                    .frame(width: 3, height: 3).offset(x: x - 1.5)
            }
            Circle().fill(Color.white)
                .overlay(Circle().strokeBorder(.black.opacity(0.08), lineWidth: 0.6))
                .shadow(color: .black.opacity(0.22), radius: 2, y: 1)
                .frame(width: 23, height: 23)
                .scaleEffect(persistent ? 0.7 : 1)
                .offset(x: point.x - 11.5)
        }
        .frame(width: EffortScale.width, height: 34, alignment: .leading)
        .contentShape(Rectangle())
        .animation(drag == nil && !reduceMotion ? .spring(duration: 0.24, bounce: 0.18) : nil, value: point.x)
        .focusable(enabled)
        .focused($focused)
        .gesture(DragGesture(minimumDistance: 0)
            .updating($drag) { event, state, _ in
                state = scale.position(event, stretched: state?.value == "persistent")
            }
            .onEnded { event in
                guard enabled else { return }
                focused = true
                let step = scale.position(event, stretched: drag?.value == "persistent").value
                if step != scale.value { choose(step) }
            })
        .onKeyPress(.home) { choose(scale.steps[0]); return .handled }
        .onKeyPress(.end) { choose(scale.options[scale.options.count - 1]); return .handled }
        .onKeyPress(.pageDown) { choose(scale.adjacent(-1)); return .handled }
        .onKeyPress(.pageUp) { choose(scale.adjacent(1)); return .handled }
        .onMoveCommand { direction in
            switch direction {
            case .left, .down: choose(scale.adjacent(-1))
            case .right, .up: choose(scale.adjacent(1))
            default: break
            }
        }
        .accessibilityRepresentation {
            Slider(value: Binding(get: { scale.index }, set: { value in
                if let step = Int(exactly: value), scale.options.indices.contains(step) { choose(scale.options[step]) }
            }),
                   in: 0...Double(max(1, scale.options.count - 1)), step: 1) {
                Text("Reasoning effort")
            }
            .accessibilityValue(Self.label(point.value))
            .disabled(!enabled || scale.options.count < 2)
        }
        .help(scale.persistent == false ? "Drag or use the arrow keys to change effort."
              : "Drag past the last stop for Persistent. You can also use the arrow keys.")
    }
}

private extension Dictionary where Key == String, Value == Any {
    var slug: String { string("slug") }
}

/// A missing catalog default leaves the thumb neutral. Pressing it without
/// moving must never replace the provider default with a fixed effort.
private struct EffortScale {
    static let fixedLevels = ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
    static let width: CGFloat = 212
    static let start: CGFloat = 13
    static let span = width - 2 * start
    let steps: [String]
    let value: String
    let persistent: Bool?
    let persistentHint: String

    init(model: HelixObject, selection: String) {
        let supported = model.strings("effort_levels")
        let levels = Self.fixedLevels.filter(supported.contains)
        steps = levels.isEmpty ? [""] : levels
        value = selection.isEmpty ? model.string("default_effort") : selection
        persistent = model["persistent_available"] as? Bool
        switch persistent {
        case true:
            persistentHint = "Use Persistent reasoning"
        case false:
            persistentHint = model.string("persistent_reason", "Persistent is unavailable for this model.")
        case nil:
            persistentHint = "Try Persistent on your next task. Availability depends on your plan."
        }
    }

    var options: [String] { persistent == false ? steps : steps + ["persistent"] }
    var unavailable: Bool { !value.isEmpty && !options.contains(value) }
    var index: Double { options.firstIndex(of: value).map(Double.init) ?? Double(steps.count - 1) / 2 }

    func adjacent(_ delta: Int) -> String {
        let start = Int(delta > 0 ? floor(index) : ceil(index))
        return options[max(0, min(options.count - 1, start + delta))]
    }

    struct Point {
        let x: CGFloat
        let value: String
    }

    func x(of index: Int) -> CGFloat {
        guard steps.count > 1 else { return Self.width / 2 }
        return Self.start + Self.span * CGFloat(index) / CGFloat(steps.count - 1)
    }

    var rest: Point {
        let center = steps.firstIndex(of: value).map(x) ?? Self.width / 2
        return Point(x: value == "persistent" ? Self.start + Self.span : center, value: value)
    }

    func position(_ drag: DragGesture.Value, stretched: Bool) -> Point {
        let end = Self.start + Self.span
        let base = rest.x
        let offset = drag.startLocation.x - base
        let raw = drag.location.x - (abs(offset) < Self.start ? offset : 0)
        if abs(raw - base) < 1 && value != "persistent" { return Point(x: base, value: value) }
        if raw > end, persistent != false {
            // Resist the pull. Release below the entry threshold so a slight
            // hand tremor cannot toggle modes and repeat the haptic.
            let pull = raw - end
            let x = end + 14 * pull / (pull + 20)
            return Point(x: x, value: pull >= (stretched ? 12 : 23) ? "persistent" : steps[steps.count - 1])
        }
        let x = max(Self.start, min(end, raw))
        let index = Int(((x - Self.start) / Self.span * CGFloat(steps.count - 1)).rounded())
        return Point(x: x, value: steps[index])
    }
}

/// A stationary field with independent luminosity cycles. Only this background
/// redraws while Persistent is visible. The controls never move with the sky.
private struct PersistentSky: View {
    let active: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            LinearGradient(colors: [Color(red: 0.03, green: 0.07, blue: 0.18),
                                    Color(red: 0.10, green: 0.08, blue: 0.28),
                                    Color(red: 0.02, green: 0.04, blue: 0.15)],
                           startPoint: .topLeading, endPoint: .bottomTrailing)
            RadialGradient(colors: [Color.purple.opacity(0.49), .clear],
                           center: UnitPoint(x: 0.86, y: 0.86), startRadius: 2, endRadius: 138)
            RadialGradient(colors: [Color.blue.opacity(0.48), .clear],
                           center: UnitPoint(x: 0.16, y: 1), startRadius: 0, endRadius: 123)
            TimelineView(.animation(minimumInterval: 1 / 20, paused: !active || reduceMotion)) { frame in
                Canvas { context, size in
                    let time = reduceMotion ? 0 : frame.date.timeIntervalSinceReferenceDate
                    for index in 0..<126 {
                        let x = CGFloat((index * 71 + index * index * 31) % 293) / 293 * size.width
                        let y = CGFloat((index * 97 + index * index * 53) % 211) / 211 * size.height
                        if x > 65 && x < size.width - 65 && y < 67 { continue }
                        let phase = time * (1.2 + 0.22 * Double(index % 7)) + Double(index * 3)
                        let light = 0.50 + 0.42 * sin(phase)
                        let r: CGFloat = index.isMultiple(of: 11) ? 1.1 : (index.isMultiple(of: 3) ? 0.76 : 0.5)
                        let dot = CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r)
                        context.fill(Path(ellipseIn: dot), with: .color(.white.opacity(light)))
                    }
                    for (x, y) in [(43.0, 51.0), (210, 23), (161, 103), (238, 66)] {
                        let light = 0.60 + sin(time * 1.7 + x) * 0.32
                        let star = Path { path in
                            let center = CGPoint(x: x, y: y)
                            path.move(to: CGPoint(x: x, y: y - 4))
                            path.addQuadCurve(to: CGPoint(x: x + 3, y: y), control: center)
                            path.addQuadCurve(to: CGPoint(x: x, y: y + 4), control: center)
                            path.addQuadCurve(to: CGPoint(x: x - 3, y: y), control: center)
                            path.addQuadCurve(to: CGPoint(x: x, y: y - 4), control: center)
                        }
                        context.fill(star, with: .color(.white.opacity(light)))
                    }
                }
            }
        }
        .accessibilityHidden(true)
        .allowsHitTesting(false)
    }
}
