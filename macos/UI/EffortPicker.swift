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
            Text(verbatim: HelixFormat.modelName(model)).lineLimit(1).truncationMode(.tail)
            ZStack(alignment: .leading) {
                ForEach(EffortScale.fixedLevels + ["persistent", ""], id: \.self) { level in
                    Text(HelixEffortPicker.label(level)).hidden()
                }
                Text(HelixEffortPicker.label(effort))
                    .foregroundStyle(effort == "persistent" ? Color.helixPersistent : .helixControl)
                    .contentTransition(.opacity)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: effort)
            }
            .fixedSize()
        }
        .font(.system(size: 13))
        .padding(.horizontal, 8)
        .frame(height: 28)
        .background {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(presented ? Color.helixSelection : .helixHover)
                .opacity(hovering || presented ? 1 : 0)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovering || presented)
        }
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .onHover { hovering = $0 }
        .onChange(of: presented) { _, open in if !open { hovering = false } }
        .onDisappear { hovering = false }
    }
}

/// A fixed frame with the same rows in every state. Nothing here may change
/// the popover's size, or the track would move under the pointer.
@MainActor
struct HelixEffortPicker: View {
    let model: HelixObject
    let models: [HelixObject]
    @Binding var selection: String
    var canChange = true
    let chooseModel: (String) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    @GestureState private var drag: EffortScale.Point?
    @State private var returnEffort: String?
    @FocusState private var focused: Bool

    nonisolated static func label(_ value: String) -> String {
        switch value {
        case "none": "None"
        case "minimal": "Minimal"
        case "low": "Low"
        case "medium": "Medium"
        case "high": "High"
        case "xhigh": "Extra High"
        case "max": "Max"
        case "persistent": "Persistent"
        default: "Default"
        }
    }

    private var scale: EffortScale { EffortScale(model: model, selection: selection) }
    private var enabled: Bool { canChange && !model.flag("unavailable") }
    private var modelName: String {
        let raw = model.string("display_name")
        let formatted = HelixFormat.modelName(raw.isEmpty ? model.string("slug") : raw)
        return formatted.isEmpty ? "Choose model" : formatted
    }

    private var note: String {
        if !canChange { return "Model and effort are fixed for this task." }
        if model.flag("unavailable") { return "Choose an available model." }
        if scale.unavailable { return "Choose an available effort." }
        if scale.persistent == false { return scale.persistentHint }
        return "Keeps working through long tasks"
    }

    var body: some View {
        let scale = scale
        let point = enabled ? drag ?? scale.rest : scale.rest
        let persistent = point.value == "persistent" && scale.persistent != false
        let ink = persistent ? Color.white : .helixConversation
        let secondary = persistent ? Color.white.opacity(0.78) : .helixMuted

        VStack(spacing: 0) {
            HStack(spacing: 4) {
                modelMenu(ink: ink)
                Spacer(minLength: 0)
                HelixIconButton("arrow.counterclockwise", "Reset to model default", size: 26) { choose("") }
                    .foregroundStyle(secondary)
                    .disabled(!enabled || selection.isEmpty)
                    .opacity(selection.isEmpty ? 0 : 1)
                    .focusEffectDisabled()
            }
            .frame(height: 28)

            HStack {
                Text("Effort").foregroundStyle(secondary)
                Spacer(minLength: 0)
                Text(Self.label(point.value)).fontWeight(.medium).foregroundStyle(ink)
                    .contentTransition(.opacity)
            }
            .font(.system(size: 13))
            .padding(.top, 10)

            track(scale, point: point, persistent: persistent)
                .padding(.top, 6)
                .opacity(enabled ? 1 : 0.6)
            ticks(scale, point: point, persistent: persistent)

            Rectangle().fill(persistent ? Color.white.opacity(0.14) : .helixLine)
                .frame(height: 1).padding(.top, 10)
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Persistent").font(.system(size: 13)).foregroundStyle(ink)
                    Text(verbatim: note).font(.system(size: 11)).foregroundStyle(secondary)
                        .lineLimit(1).truncationMode(.tail).help(note)
                }
                Spacer(minLength: 0)
                Toggle("Persistent", isOn: Binding(get: { selection == "persistent" }, set: { on in
                    haptic()
                    let previous = returnEffort.flatMap { scale.steps.contains($0) ? $0 : nil }
                    choose(on ? "persistent" : previous ?? "")
                }))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .tint(.helixSwitch)
                .disabled(!enabled || scale.persistent == false)
                .help(scale.persistentHint)
            }
            .frame(height: 46)
        }
        .padding(.horizontal, EffortScale.inset)
        .padding(.top, 9).padding(.bottom, 5)
        .frame(width: 304)
        .background {
            Color.helixPopover
            // The night opens from the knob, so it reads as pulling through Max.
            PersistentSky(active: persistent)
                .mask {
                    Circle().frame(width: 720, height: 720)
                        .scaleEffect(persistent ? 1 : 0.055 * point.stretch)
                        .position(x: EffortScale.inset + min(point.x, EffortScale.end), y: 91)
                }
        }
        .clipped()
        .environment(\.colorScheme, persistent ? .dark : scheme)
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.36), value: persistent)
        .onAppear { focused = enabled }
        .onChange(of: model.string("slug")) { returnEffort = nil }
        .onChange(of: point.value) { old, new in
            if drag != nil && old != new { haptic() }
        }
    }

    /// A native menu opens over the popover and leaves its size alone.
    private func modelMenu(ink: Color) -> some View {
        Menu {
            ForEach(models, id: \.slug) { item in
                let name = HelixFormat.modelName(item.string("display_name").isEmpty ? item.slug : item.string("display_name"))
                Toggle(name, isOn: Binding(get: { item.slug == model.slug }, set: { _ in chooseModel(item.slug) }))
            }
        } label: {
            Text(verbatim: modelName).font(.system(size: 13, weight: .medium)).foregroundStyle(ink)
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .disabled(!canChange || models.isEmpty)
        .accessibilityLabel("Model")
        .accessibilityValue(modelName)
        .help("Choose a model from your ChatGPT plan")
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

    private func ticks(_ scale: EffortScale, point: EffortScale.Point, persistent: Bool) -> some View {
        ZStack(alignment: .topLeading) {
            Color.clear
            ForEach(scale.steps.indices, id: \.self) { index in
                let step = scale.steps[index]
                let current = step == point.value
                Text(step == "xhigh" ? "Extra" : step.isEmpty ? "Set by the model" : Self.label(step))
                    .font(.system(size: 11, weight: current ? .medium : .regular))
                    .foregroundStyle(persistent ? Color.white.opacity(0.78) : current ? .helixConversation : .helixMuted)
                    .fixedSize()
                    // Edge names stay inside the popover.
                    .alignmentGuide(.leading) { size in
                        let x = scale.x(of: index)
                        return -min(max(0, x - size.width / 2), EffortScale.width - size.width)
                    }
                    .onTapGesture { if !step.isEmpty { choose(step) } }
            }
        }
        .frame(width: EffortScale.width, height: 16, alignment: .topLeading)
        .accessibilityHidden(true)
    }

    private func track(_ scale: EffortScale, point: EffortScale.Point, persistent: Bool) -> some View {
        let knob = EffortScale.knob
        return ZStack(alignment: .leading) {
            Capsule().fill(persistent ? Color.white.opacity(0.22) : .helixPress)
                .frame(width: EffortScale.width, height: 4)
            Capsule().fill(persistent ? Color.white.opacity(0.85) : .helixConversation)
                .frame(width: min(EffortScale.width, max(0, point.x)), height: 4)
            ForEach(scale.steps.indices, id: \.self) { index in
                let x = scale.x(of: index)
                Circle()
                    .fill(x < point.x ? (persistent ? Color.black.opacity(0.35) : .helixPopover) : .helixFaint)
                    .frame(width: 2.5, height: 2.5)
                    .opacity(abs(x - point.x) < knob / 2 ? 0 : 1)
                    .offset(x: x - 1.25)
            }
            Circle()
                .fill(Color.white)
                .overlay(Circle().strokeBorder(Color.black.opacity(0.08), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.24), radius: 2.5, y: 1)
                .frame(width: knob, height: knob)
                .offset(x: point.x - knob / 2)
        }
        .frame(width: EffortScale.width, height: EffortScale.height, alignment: .leading)
        .contentShape(Rectangle())
        .animation(drag == nil && !reduceMotion ? .spring(response: 0.25, dampingFraction: 0.85) : nil, value: point.x)
        .focusable(enabled)
        .focused($focused)
        .focusEffectDisabled()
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
    static let inset: CGFloat = 14
    static let width: CGFloat = 304 - 2 * inset
    static let height: CGFloat = 28
    static let knob: CGFloat = 18
    static let start: CGFloat = knob / 2
    static let span = width - knob
    static let end = start + span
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
        var stretch: CGFloat = 0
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
            // Resist the pull with elastic rubber-band damping and hysteresis so
            // slight hand tremor near the edge never chatters between modes.
            let pull = raw - end
            let x = end + 18 * pull / (pull + 44)
            let entered = pull >= (stretched ? 20 : 44)
            return Point(x: x, value: entered ? "persistent" : steps[steps.count - 1],
                         stretch: min(1, pull / 44))
        }
        guard steps.count > 1 else {
            return Point(x: Self.width / 2, value: steps[0])
        }
        let x = max(Self.start, min(end, raw))
        let index = Int(((x - Self.start) / Self.span * CGFloat(steps.count - 1)).rounded())
        return Point(x: x, value: steps[index])
    }
}

/// A stationary deep-space starfield with breathing nebula washes. Only this
/// background redraws while Persistent is visible; controls stay crisp above it.
private struct PersistentSky: View {
    let active: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            LinearGradient(
                colors: [
                    Color(red: 0.03, green: 0.06, blue: 0.17),
                    Color(red: 0.09, green: 0.07, blue: 0.25),
                    Color(red: 0.03, green: 0.04, blue: 0.14),
                ],
                startPoint: .topLeading, endPoint: .bottomTrailing
            )
            RadialGradient(
                colors: [Color(red: 0.54, green: 0.24, blue: 0.88).opacity(0.50), .clear],
                center: UnitPoint(x: 0.88, y: 0.82), startRadius: 2, endRadius: 150
            )
            RadialGradient(
                colors: [Color(red: 0.14, green: 0.45, blue: 0.96).opacity(0.46), .clear],
                center: UnitPoint(x: 0.14, y: 0.96), startRadius: 0, endRadius: 135
            )
            RadialGradient(
                colors: [Color(red: 0.24, green: 0.20, blue: 0.68).opacity(0.28), .clear],
                center: UnitPoint(x: 0.50, y: 0.10), startRadius: 0, endRadius: 120
            )
            TimelineView(.animation(minimumInterval: 1 / 24, paused: !active || reduceMotion)) { frame in
                Canvas { context, size in
                    let time = reduceMotion ? 0 : frame.date.timeIntervalSinceReferenceDate
                    for index in 0..<118 {
                        let x = CGFloat((index * 71 + index * index * 31) % 293) / 293 * size.width
                        let y = CGFloat((index * 97 + index * index * 53) % 211) / 211 * size.height
                        let phase = time * (1.1 + 0.24 * Double(index % 7)) + Double(index * 3)
                        let light = 0.42 + 0.48 * (0.5 + 0.5 * sin(phase))
                        let r: CGFloat = index.isMultiple(of: 13) ? 1.15 : (index.isMultiple(of: 4) ? 0.78 : 0.48)
                        let tint = index.isMultiple(of: 9)
                            ? Color(red: 0.76, green: 0.88, blue: 1.0)
                            : (index.isMultiple(of: 11) ? Color(red: 0.90, green: 0.78, blue: 1.0) : Color.white)
                        let dot = CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r)
                        context.fill(Path(ellipseIn: dot), with: .color(tint.opacity(light)))
                    }
                    for (x, y, scale) in [(40.0, 48.0, 1.0), (222.0, 22.0, 0.9), (168.0, 108.0, 0.85), (252.0, 62.0, 1.05)] {
                        let light = 0.56 + sin(time * 1.6 + x) * 0.34
                        let arm = 4.2 * scale
                        let mid = 3.1 * scale
                        let star = Path { path in
                            let center = CGPoint(x: x, y: y)
                            path.move(to: CGPoint(x: x, y: y - arm))
                            path.addQuadCurve(to: CGPoint(x: x + mid, y: y), control: center)
                            path.addQuadCurve(to: CGPoint(x: x, y: y + arm), control: center)
                            path.addQuadCurve(to: CGPoint(x: x - mid, y: y), control: center)
                            path.addQuadCurve(to: CGPoint(x: x, y: y - arm), control: center)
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
