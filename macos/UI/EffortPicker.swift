import AppKit
import SwiftUI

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
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                icon("bolt", "Use the fastest available effort") {
                    if let first = scale.fastest { selection = first }
                }
                .disabled(scale.fastest == nil)
                Text(Self.label(preview ?? scale.value))
                    .font(.system(size: 14, weight: .regular, design: .monospaced))
                    .foregroundStyle(ink)
                    .frame(maxWidth: .infinity)
                icon("arrow.counterclockwise", "Reset to default") { selection = "" }
                    .disabled(selection.isEmpty)
            }
            .disabled(!canChange)
            Text("GPT-6.3 Astra")
                .font(.system(size: 12, design: .monospaced))
                .foregroundStyle(secondary)
                .frame(height: 17)
                .offset(y: -2)
            EffortTrack(scale: scale, preview: $preview, selection: $selection)
                .frame(height: 36)
                .padding(.top, 5)
                .disabled(!canChange)
                .opacity(canChange ? 1 : 0.72)
            if let message = canChange ? scale.notice : "Effort is fixed for this task." {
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
        .background(dark ? Color(red: 0.074, green: 0.155, blue: 0.218) : Color(nsColor: .windowBackgroundColor),
                    in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.13), lineWidth: 0.5)
                .allowsHitTesting(false)
        }
        .onChange(of: scale) { preview = nil }
        .onChange(of: canChange) { preview = nil }
    }

    private func icon(_ symbol: String, _ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13))
                .foregroundStyle(secondary.opacity(contrast == .increased ? 1 : dark ? 0.78 : 0.9))
                .frame(width: 24, height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(title)
        .accessibilityLabel(title)
    }
}

private struct EffortScale: Equatable {
    let account: String
    let value: String
    let steps: [String]
    let fastest: String?
    let notice: String?
    let unavailable: Set<String>

    init(provider: HelixObject, selection: String) {
        account = provider.string("account")
        let supported = provider.strings("effort_levels")
        let current = selection.isEmpty ? provider.string("default_effort") : selection
        value = current
        let order = ["low", "medium", "high", "xhigh", "max"]
        fastest = order.first(where: supported.contains)
        var levels = order.filter { supported.contains($0) || current == $0 }
        if levels.isEmpty { levels = [""] }
        steps = levels + ["persistent"]
        let persistent = provider["persistent_available"] as? Bool
        let reason = provider.string("persistent_reason").trimmingCharacters(in: .whitespacesAndNewlines)
        var blocked = Set(levels.filter { !$0.isEmpty && !supported.contains($0) })
        if persistent == false { blocked.insert("persistent") }
        unavailable = blocked
        if blocked.contains(current) && current != "persistent" {
            notice = "This effort is unavailable on this profile."
        } else if persistent == false {
            notice = reason.isEmpty ? "Persistent is unavailable on this profile." : reason
        } else if current == "persistent" && persistent == nil {
            notice = "Persistent depends on your plan."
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
        slider.isEnabled = context.environment.isEnabled
        slider.toolTip = slider.isEnabled ? "Drag or use the arrow keys to change reasoning effort" : nil
        slider.configure(scale)
    }
}

/// Keep native keyboard focus and slider semantics. The thumb follows the
/// pointer continuously, but only releasing it changes the request setting.
@MainActor
private final class EffortSlider: NSSlider {
    var preview: (String?) -> Void = { _ in }
    var choose: (String) -> Void = { _ in }
    private var scale: EffortScale?
    private var displayedValue = ""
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

    func configure(_ next: EffortScale) {
        if !isEnabled { tracking = nil }
        guard scale != next else { return }
        scale = next
        displayedValue = next.value
        tracking = nil
        minValue = 0
        maxValue = Double(next.steps.count - 1)
        doubleValue = next.steps.firstIndex(of: next.value).map(Double.init) ?? maxValue / 2
        setAccessibilityMinValue(minValue)
        setAccessibilityMaxValue(maxValue)
        setAccessibilityHelp(next.notice)
        needsDisplay = true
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
        choose(value)
        NSAccessibility.post(element: self, notification: .valueChanged)
        return true
    }

    override func keyDown(with event: NSEvent) {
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
        let delta = convert(event.locationInWindow, from: nil).x - thumbX
        dragOffset = abs(delta) <= radius ? delta : 0
        follow(event)
    }

    override func mouseDragged(with event: NSEvent) {
        if tracking != nil { follow(event) }
    }

    private func follow(_ event: NSEvent) {
        guard let scale else { return }
        let x = convert(event.locationInWindow, from: nil).x - dragOffset
        tracking = min(1, max(0, (x - radius - 4) / span))
        preview(pendingIndex.map { scale.steps[$0] })
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        guard tracking != nil else { return }
        follow(event)
        if let pendingIndex { _ = select(pendingIndex) }
        self.tracking = nil
        preview(nil)
        needsDisplay = true
    }

    override func cancelOperation(_ sender: Any?) {
        guard tracking != nil else { super.cancelOperation(sender); return }
        tracking = nil
        preview(nil)
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let scale else { return }
        let rect = NSRect(x: 4, y: bounds.midY - 12, width: bounds.width - 8, height: 24)
        let track = NSBezierPath(roundedRect: rect, xRadius: 12, yRadius: 12)
        let dark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let palette = dark ? [0x30203c, 0x4d365b, 0x745681, 0x695472, 0x3e304b]
                           : [0x4e3466, 0x6a4988, 0x9a72b7, 0x967db2, 0x675287]
        NSGradient(colors: palette.map {
            NSColor(srgbRed: CGFloat($0 >> 16) / 255, green: CGFloat(($0 >> 8) & 255) / 255,
                    blue: CGFloat($0 & 255) / 255, alpha: 1)
        })?.draw(in: track, angle: 0)
        NSGraphicsContext.saveGraphicsState()
        track.addClip()
        Self.paintStars(in: rect)
        if tracking != nil || !scale.unavailable.isEmpty {
            for index in scale.steps.indices {
                let x = radius + 4 + span * CGFloat(index) / maxValue
                if scale.unavailable.contains(scale.steps[index]) {
                    let marker = NSBezierPath(ovalIn: NSRect(x: x - 4, y: bounds.midY - 4, width: 8, height: 8))
                    marker.move(to: .init(x: x - 3, y: bounds.midY + 3))
                    marker.line(to: .init(x: x + 3, y: bounds.midY - 3))
                    NSColor.white.withAlphaComponent(0.75).setStroke()
                    marker.stroke()
                } else if tracking != nil {
                    NSColor.white.withAlphaComponent(0.9).setFill()
                    NSBezierPath(ovalIn: NSRect(x: x - 1.7, y: bounds.midY - 1.7, width: 3.4, height: 3.4)).fill()
                }
            }
        }
        NSGraphicsContext.restoreGraphicsState()

        let center = NSPoint(x: thumbX, y: bounds.midY)
        let thumb = NSBezierPath(ovalIn: NSRect(x: center.x - radius, y: center.y - radius,
                                                width: 2 * radius, height: 2 * radius))
        NSGraphicsContext.saveGraphicsState()
        let shadow = NSShadow()
        shadow.shadowColor = NSColor.black.withAlphaComponent(0.25)
        shadow.shadowOffset = NSSize(width: 0, height: -1)
        shadow.shadowBlurRadius = 3
        shadow.set()
        NSColor.white.setFill()
        thumb.fill()
        NSGraphicsContext.restoreGraphicsState()
        let current = pendingIndex.map { scale.steps[$0] } ?? displayedValue
        if current == "persistent" {
            let symbol = NSBezierPath()
            symbol.move(to: center)
            for s: CGFloat in [-1, 1] {
                symbol.curve(to: .init(x: center.x + s * 6.8, y: center.y),
                             controlPoint1: .init(x: center.x + s * 2.4, y: center.y - s * 3.1),
                             controlPoint2: .init(x: center.x + s * 6.8, y: center.y - s * 4.1))
                symbol.curve(to: center,
                             controlPoint1: .init(x: center.x + s * 6.8, y: center.y + s * 4.1),
                             controlPoint2: .init(x: center.x + s * 2.4, y: center.y + s * 3.1))
            }
            NSColor(srgbRed: 0.40, green: 0.26, blue: 0.51, alpha: 1).setStroke()
            symbol.lineWidth = 1.15
            symbol.stroke()
        }
    }

    // Fixed positions keep the sky still across redraws, including while dragging.
    private static func paintStars(in rect: NSRect) {
        let stars = [
            (17, 13, 2), (32, 8, 0), (36, 11, 1), (48, 16, 1), (56, 17, 0), (63, 17, 2),
            (70, 4, 0), (74, 5, 0), (78, 3, 2), (84, 18, 1), (84, 3, 1), (99, 8, 0),
            (109, 4, 2), (113, 5, 2), (116, 20, 1), (125, 17, 1), (135, 12, 0), (143, 3, 2),
            (143, 18, 1), (147, 21, 1), (151, 19, 1), (156, 8, 2), (159, 19, 2), (163, 19, 1),
            (167, 16, 0), (171, 5, 1), (183, 8, 0), (190, 17, 1), (199, 10, 1), (208, 6, 2),
            (214, 15, 1), (220, 8, 0)
        ]
        for (x, y, size) in stars {
            let r = CGFloat(size) * 0.3 + 0.55
            NSColor.white.withAlphaComponent(0.46 + 0.06 * CGFloat((x + y) % 5)).setFill()
            NSBezierPath(ovalIn: NSRect(x: rect.minX + CGFloat(x) * rect.width / 230 - r,
                                        y: rect.minY + CGFloat(y) - r, width: 2 * r, height: 2 * r)).fill()
        }
    }
}
