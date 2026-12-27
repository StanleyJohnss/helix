import AppKit
import SwiftUI

/// One set of curves for the whole app. Keyboard navigation stays instant,
/// and Reduce Motion removes every movement below.
enum HelixMotion {
    static let quick = Animation.timingCurve(0.16, 1, 0.3, 1, duration: 0.16)
    static let out = Animation.timingCurve(0.16, 1, 0.3, 1, duration: 0.28)
    static let slide = Animation.timingCurve(0.16, 1, 0.3, 1, duration: 0.36)
    static let spring = Animation.spring(response: 0.32, dampingFraction: 0.72)

    /// Rows rise a little as they arrive and only fade as they leave.
    static let row = AnyTransition.asymmetric(insertion: .offset(y: 6).combined(with: .opacity), removal: .opacity)
    /// The shelf comes up from behind the composer.
    static let shelf = AnyTransition.asymmetric(insertion: .offset(y: 28).combined(with: .opacity), removal: .opacity)

    static let navigation = Animation.easeInOut(duration: 0.24)

    static func page(from distance: CGFloat) -> AnyTransition {
        .modifier(active: HelixPagePhase(progress: 0, distance: distance),
                  identity: HelixPagePhase(progress: 1, distance: distance))
    }
}

/// Header, list and detail share one clock. Only the faint ends of the fades
/// overlap, so the two pages never compete for the reader's attention.
struct HelixPagePhase: ViewModifier, Animatable {
    var progress: CGFloat
    let distance: CGFloat

    var animatableData: CGFloat {
        get { progress }
        set { progress = newValue }
    }

    func body(content: Content) -> some View {
        content
            .offset(x: distance * (1 - progress))
            .opacity(max(0, (progress - 0.45) / 0.55))
    }
}

extension View {
    /// Animates a change of `value`, except with Reduce Motion.
    func helixMotion<V: Equatable>(_ animation: Animation = HelixMotion.out, value: V) -> some View {
        modifier(HelixMotionModifier(animation: animation, value: value))
    }

    /// A slow light passes over the action that is happening right now.
    /// Use it on one line of text, only while the work is live.
    @ViewBuilder func helixLit(_ live: Bool = true) -> some View {
        if live { modifier(HelixLitModifier()) } else { self }
    }
}

/// Lets a new row arrive without animating the layout around it, so a long
/// chat keeps its scroll position.
struct HelixEntrance: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var shown: Bool
    private let rise: CGFloat

    init(active: Bool, rise: CGFloat = 6) {
        _shown = State(initialValue: !active)
        self.rise = rise
    }

    func body(content: Content) -> some View {
        content
            .opacity(shown || reduceMotion ? 1 : 0)
            .offset(y: shown || reduceMotion ? 0 : rise)
            .onAppear {
                guard !shown else { return }
                withAnimation(reduceMotion ? nil : HelixMotion.out) { shown = true }
            }
    }
}

private struct HelixMotionModifier<V: Equatable>: ViewModifier {
    let animation: Animation
    let value: V
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    func body(content: Content) -> some View { content.animation(reduceMotion ? nil : animation, value: value) }
}

extension EnvironmentValues {
    @Entry var helixWindowVisible = true
}

/// Some stacks deliberately keep offscreen rows mounted for scroll stability
/// and keyboard navigation. Only loop while the mark can be seen.
struct HelixVisibleMotion<Content: View>: View {
    @ViewBuilder let content: (Bool) -> Content
    @Environment(\.helixWindowVisible) private var windowVisible
    @State private var inViewport = true

    var body: some View {
        content(windowVisible && inViewport)
            .onGeometryChange(for: Bool.self) { geometry in
                guard let viewport = geometry.bounds(of: .scrollView) else { return true }
                return viewport.intersects(CGRect(origin: .zero, size: geometry.size))
            } action: { inViewport = $0 }
    }
}

private struct HelixLitModifier: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    func body(content: Content) -> some View {
        content.overlay {
            if !reduceMotion {
                HelixVisibleMotion { visible in
                    if visible { HelixSweep().mask { content } } else { Color.clear }
                }
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
    }
}

/// The light runs on the compositor, so a live label costs no redraws.
private struct HelixSweep: NSViewRepresentable {
    func makeNSView(context: Context) -> SweepView { SweepView() }
    func updateNSView(_ view: SweepView, context: Context) {}

    final class SweepView: NSView {
        private let light = CAGradientLayer()

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layer?.masksToBounds = true
            light.startPoint = CGPoint(x: 0, y: 0.5)
            light.endPoint = CGPoint(x: 1, y: 0.5)
            light.locations = [0, 0.4, 0.5, 0.6, 1]
            layer?.addSublayer(light)
        }

        required init?(coder: NSCoder) { nil }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            paint()
            run()
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            paint()
        }

        override func layout() {
            super.layout()
            guard light.bounds.width != bounds.width * 2 || light.bounds.height != bounds.height else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            light.frame = CGRect(x: -bounds.width, y: 0, width: bounds.width * 2, height: bounds.height)
            CATransaction.commit()
            run()
        }

        private func paint() {
            effectiveAppearance.performAsCurrentDrawingAppearance {
                let ink = NSColor(Color.helixConversation)
                light.colors = [0, 0, 1, 0, 0].map { ink.withAlphaComponent($0).cgColor }
            }
        }

        private func run() {
            light.removeAnimation(forKey: "sweep")
            guard window != nil, bounds.width > 0 else { return }
            let sweep = CABasicAnimation(keyPath: "transform.translation.x")
            sweep.fromValue = 0
            sweep.toValue = bounds.width
            sweep.duration = 2.6
            sweep.repeatCount = .infinity
            sweep.isRemovedOnCompletion = false
            light.add(sweep, forKey: "sweep")
        }
    }
}

/// A segmented control with a thumb that slides between its choices.
struct HelixSegments<Value: Hashable>: View {
    let id: String
    let label: String
    let items: [(value: Value, title: String, icon: HelixIcon?)]
    @Binding var selection: Value
    /// Only the chosen segment shows its title.
    var tight = false
    /// The segments share the whole width.
    var fill = false
    @Namespace private var space

    var body: some View {
        HStack(spacing: 0) {
            ForEach(items, id: \.value) { item in
                let on = item.value == selection
                Button { selection = item.value } label: {
                    HStack(spacing: 6) {
                        if let icon = item.icon { HelixGlyph(icon, size: 14) }
                        if !tight || on { Text(item.title).font(.system(size: 12, weight: .medium)).lineLimit(1) }
                    }
                    .frame(maxWidth: fill ? .infinity : nil)
                    .foregroundStyle(on ? Color.helixConversation : .helixMuted)
                    .padding(.horizontal, 10).frame(height: 24)
                    .background {
                        if on {
                            HelixShape(7, .continuous).fill(Color.helixSurface)
                                .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 0.5))
                                .shadow(color: .black.opacity(0.12), radius: 1, y: 0.5)
                                .matchedGeometryEffect(id: "thumb", in: space)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(tight && !on ? item.title : "")
                .accessibilityLabel(item.title)
                .accessibilityIdentifier("helix.\(id).\(item.value)")
                .accessibilityHint("Shows \(item.title).")
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Color.helixTint, in: HelixShape(9, .continuous))
        .helixMotion(HelixMotion.spring, value: selection)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
        .accessibilityValue(items.first { $0.value == selection }?.title ?? "")
    }
}
