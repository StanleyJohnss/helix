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
                .fill(Color.helixTint)
                .opacity(hovering || presented ? 1 : 0)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovering || presented)
        }
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .onHover { hovering = $0 }
        .onChange(of: presented) { _, open in if !open { hovering = false } }
        .onDisappear { hovering = false }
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
    @Environment(\.colorScheme) private var scheme
    @GestureState private var drag: EffortScale.Point?
    @State private var returnEffort: String?
    @State private var hoveringInfinity = false
    @State private var hoveringModel = false
    @State private var choosingModel = false
    @State private var hoveredModelSlug: String?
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
    private var fade: Animation? { reduceMotion ? nil : .easeInOut(duration: 0.34) }
    private var modelName: String {
        let raw = model.string("display_name")
        let formatted = HelixFormat.modelName(raw.isEmpty ? model.string("slug") : raw)
        return formatted.isEmpty ? "Choose model" : formatted
    }

    var body: some View {
        let scale = scale
        let point = enabled ? drag ?? scale.rest : scale.rest
        let persistent = !choosingModel && point.value == "persistent" && scale.persistent != false
        let effectiveDark = persistent || scheme == .dark
        let ink = persistent ? Color.white : .helixConversation
        let secondary = persistent ? Color.white.opacity(0.84) : .helixOutput

        Group {
            if choosingModel {
                modelSelector
            } else {
                effortContent(scale: scale, point: point, persistent: persistent,
                              effectiveDark: effectiveDark, ink: ink, secondary: secondary)
            }
        }
        .frame(width: 298)
        .background {
            Color.helixSurface
            PersistentSky(active: persistent).opacity(persistent ? 1 : 0)
        }
        .environment(\.colorScheme, persistent ? .dark : scheme)
        .animation(fade, value: persistent)
        .onAppear { focused = enabled && !choosingModel }
        .onChange(of: choosingModel) { _, picking in
            hoveringModel = false
            hoveringInfinity = false
            hoveredModelSlug = nil
            if !picking { focused = enabled }
        }
        .onChange(of: model.string("slug")) {
            returnEffort = nil
            hoveringInfinity = false
        }
        .onChange(of: point.value) { oldValue, newValue in
            if drag != nil && oldValue != newValue { haptic() }
        }
    }

    private func effortContent(scale: EffortScale, point: EffortScale.Point, persistent: Bool,
                               effectiveDark: Bool, ink: Color, secondary: Color) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                HelixIconButton("bolt", "Use the lowest available effort", size: 26) {
                    choose(scale.steps[0])
                }
                .disabled(!enabled || scale.steps[0].isEmpty)
                .focusEffectDisabled()

                Text(model.flag("unavailable") ? "Model unavailable" : Self.label(point.value))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(ink)
                    .frame(maxWidth: .infinity)
                    .contentTransition(.opacity)

                HelixIconButton("arrow.counterclockwise", "Reset to model default", size: 26) {
                    choose("")
                }
                .disabled(!enabled || selection.isEmpty)
                .focusEffectDisabled()
            }
            .foregroundStyle(secondary)
            .frame(height: 28)

            modelTrigger(secondary: secondary)
                .frame(height: 24)

            Group {
                if scale.options == [""] && !scale.unavailable && enabled {
                    Text("This model sets its own effort.")
                        .font(.callout).foregroundStyle(secondary)
                        .frame(height: EffortScale.height)
                } else {
                    HStack(spacing: 10) {
                        track(scale, point: point, persistent: persistent, effectiveDark: effectiveDark)
                        persistentButton(scale, point: point, selected: persistent, effectiveDark: effectiveDark)
                    }
                    .opacity(enabled ? 1 : 0.65)
                }
            }
            .padding(.top, 13)

            if !canChange {
                Text("Model and effort are fixed for this task.")
                    .font(.callout).foregroundStyle(secondary).padding(.top, 8)
            } else if model.flag("unavailable") || scale.unavailable {
                Text(model.flag("unavailable") ? "Choose an available model." : "Choose an available effort.")
                    .font(.callout).foregroundStyle(secondary).padding(.top, 8)
            }
        }
        .padding(.horizontal, 15)
        .padding(.vertical, 13)
    }

    private func modelTrigger(secondary: Color) -> some View {
        let interactive = canChange && !models.isEmpty
        return Button {
            guard interactive else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) {
                choosingModel = true
            }
        } label: {
            HStack(spacing: 4) {
                Text(verbatim: modelName).font(.system(size: 13)).lineLimit(1)
                if interactive {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .opacity(0.8)
                }
            }
            .foregroundStyle(secondary)
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(hoveringModel && interactive ? Color.helixTint : .clear,
                        in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .disabled(!interactive)
        .onHover { hoveringModel = $0 && interactive }
        .accessibilityLabel("Model")
        .accessibilityValue(modelName)
        .help(interactive ? "Choose a model from your ChatGPT plan" : modelName)
    }

    private var modelSelector: some View {
        let selectedSlug = model.string("slug")
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button {
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) {
                        choosingModel = false
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 11, weight: .semibold))
                        Text("Select model")
                            .font(.system(size: 13, weight: .medium))
                    }
                    .foregroundStyle(Color.helixOutput)
                    .padding(.horizontal, 6)
                    .frame(height: 24)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .focusEffectDisabled()
                .onExitCommand { choosingModel = false }
                Spacer(minLength: 0)
            }

            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    if model.flag("unavailable") {
                        HStack {
                            Text(verbatim: modelName + " (unavailable)")
                                .font(.system(size: 13))
                                .foregroundStyle(Color.helixMuted)
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 9)
                        .frame(height: 30)
                    }
                    ForEach(models, id: \.slug) { item in
                        let slug = item.slug
                        let isSelected = slug == selectedSlug
                        let displayName = HelixFormat.modelName(item.string("display_name").isEmpty ? slug : item.string("display_name"))
                        Button {
                            chooseModel(slug)
                            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) {
                                choosingModel = false
                            }
                        } label: {
                            HStack(spacing: 8) {
                                Text(verbatim: displayName)
                                    .font(.system(size: 13, weight: isSelected ? .medium : .regular))
                                    .foregroundStyle(Color.helixConversation)
                                    .lineLimit(1)
                                Spacer(minLength: 8)
                                if isSelected {
                                    Image(systemName: "checkmark")
                                        .font(.system(size: 11.5, weight: .semibold))
                                        .foregroundStyle(Color.helixConversation)
                                }
                            }
                            .padding(.horizontal, 9)
                            .frame(height: 30)
                            .background(hoveredModelSlug == slug || isSelected ? Color.helixTint : .clear,
                                        in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .focusEffectDisabled()
                        .onHover { inside in
                            if inside { hoveredModelSlug = slug }
                            else if hoveredModelSlug == slug { hoveredModelSlug = nil }
                        }
                    }
                }
            }
            .helixCleanScroll()
            .frame(maxHeight: 248)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 11)
        .onKeyPress(.escape) {
            choosingModel = false
            return .handled
        }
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

    private func persistentButton(_ scale: EffortScale, point: EffortScale.Point,
                                  selected: Bool, effectiveDark: Bool) -> some View {
        let stretchProgress = min(1, max(0, point.stretch))
        let restingFill = effectiveDark
            ? Color.white.opacity(hoveringInfinity ? 1.0 : 0.92)
            : Color.black.opacity(hoveringInfinity ? 0.13 : 0.075)
        let glyphColor: Color = selected
            ? Color(red: 0.36, green: 0.28, blue: 0.88)
            : effectiveDark ? Color(red: 0.14, green: 0.15, blue: 0.18) : Color.helixConversation

        return Button {
            if !selected { haptic() }
            let previous = returnEffort.flatMap { scale.steps.contains($0) ? $0 : nil }
            choose(selected ? previous ?? "" : "persistent")
            focused = true
        } label: {
            Image(systemName: "infinity")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(glyphColor)
                .frame(width: EffortScale.height, height: EffortScale.height)
                .background(selected ? Color.white : restingFill, in: Circle())
                .overlay {
                    Circle().strokeBorder(
                        !selected && stretchProgress > 0.25 ? Color.purple.opacity(0.4 * stretchProgress) : .clear,
                        lineWidth: 1.5
                    )
                }
                .shadow(color: selected
                        ? Color(red: 0.62, green: 0.35, blue: 0.98).opacity(0.75)
                        : Color.purple.opacity(0.45 * stretchProgress),
                        radius: selected ? 10 : 6 * stretchProgress)
                .scaleEffect(selected ? (hoveringInfinity ? 1.04 : 1.0) : 1.0 + 0.06 * stretchProgress)
                .animation(reduceMotion ? nil : .spring(response: 0.24, dampingFraction: 0.78), value: selected)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .disabled(!enabled || scale.persistent == false)
        .onHover { hoveringInfinity = $0 && enabled && scale.persistent != false }
        .accessibilityLabel("Persistent")
        .accessibilityAddTraits(selected ? [.isSelected] : [])
        .help(scale.persistentHint)
    }

    private func track(_ scale: EffortScale, point: EffortScale.Point,
                       persistent: Bool, effectiveDark: Bool) -> some View {
        let radius = EffortScale.height / 2
        let blueGradient = LinearGradient(
            colors: [Color(red: 0.13, green: 0.50, blue: 0.95), Color(red: 0.18, green: 0.56, blue: 0.99)],
            startPoint: .leading, endPoint: .trailing
        )
        let cosmicGradient = LinearGradient(
            colors: [
                Color(red: 0.17, green: 0.76, blue: 0.98),
                Color(red: 0.22, green: 0.50, blue: 0.98),
                Color(red: 0.51, green: 0.33, blue: 0.96),
                Color(red: 0.78, green: 0.36, blue: 0.94),
            ],
            startPoint: .leading, endPoint: .trailing
        )
        let trackFill = effectiveDark
            ? Color.white.opacity(persistent ? 0.14 : 0.12)
            : Color.black.opacity(0.08)
        let filledWidth = max(EffortScale.height, min(EffortScale.width + 10, point.x + radius))
        let cosmicAmount = persistent ? 1.0 : min(1, max(0, point.stretch))

        return ZStack(alignment: .leading) {
            Capsule(style: .continuous)
                .fill(trackFill)
                .frame(width: EffortScale.width, height: EffortScale.height)

            Capsule(style: .continuous)
                .fill(blueGradient)
                .overlay {
                    Capsule(style: .continuous)
                        .fill(cosmicGradient)
                        .opacity(cosmicAmount)
                }
                .frame(width: filledWidth, height: EffortScale.height)
                .shadow(color: Color(red: 0.35, green: 0.48, blue: 0.99).opacity(0.55 * cosmicAmount), radius: 8)

            ForEach(scale.steps.indices, id: \.self) { index in
                let x = scale.x(of: index)
                let covered = abs(x - point.x) < 13
                let filled = x < point.x
                Circle()
                    .fill(filled
                          ? Color.white.opacity(0.58)
                          : (effectiveDark ? Color.white.opacity(0.32) : Color.black.opacity(0.24)))
                    .frame(width: 4.5, height: 4.5)
                    .opacity(covered ? 0 : 1)
                    .offset(x: x - 2.25)
            }

            Circle()
                .fill(Color.white)
                .overlay {
                    Circle().strokeBorder(
                        effectiveDark ? Color.white.opacity(0.25) : Color.black.opacity(0.08),
                        lineWidth: 0.6
                    )
                }
                .shadow(color: persistent
                        ? Color(red: 0.62, green: 0.42, blue: 0.99).opacity(0.55)
                        : Color.black.opacity(effectiveDark ? 0.28 : 0.18),
                        radius: persistent ? 6 : 3, y: persistent ? 0 : 1)
                .frame(width: EffortScale.height, height: EffortScale.height)
                .scaleEffect(drag != nil ? 1.03 : 1.0)
                .offset(x: point.x - radius)
        }
        .frame(width: EffortScale.width, height: EffortScale.height, alignment: .leading)
        .contentShape(Rectangle())
        .animation(drag == nil && !reduceMotion ? .spring(response: 0.25, dampingFraction: 0.80) : nil, value: point.x)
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
    static let width: CGFloat = 222
    static let height: CGFloat = 36
    static let start: CGFloat = height / 2
    static let span = width - height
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
            let x = end + 12 * pull / (pull + 18)
            let entered = pull >= (stretched ? 10 : 20)
            return Point(x: x, value: entered ? "persistent" : steps[steps.count - 1],
                         stretch: min(1, pull / 20))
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
                        if x > 76 && x < size.width - 76 && y < 60 { continue }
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
