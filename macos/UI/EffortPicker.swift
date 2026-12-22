import AppKit
import SwiftUI

/// Two strands that cross at every stop. The button and the slider share it:
/// each turn that is lit is one more step of effort.
struct HelixTwist: Shape {
    let turn: CGFloat
    var flipped = false

    func path(in rect: CGRect) -> Path {
        var path = Path()
        let reach = rect.height / 2 * (flipped ? -1 : 1)
        path.move(to: CGPoint(x: rect.minX, y: rect.midY))
        for x in stride(from: 0.5, through: rect.width, by: 0.5) {
            path.addLine(to: CGPoint(x: rect.minX + x, y: rect.midY - sin(x / turn * .pi) * reach))
        }
        return path
    }
}

struct HelixTwistBar: View {
    let size: CGSize
    let turn: CGFloat
    let lit: CGFloat
    var line: CGFloat = 1.5
    var ink = Color.helixConversation
    var rest = Color.helixFaint
    /// How much of the Persistent gradient covers the ink.
    var glow: Double = 0
    @Environment(\.colorScheme) private var scheme

    private var gradient: LinearGradient {
        let colors = scheme == .dark
            ? [Color(red: 0.5, green: 0.7, blue: 1), Color(red: 0.56, green: 0.53, blue: 1), Color(red: 0.76, green: 0.64, blue: 1)]
            : [Color(red: 0.2, green: 0.46, blue: 0.9), Color(red: 0.4, green: 0.32, blue: 0.86), Color(red: 0.6, green: 0.34, blue: 0.86)]
        return LinearGradient(colors: colors, startPoint: .leading, endPoint: .trailing)
    }

    var body: some View {
        ZStack(alignment: .leading) {
            strands(rest).opacity(0.7)
            ZStack {
                strands(ink).opacity(1 - glow)
                strands(gradient).opacity(glow)
            }
            // The mask is wider than the strands so round caps stay whole.
            .mask(alignment: .leading) { Rectangle().frame(width: lit > 0 ? lit + line : 0).padding(-line) }
        }
        .frame(width: size.width, height: size.height)
        .accessibilityHidden(true)
    }

    private func strands(_ style: some ShapeStyle) -> some View {
        let stroke = StrokeStyle(lineWidth: line, lineCap: .round, lineJoin: .round)
        return ZStack {
            HelixTwist(turn: turn, flipped: true).stroke(style, style: stroke).opacity(0.5)
            HelixTwist(turn: turn).stroke(style, style: stroke)
        }
        .padding(.vertical, line / 2)
        .frame(width: size.width, height: size.height)
    }
}

/// As wide as its text. The trailing edge stays put in the composer, and the
/// popover hangs from `anchorWidth` there, so a longer effort grows to the left
/// without moving it. Only the model name may truncate in a split view.
struct HelixEffortLabel: View {
    static let anchorWidth: CGFloat = 120
    private static let turn: CGFloat = 6
    let model: String
    let effort: String
    let levels: [String]
    let presented: Bool
    var fast = false
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The brand is in the popover and the tooltip. Here the family name leads.
    private var name: String {
        let full = HelixFormat.modelName(model)
        return full.hasPrefix("GPT-") && full.contains(" ") ? String(full.dropFirst(4)) : full
    }

    var body: some View {
        let persistent = effort == "persistent"
        let steps = EffortScale.fixedLevels.filter(levels.contains)
        let lit = persistent ? steps.count : steps.firstIndex(of: effort).map { $0 + 1 } ?? 0
        HStack(spacing: 8) {
            Text(verbatim: name).fontWeight(.medium).foregroundStyle(Color.helixConversation)
                .lineLimit(1).truncationMode(.tail)
            HStack(spacing: 7) {
                if steps.count > 1 {
                    HelixTwistBar(size: CGSize(width: Self.turn * CGFloat(steps.count), height: 9), turn: Self.turn,
                                  lit: Self.turn * CGFloat(lit), line: 1.25, glow: persistent ? 1 : 0)
                }
                Text(HelixEffortPicker.label(effort))
                    .foregroundStyle(persistent ? Color.helixPersistent : .helixOutput)
                    .contentTransition(.opacity)
                if fast && !persistent {
                    Image(systemName: "bolt.fill").font(.system(size: 10)).foregroundStyle(Color.helixAmber)
                        .padding(.leading, -2)
                }
            }
            .fixedSize()
        }
        .font(.system(size: 13))
        .padding(.horizontal, 10)
        .frame(height: 30)
        .background {
            HelixShape(10, .continuous)
                .fill(presented ? Color.helixSelection : .helixHover)
                .opacity(hovering || presented ? 1 : 0)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovering || presented)
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.22), value: effort)
        .contentShape(HelixShape(10, .continuous))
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
    var fast: Binding<Bool> = .constant(false)
    let chooseModel: (String) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    @GestureState private var drag: EffortScale.Point?
    @State private var returnEffort: String?
    @State private var motion = HelixSkyMotion()
    @FocusState private var focused: Bool

    /// The middle of the track, where the night opens.
    private static let trackY: CGFloat = 85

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

    private static func meaning(_ value: String) -> String {
        switch value {
        case "none", "minimal", "low": "Quick answers"
        case "medium": "Everyday work"
        case "high": "Harder problems"
        case "xhigh": "Complex, longer tasks"
        case "max": "The most thinking"
        case "persistent": "Keeps going on its own"
        default: "Set by the model"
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
        return "Up to 24 hours"
    }
    private var fastAvailable: Bool { model.flag("fast_available") }

    var body: some View {
        let scale = scale
        let point = enabled ? drag ?? scale.rest : scale.rest
        let persistent = point.value == "persistent" && scale.persistent != false
        // The sky covers the text before the pull latches.
        let reveal = persistent ? 1 : point.stretch * 0.85
        let night = reveal >= 0.6
        let ink = night ? Color.white : .helixConversation
        let secondary = night ? Color.white.opacity(0.78) : .helixMuted

        VStack(spacing: 0) {
            HStack(spacing: 4) {
                modelMenu(ink: ink).padding(.leading, -3)
                Spacer(minLength: 0)
                HelixIconButton("arrow.counterclockwise", "Reset to model default", size: 26) { choose(""); fast.wrappedValue = false }
                    .foregroundStyle(secondary)
                    .disabled(!enabled || selection.isEmpty && !fast.wrappedValue)
                    .opacity(selection.isEmpty && !fast.wrappedValue ? 0 : 1)
                    .focusEffectDisabled()
                    .padding(.trailing, -6)
            }
            .frame(height: 28)

            HStack(alignment: .firstTextBaseline) {
                Text(Self.label(point.value)).font(.system(size: 15, weight: .semibold)).foregroundStyle(ink)
                Spacer(minLength: 0)
                Text(Self.meaning(point.value)).font(.system(size: 12)).foregroundStyle(secondary)
            }
            .contentTransition(.opacity)
            .frame(height: 18)
            .padding(.top, 10)

            track(scale, point: point, persistent: night)
                .padding(.top, 6)
                .opacity(enabled ? 1 : 0.6)
            ticks(scale, point: point, persistent: night)

            Rectangle().fill(night ? Color.white.opacity(0.14) : .helixLine)
                .frame(height: 1).padding(.top, 10)
            option("Fast", icon: "bolt.fill", tint: .helixAmber,
                   note: persistent ? "Off while Persistent is on"
                       : fastAvailable ? "Quicker replies, more usage" : "Not available for this model",
                   isOn: Binding(get: { fast.wrappedValue && fastAvailable && !persistent },
                                 set: { haptic(); fast.wrappedValue = $0 }),
                   allowed: fastAvailable && !persistent, night: night)
                .help(model.string("fast_note"))
                .padding(.top, 5)
            option("Persistent", icon: "infinity", tint: .helixSwitch, note: note,
                   isOn: Binding(get: { selection == "persistent" }, set: { on in
                       haptic()
                       let previous = returnEffort.flatMap { scale.steps.contains($0) ? $0 : nil }
                       choose(on ? "persistent" : previous ?? "")
                   }),
                   allowed: scale.persistent != false, night: night)
                .help(scale.persistentHint)
        }
        .padding(.horizontal, EffortScale.inset)
        .padding(.top, 9).padding(.bottom, 5)
        .frame(width: 304)
        .background {
            Color.helixPopover
            // The night opens from the knob, so it reads as pulling through Max.
            ZStack {
                LinearGradient(colors: [Color(red: 0.04, green: 0.06, blue: 0.16), Color(red: 0.08, green: 0.07, blue: 0.25)],
                               startPoint: .topLeading, endPoint: .bottomTrailing)
                if HelixSky.Renderer.pipeline != nil {
                    HelixSky(motion: motion, active: reveal > 0, still: reduceMotion)
                }
            }
            .mask {
                RadialGradient(stops: [.init(color: .black, location: 0.86), .init(color: .clear, location: 1)],
                               center: .center, startRadius: 0, endRadius: 640)
                    .frame(width: 1280, height: 1280)
                    .scaleEffect(max(0.001, persistent ? 1 : reveal * 0.75))
                    .position(x: EffortScale.inset + min(point.x, EffortScale.end), y: Self.trackY)
            }
            .opacity(min(1, reveal * 1.6))
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
        .clipped()
        .environment(\.colorScheme, night ? .dark : scheme)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.32), value: persistent)
        .animation(reduceMotion || drag != nil ? nil : .easeOut(duration: 0.32), value: point.stretch)
        .onAppear {
            focused = enabled
            motion.origin = CGPoint(x: EffortScale.inset + min(point.x, EffortScale.end), y: Self.trackY)
        }
        .onChange(of: point.x) { _, x in motion.origin.x = EffortScale.inset + min(x, EffortScale.end) }
        .onChange(of: point.stretch) { _, pull in motion.pull = Float(pull) * 0.45 }
        .onChange(of: selection) { _, value in if value == "persistent" { motion.burst() } }
        .onChange(of: model.string("slug")) { returnEffort = nil }
        .onChange(of: point.value) { old, new in
            if drag != nil && old != new { haptic() }
        }
    }

    private func option(_ title: String, icon: String, tint: Color, note: String, isOn: Binding<Bool>,
                        allowed: Bool, night: Bool) -> some View {
        HStack(spacing: 10) {
            Image(systemName: icon).font(.system(size: 12, weight: .medium))
                .foregroundStyle(isOn.wrappedValue ? (night ? Color.white : tint) : night ? .white.opacity(0.8) : .helixOutput)
                .frame(width: 26, height: 26)
                .background(night ? Color.white.opacity(0.12) : isOn.wrappedValue ? tint.opacity(0.16) : .helixTint,
                            in: HelixShape(7, .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.system(size: 13, weight: .medium)).foregroundStyle(night ? Color.white : .helixConversation)
                Text(verbatim: note).font(.system(size: 11)).foregroundStyle(night ? Color.white.opacity(0.78) : .helixMuted)
                    .lineLimit(1).truncationMode(.tail)
            }
            Spacer(minLength: 0)
            Toggle(title, isOn: isOn).labelsHidden().toggleStyle(.switch).controlSize(.small).tint(tint)
                .disabled(!enabled || !allowed)
        }
        .frame(height: 40)
        .opacity(allowed ? 1 : 0.55)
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
            // The strands cross under every stop.
            HelixTwistBar(size: CGSize(width: EffortScale.span, height: 10),
                          turn: scale.steps.count > 1 ? EffortScale.span / CGFloat((scale.steps.count - 1) * 4) : EffortScale.span / 16,
                          lit: min(EffortScale.span, max(0, point.x - EffortScale.start)),
                          ink: persistent ? .white : .helixConversation,
                          rest: persistent ? Color.white.opacity(0.5) : .helixFaint,
                          glow: point.value == "persistent" ? 1 : point.stretch)
                .offset(x: EffortScale.start)
            // The knob stretches like a drop while it is pulled past Max.
            HelixShape(knob / 2, .circular)
                .fill(Color.helixKnob)
                .overlay(HelixShape(knob / 2, .circular).strokeBorder(
                    HelixStyle.current.inks ? Color.helixConversation : Color.black.opacity(0.08),
                    lineWidth: HelixStyle.current.inks ? 1 : 0.5))
                .shadow(color: .black.opacity(0.24), radius: 2.5, y: 1)
                .frame(width: knob + (drag == nil ? 0 : point.stretch * 10), height: knob)
                .offset(x: point.x - knob / 2 - (drag == nil ? 0 : point.stretch * 10))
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
