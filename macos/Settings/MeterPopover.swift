import AppKit
import SwiftUI

struct MeterAnchors: PreferenceKey {
    typealias Value = [HelixUsageControl.Meter: Anchor<CGRect>]
    static let defaultValue: Value = [:]
    static func reduce(value: inout Value, nextValue: () -> Value) {
        value.merge(nextValue()) { _, new in new }
    }
}

/// Present above the composer, in the chat's own window. A click outside
/// still reaches the other control on the first press.
struct MeterPopover<Panel: View>: View {
    let button: CGRect
    let width: CGFloat
    @Binding var open: Bool
    @ViewBuilder let panel: () -> Panel

    var body: some View {
        let shape = HelixShape(18, .continuous)
        let panelWidth = HelixUsageControl.panelWidth
        let left = max(8, min(button.midX - panelWidth / 2, width - panelWidth - 8))
        let gap: CGFloat = 14
        let top: CGFloat = 4
        let height = max(0, button.minY - gap - top)
        ViewThatFits(in: .vertical) {
            panel().fixedSize(horizontal: false, vertical: true)
            ScrollView { panel() }
        }
        .frame(width: panelWidth)
        .clipShape(shape)
        .background(shape.fill(Color.helixSurface))
        .overlay(shape.strokeBorder(Color.helixComposerLine))
        .overlay(alignment: .bottomLeading) {
            MeterTip().fill(Color.helixSurface)
                .overlay(MeterTip().stroke(Color.helixComposerLine))
                .frame(width: 24, height: 11)
                .offset(x: button.midX - left - 12, y: 10)
        }
        .shadow(color: .black.opacity(0.22), radius: 14, y: 5)
        .background(MeterDismissal(trigger: CGRect(x: button.minX - left, y: gap,
                                                   width: button.width, height: button.height),
                                    dismiss: { open = false }))
        .frame(height: height, alignment: .bottom)
        .offset(x: left, y: top)
    }
}

private struct MeterTip: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: .zero)
            path.addCurve(to: CGPoint(x: rect.midX, y: rect.maxY),
                          control1: CGPoint(x: 5, y: 0), control2: CGPoint(x: 9, y: rect.maxY))
            path.addCurve(to: CGPoint(x: rect.maxX, y: 0),
                          control1: CGPoint(x: 15, y: rect.maxY), control2: CGPoint(x: 19, y: 0))
        }
    }
}

private struct MeterDismissal: NSViewRepresentable {
    let trigger: CGRect
    let dismiss: () -> Void

    func makeNSView(context: Context) -> Observer { Observer() }
    func updateNSView(_ view: Observer, context: Context) {
        view.trigger = trigger
        view.dismiss = dismiss
    }

    final class Observer: NSView {
        var trigger = CGRect.zero
        var dismiss: () -> Void = {}
        private var monitor: Any?
        private var origin: HelixFocusTarget?
        override var isFlipped: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        deinit { if let monitor { NSEvent.removeMonitor(monitor) } }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            NotificationCenter.default.removeObserver(self)
            origin = window.map(HelixFocusTarget.init(in:))
            guard let window else { return }
            NotificationCenter.default.addObserver(self, selector: #selector(close),
                name: NSWindow.didResignKeyNotification, object: window)
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) {
                [weak self] event in
                MainActor.assumeIsolated { self?.handle(event) == true } ? nil : event
            }
        }

        @objc private func close() { dismiss() }

        // AppKit can route Escape to key equivalents without running local monitors.
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            event.type == .keyDown && handle(event)
        }

        private func handle(_ event: NSEvent) -> Bool {
            guard let window else { return false }
            if event.type == .keyDown {
                guard event.window === window, event.keyCode == 53, window.attachedSheet == nil,
                      !window.helixComposing, !window.helixHasPopover else { return false }
                dismiss()
                // Typing can continue behind the meter. Keep the current insertion point.
                if !(window.firstResponder is NSTextView) { origin?.restore() }
                return true
            }
            if event.window === window {
                let point = convert(event.locationInWindow, from: nil)
                if bounds.contains(point) { return false }
                // The active button handles its own toggle on mouse-up.
                if event.type == .leftMouseDown && trigger.offsetBy(dx: 0, dy: bounds.height).contains(point) {
                    return false
                }
            }
            dismiss()
            return false
        }
    }
}
