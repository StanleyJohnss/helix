import AppKit
import SwiftUI

/// A list that continues past its edge fades out there, and ends clean when it does not.
struct HelixFadingScroll<Content: View>: View {
    var onOverflow: ((Bool) -> Void)? = nil
    @ViewBuilder let content: Content
    @State private var above = false
    @State private var below = false

    var body: some View {
        GeometryReader { area in
            let height = area.size.height
            ScrollView {
                content.onGeometryChange(for: [Bool].self, of: { layout in
                    let frame = layout.frame(in: .named("helix-fade"))
                    return [frame.minY < -2, frame.maxY > height + 2]
                }, action: { edges in
                    above = edges[0]
                    if below != edges[1] {
                        below = edges[1]
                        onOverflow?(below)
                    }
                })
            }
            .coordinateSpace(name: "helix-fade")
            .overlay(alignment: .top) { HelixEdgeFade(edge: .top, visible: above) }
            .overlay(alignment: .bottom) { HelixEdgeFade(edge: .bottom, visible: below) }
        }
    }
}

struct HelixEdgeFade: View {
    let edge: VerticalEdge
    let visible: Bool

    var body: some View {
        LinearGradient(colors: [.helixSidebar, .helixSidebar.opacity(0)],
                       startPoint: edge == .top ? .top : .bottom, endPoint: edge == .top ? .bottom : .top)
            .frame(height: edge == .top ? 20 : 44)
            .opacity(visible ? 1 : 0)
            .helixMotion(HelixMotion.quick, value: visible)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// Keys for the open detail page. A text field or the composer keeps its own
/// keys, which a SwiftUI keyboard shortcut would take from it.
struct HelixDetailKeys: NSViewRepresentable {
    let back: () -> Void
    let step: (Int) -> Void

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.back = back
        view.step = step
    }

    final class Monitor: NSView {
        var back: () -> Void = {}
        var step: (Int) -> Void = { _ in }
        private var monitor: Any?

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        deinit { if let monitor { NSEvent.removeMonitor(monitor) } }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            guard window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                MainActor.assumeIsolated { self?.handle(event) == true } ? nil : event
            }
        }

        func handle(_ event: NSEvent) -> Bool {
            guard let window, event.window === window, window.attachedSheet == nil,
                  (window.firstResponder as? NSTextView)?.isEditable != true,
                  !window.helixHasPopover, !HelixQuickOpenState.shared.presented,
                  !HelixBrowserBroker.shared.workspace.hasFocus(in: window),
                  !HelixBrowserBroker.shared.hasBrowserFocus(in: window) else { return false }
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            switch event.keyCode {
            case 53 where modifiers.isEmpty: back()
            case 126 where modifiers == .option: step(-1)
            case 125 where modifiers == .option: step(1)
            default: return false
            }
            return true
        }
    }
}
