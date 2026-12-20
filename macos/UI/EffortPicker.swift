import AppKit
import QuartzCore
import SwiftUI

/// The popover follows the center of its button. Measure every label in the
/// actual proportional font so switching effort never moves the anchor.
struct HelixEffortLabel: View {
    let effort: String
    let presented: Bool
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 8) {
            Text("GPT-6.3 Astra")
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

/// The empty choice delegates the default to the profile. A catalog change
/// must never turn a saved choice into a different request.
@MainActor
struct HelixEffortPicker: View {
    let provider: HelixObject
    @Binding var selection: String
    var canChange = true
    @State private var preview: String?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    nonisolated static func label(_ value: String) -> String {
        switch value {
        case "low": "Low"
        case "medium": "Medium"
        case "high": "High"
        case "xhigh": "Extra high"
        case "max": "Max"
        case "persistent": "Persistent"
        default: "Default"
        }
    }

    private var dark: Bool { scheme == .dark }
    private var ink: Color {
        contrast == .increased ? .primary : dark ? Color(red: 0.90, green: 0.80, blue: 0.96)
                                                      : Color(red: 0.38, green: 0.19, blue: 0.51)
    }
    private var secondary: Color {
        contrast == .increased ? .primary : dark ? Color(red: 0.62, green: 0.69, blue: 0.76)
                                                      : Color(red: 0.33, green: 0.36, blue: 0.42)
    }
    private var showsPlan: Bool {
        provider.flag("connected") && provider.flag("plan_enabled")
            && !provider.string("account").isEmpty && provider.string("account") != "fixture"
    }

    var body: some View {
        let scale = EffortScale(provider: provider, selection: selection)
        let current = preview ?? scale.value
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                HelixIconButton("bolt", "Use the lowest available effort", size: 26) {
                    if let first = scale.fastest { selection = first }
                }
                .disabled(scale.fastest == nil)
                .opacity(canChange && scale.fastest != nil ? 1 : 0.5)
                Text(Self.label(current))
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(ink)
                    .frame(maxWidth: .infinity)
                HelixIconButton("arrow.counterclockwise", "Reset to default", size: 26) { selection = "" }
                    .disabled(selection.isEmpty)
                    .opacity(canChange && !selection.isEmpty ? 1 : 0.5)
            }
            .foregroundStyle(secondary)
            .disabled(!canChange)
            Text(scale.subtitle(for: current, enabled: canChange))
                .font(.system(size: 12))
                .foregroundStyle(secondary)
                .frame(height: 17)
                .lineLimit(1)
            EffortTrack(scale: scale, preview: $preview, selection: $selection)
                .frame(height: 36)
                .padding(.top, 5)
                .disabled(!canChange)
                .opacity(canChange ? 1 : 0.72)
            if canChange, let message = scale.notice {
                Text(message)
                    .font(.system(size: 11.5))
                    .multilineTextAlignment(.center)
                    .foregroundStyle(secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 4)
            }
            if showsPlan {
                HStack(spacing: 5) {
                    Text("Using ChatGPT plan")
                    Text("·").accessibilityHidden(true)
                    Button("Manage usage") { HelixFormat.manageUsage() }
                        .buttonStyle(.plain)
                        .foregroundStyle(ink)
                        .accessibilityAddTraits(.isLink)
                        .help("Open your ChatGPT usage settings")
                }
                .font(.system(size: 11.5))
                .foregroundStyle(secondary)
                .padding(.top, 4)
                .padding(.bottom, 5)
            }
        }
        .padding(.horizontal, 9)
        .padding(.top, 9)
        .padding(.bottom, 6)
        .frame(width: 256)
        .onChange(of: scale) { preview = nil }
        .onChange(of: canChange) { preview = nil }
    }
}

private struct EffortScale: Equatable {
    static let fixedLevels = ["low", "medium", "high", "xhigh", "max"]
    let account: String
    let value: String
    let steps: [String]
    let fastest: String?
    let notice: String?
    let unavailable: Set<String>
    let persistent: Bool?

    /// A plan-dependent hint replaces the subtitle in place. Inserting a new
    /// row here would resize the popover and pull the track out from the pointer.
    func subtitle(for effort: String, enabled: Bool) -> String {
        if !enabled { return "Effort is fixed for this task." }
        if effort != "persistent", unavailable.contains(effort) { return "Unavailable on this profile" }
        if effort == "persistent", persistent == nil { return "Depends on your plan" }
        return "GPT-6.3 Astra"
    }

    init(provider: HelixObject, selection: String) {
        account = provider.string("account")
        let supported = provider.strings("effort_levels")
        let current = selection.isEmpty ? provider.string("default_effort") : selection
        value = current
        fastest = Self.fixedLevels.first(where: supported.contains)
        var levels = Self.fixedLevels.filter { supported.contains($0) || current == $0 }
        if levels.isEmpty { levels = [""] }
        steps = levels + ["persistent"]
        persistent = provider["persistent_available"] as? Bool
        let reason = provider.string("persistent_reason").trimmingCharacters(in: .whitespacesAndNewlines)
        var blocked = Set(levels.filter { !$0.isEmpty && !supported.contains($0) })
        if persistent == false { blocked.insert("persistent") }
        unavailable = blocked
        if persistent == false {
            notice = reason.isEmpty ? "Persistent is unavailable on this profile." : reason
        } else {
            notice = nil
        }
    }
}

private struct EffortTrack: NSViewRepresentable {
    let scale: EffortScale
    @Binding var preview: String?
    @Binding var selection: String

    func makeNSView(context: Context) -> EffortSlider {
        let slider = EffortSlider(frame: .zero)
        slider.wantsLayer = true
        slider.isVertical = false
        slider.setAccessibilityElement(true)
        slider.setAccessibilityRole(.slider)
        slider.setAccessibilityOrientation(.horizontal)
        slider.setAccessibilityLabel("Reasoning effort")
        return slider
    }

    func updateNSView(_ slider: EffortSlider, context: Context) {
        slider.preview = { preview = $0 }
        slider.choose = { selection = $0 }
        slider.configure(scale, enabled: context.environment.isEnabled,
                         reduceMotion: context.environment.accessibilityReduceMotion)
    }
}

/// Keep native keyboard focus and slider semantics. The thumb follows the
/// pointer continuously, but only releasing it changes the request setting.
@MainActor
private final class EffortSlider: NSSlider {
    var preview: (String?) -> Void = { _ in }
    var choose: (String) -> Void = { _ in }
    private let sky = EffortSky()
    private var scale: EffortScale?
    private var displayedValue = ""
    private var reduceMotion = false
    private var tracking: CGFloat?
    private var dragOffset: CGFloat = 0
    private let radius: CGFloat = 14
    private var span: CGFloat { max(1, bounds.width - 2 * (radius + 4)) }
    private var position: CGFloat { CGFloat(doubleValue / maxValue) }
    private var thumbX: CGFloat { radius + 4 + span * (tracking ?? position) }
    private var pendingIndex: Int? {
        // A tap on an unmoved thumb must keep a provider-defined default,
        // including a neutral position between two known efforts.
        guard let tracking, abs(tracking - position) * span >= 1 else { return nil }
        return Int((tracking * maxValue).rounded())
    }

    func configure(_ next: EffortScale, enabled: Bool, reduceMotion: Bool) {
        if scale == next && isEnabled == enabled {
            if self.reduceMotion != reduceMotion {
                self.reduceMotion = reduceMotion
                updateThumb(animated: false)
            }
            return
        }
        let moving = scale?.account == next.account && scale?.value != next.value
        self.reduceMotion = reduceMotion
        isEnabled = enabled
        toolTip = enabled ? "Drag or use the arrow keys to change reasoning effort" : nil
        scale = next
        displayedValue = next.value
        tracking = nil
        minValue = 0
        maxValue = Double(next.steps.count - 1)
        doubleValue = next.steps.firstIndex(of: next.value).map(Double.init) ?? maxValue / 2
        setAccessibilityMinValue(minValue)
        setAccessibilityMaxValue(maxValue)
        setAccessibilityHelp(next.notice ?? next.subtitle(for: next.value, enabled: enabled))
        updateThumb(animated: moving)
        needsDisplay = true
    }

    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        guard let layer, let scale, bounds.width > 2 * radius else { return }
        if sky.root.superlayer !== layer { layer.addSublayer(sky.root) }
        sky.layout(bounds, scale: scale, dark: effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua)
        updateThumb(animated: false)
    }

    // AppKit uses draw instead of updateLayer for offscreen copies and printing.
    override func draw(_ dirtyRect: NSRect) {
        updateLayer()
        if let context = NSGraphicsContext.current?.cgContext { sky.root.render(in: context) }
    }

    private func updateThumb(animated: Bool) {
        guard let scale, !sky.root.bounds.isEmpty else { return }
        let current = pendingIndex.map { scale.steps[$0] } ?? displayedValue
        sky.move(to: thumbX, animated: animated, tracking: tracking != nil,
                 persistent: current == "persistent" && scale.persistent != false,
                 motion: !reduceMotion && window != nil)
    }

    override var intrinsicContentSize: NSSize { NSSize(width: NSView.noIntrinsicMetric, height: 36) }
    override var acceptsFirstResponder: Bool { isEnabled }
    override var focusRingMaskBounds: NSRect { bounds.insetBy(dx: 3, dy: 3) }
    override func drawFocusRingMask() {
        NSBezierPath(roundedRect: focusRingMaskBounds, xRadius: 15, yRadius: 15).fill()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if isEnabled, let window { window.makeFirstResponder(self) }
        updateThumb(animated: false)
    }

    override func becomeFirstResponder() -> Bool {
        focusRingType = NSApp.currentEvent?.type == .keyDown || NSApp.isFullKeyboardAccessEnabled ? .exterior : .none
        return super.becomeFirstResponder()
    }

    override func accessibilityValue() -> Any? { doubleValue }
    override func accessibilityValueDescription() -> String? { HelixEffortPicker.label(displayedValue) }

    override func accessibilityPerformIncrement() -> Bool { move(1) }
    override func accessibilityPerformDecrement() -> Bool { move(-1) }
    override func setAccessibilityValue(_ value: Any?) {
        guard let number = value as? NSNumber, number.doubleValue.isFinite,
              (minValue...maxValue).contains(number.doubleValue) else { return }
        _ = select(Int(number.doubleValue.rounded()))
    }

    private func move(_ delta: Int) -> Bool {
        guard let scale else { return false }
        let position = delta > 0 ? floor(doubleValue) : ceil(doubleValue)
        var index = Int(position) + delta
        while scale.steps.indices.contains(index) && scale.unavailable.contains(scale.steps[index]) {
            index += delta
        }
        return select(index)
    }

    private func select(_ index: Int) -> Bool {
        guard isEnabled, let scale, scale.steps.indices.contains(index) else { return false }
        let value = scale.steps[index]
        guard !scale.unavailable.contains(value) else { return false }
        displayedValue = value
        doubleValue = Double(index)
        if tracking == nil { updateThumb(animated: true) }
        choose(value)
        NSAccessibility.post(element: self, notification: .valueChanged)
        return true
    }

    override func keyDown(with event: NSEvent) {
        focusRingType = .exterior
        switch event.specialKey {
        case .leftArrow, .downArrow, .pageDown: _ = move(-1)
        case .rightArrow, .upArrow, .pageUp: _ = move(1)
        case .home: _ = select(0)
        case .end: _ = select(Int(maxValue))
        default: super.keyDown(with: event)
        }
    }

    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        window?.makeFirstResponder(self)
        focusRingType = .none
        let delta = convert(event.locationInWindow, from: nil).x - thumbX
        dragOffset = abs(delta) <= radius ? delta : 0
        follow(event, animated: abs(delta) > radius)
    }

    override func mouseDragged(with event: NSEvent) {
        if tracking != nil { follow(event) }
    }

    private func follow(_ event: NSEvent, animated: Bool = false) {
        guard let scale else { return }
        let x = convert(event.locationInWindow, from: nil).x - dragOffset
        let previous = pendingIndex
        tracking = min(1, max(0, (x - radius - 4) / span))
        if previous != pendingIndex { preview(pendingIndex.map { scale.steps[$0] }) }
        updateThumb(animated: animated)
    }

    override func mouseUp(with event: NSEvent) {
        guard tracking != nil else { return }
        follow(event)
        if let pendingIndex { _ = select(pendingIndex) }
        finishTracking()
    }

    override func cancelOperation(_ sender: Any?) {
        guard tracking != nil else { super.cancelOperation(sender); return }
        finishTracking()
    }

    private func finishTracking() {
        tracking = nil
        preview(nil)
        updateThumb(animated: true)
    }
}

/// Only the thumb moves during a drag. Core Animation composites the sky and
/// its slow light changes without a timer or per-frame SwiftUI layout.
@MainActor private final class EffortSky {
    let root = CALayer()
    private let rail = CAGradientLayer()
    private let glow = CAGradientLayer()
    private let stars = [CAShapeLayer(), CAShapeLayer(), CAShapeLayer()]
    private let stops = CAShapeLayer()
    private let thumb = CALayer()
    private let infinity = CAShapeLayer()

    init() {
        rail.masksToBounds = true
        rail.cornerRadius = 12
        for field in [rail, glow] {
            field.startPoint = CGPoint(x: 0, y: 0.5)
            field.endPoint = CGPoint(x: 1, y: 0.5)
        }
        glow.colors = [0, 0.65, 0].map {
            NSColor(srgbRed: 0.71, green: 0.39, blue: 1, alpha: $0).cgColor
        }
        glow.opacity = 0
        root.addSublayer(rail)
        rail.addSublayer(glow)
        for group in stars + [stops] {
            group.fillColor = NSColor.white.cgColor
            rail.addSublayer(group)
        }
        thumb.bounds = CGRect(x: 0, y: 0, width: 28, height: 28)
        thumb.cornerRadius = 14
        thumb.backgroundColor = NSColor.white.cgColor
        thumb.shadowRadius = 2
        thumb.shadowOffset = CGSize(width: 0, height: 1)
        thumb.shadowOpacity = 0.24
        thumb.shadowPath = CGPath(ellipseIn: thumb.bounds, transform: nil)
        root.addSublayer(thumb)
        let path = CGMutablePath()
        let center = CGPoint(x: 14, y: 14)
        path.move(to: center)
        for side: CGFloat in [-1, 1] {
            path.addCurve(to: CGPoint(x: 14 + side * 7, y: 14),
                          control1: CGPoint(x: 14 + side * 2.5, y: 14 - side * 3.5),
                          control2: CGPoint(x: 14 + side * 7, y: 14 - side * 4.2))
            path.addCurve(to: center,
                          control1: CGPoint(x: 14 + side * 7, y: 14 + side * 4.2),
                          control2: CGPoint(x: 14 + side * 2.5, y: 14 + side * 3.5))
        }
        infinity.frame = thumb.bounds
        infinity.opacity = 0
        infinity.path = path
        infinity.lineWidth = 1.35
        infinity.fillColor = nil
        infinity.strokeColor = NSColor(srgbRed: 0.42, green: 0.25, blue: 0.61, alpha: 1).cgColor
        thumb.addSublayer(infinity)
    }

    func layout(_ bounds: CGRect, scale: EffortScale, dark: Bool) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        root.frame = bounds
        rail.frame = bounds.insetBy(dx: 4, dy: 6)
        let palette = dark ? [0x30203c, 0x4d365b, 0x745681, 0x695472, 0x3e304b]
                           : [0x4e3466, 0x6a4988, 0x9a72b7, 0x967db2, 0x675287]
        rail.colors = palette.map {
            NSColor(srgbRed: CGFloat($0 >> 16) / 255, green: CGFloat(($0 >> 8) & 255) / 255,
                    blue: CGFloat($0 & 255) / 255, alpha: 1).cgColor
        }
        glow.frame = rail.bounds
        for group in stars + [stops] { group.frame = rail.bounds }
        let ticks = CGMutablePath()
        for (index, value) in scale.steps.enumerated() {
            let x = 14 + (rail.bounds.width - 28) * CGFloat(index) / CGFloat(scale.steps.count - 1)
            let diameter: CGFloat = scale.unavailable.contains(value) ? 8 : 3.5
            let spot = CGRect(x: x - diameter / 2, y: 12 - diameter / 2, width: diameter, height: diameter)
            ticks.addEllipse(in: spot)
            if scale.unavailable.contains(value) {
                ticks.addEllipse(in: spot.insetBy(dx: 1, dy: 1))
                ticks.addRect(CGRect(x: x - 3, y: 11.5, width: 6, height: 1))
            }
        }
        stops.path = ticks
        stops.fillRule = .evenOdd
        configureStars(width: rail.bounds.width)
    }

    private func configureStars(width: CGFloat) {
        let stars = [
            (17, 13, 2), (32, 8, 0), (36, 11, 1), (48, 16, 1), (56, 17, 0), (63, 17, 2),
            (70, 4, 0), (74, 5, 0), (78, 3, 2), (84, 18, 1), (84, 3, 1), (99, 8, 0),
            (109, 4, 2), (113, 5, 2), (116, 20, 1), (125, 17, 1), (135, 12, 0), (143, 3, 2),
            (143, 18, 1), (147, 21, 1), (151, 19, 1), (156, 8, 2), (159, 19, 2), (163, 19, 1),
            (167, 16, 0), (171, 5, 1), (183, 8, 0), (190, 17, 1), (199, 10, 1), (208, 6, 2),
            (214, 15, 1), (220, 8, 0)
        ]

        let paths = self.stars.map { _ in CGMutablePath() }
        for (x, y, size) in stars {
            let r = CGFloat(size) * 0.3 + 0.55
            paths[size].addEllipse(in: CGRect(x: CGFloat(x) * width / 230 - r, y: CGFloat(y) - r,
                                              width: 2 * r, height: 2 * r))
        }
        for (group, path) in zip(self.stars, paths) {
            group.path = path
            group.opacity = 0.6
        }
    }

    func move(to x: CGFloat, animated: Bool, tracking: Bool, persistent: Bool, motion: Bool) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        if thumb.position.x != x || thumb.position.y != root.bounds.midY {
            let start = animated && motion ? (thumb.presentation() ?? thumb).position.x : nil
            if thumb.animation(forKey: "settle") != nil { thumb.removeAnimation(forKey: "settle") }
            thumb.position = CGPoint(x: x, y: root.bounds.midY)
            if let start {
                let snap = CABasicAnimation(keyPath: "position.x")
                snap.fromValue = start
                snap.toValue = x
                snap.duration = 0.16
                snap.timingFunction = CAMediaTimingFunction(name: .easeOut)
                thumb.add(snap, forKey: "settle")
            }
        }
        if !motion { thumb.removeAnimation(forKey: "settle") }
        stops.opacity = tracking ? 0.95 : 0.50
        for layer in [infinity, glow] {
            let target: Float = persistent ? 1 : 0
            if !motion { layer.removeAnimation(forKey: "fade") }
            guard layer.opacity != target else { continue }
            if motion, let visible = layer.presentation() {
                let fade = CABasicAnimation(keyPath: "opacity")
                fade.fromValue = visible.opacity
                fade.toValue = target
                fade.duration = 0.14
                layer.add(fade, forKey: "fade")
            }
            layer.opacity = target
        }
        let animate = motion && persistent
        guard animate != (glow.animation(forKey: "drift") != nil) else { return }
        if animate {
            let drift = CABasicAnimation(keyPath: "transform.translation.x")
            drift.fromValue = rail.bounds.width * 0.4
            drift.toValue = -rail.bounds.width * 0.4
            drift.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            drift.autoreverses = true
            drift.repeatCount = .infinity
            drift.duration = 3.8
            glow.add(drift, forKey: "drift")
            for (index, group) in stars.enumerated() {
                let glint = CABasicAnimation(keyPath: "opacity")
                glint.fromValue = 0.48
                glint.toValue = 0.95
                glint.timingFunction = drift.timingFunction
                glint.autoreverses = true
                glint.repeatCount = .infinity
                glint.duration = 1.25 + Double(index) * 0.52
                group.add(glint, forKey: "glint")
            }
        } else {
            glow.removeAnimation(forKey: "drift")
            for group in stars { group.removeAnimation(forKey: "glint") }
        }
    }
}
