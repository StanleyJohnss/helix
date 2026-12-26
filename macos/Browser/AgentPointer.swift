import AppKit
import SwiftUI

/// Click feedback in top-left view coordinates. No mouse movement, focus or
/// page content is involved. Core Animation handles the fade between actions.
@MainActor
final class HelixAgentPointer: NSView {
    static let lifetime: TimeInterval = 1.15
    // A browser observer can arrive between actions. A Mac overlay, however,
    // must get out of the way once the click feedback ends.
    var keepPosition = false
    private let pointer = CALayer()
    private let ring = CAShapeLayer()
    private let outlines = [CAShapeLayer(), CAShapeLayer()]

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        setAccessibilityElement(false)
        wantsLayer = true
        // Both outlines stay visible against arbitrary page or application content.
        let ink = HelixTone.srgb(0x082124)
        pointer.opacity = 0
        layer?.addSublayer(pointer)
        ring.path = CGPath(ellipseIn: CGRect(x: -15, y: -15, width: 30, height: 30), transform: nil)
        ring.lineWidth = 2
        ring.fillColor = ink.withAlphaComponent(0.14).cgColor
        pointer.addSublayer(ring)

        let arrow = CGMutablePath()
        arrow.addLines(between: [
            .zero, CGPoint(x: 2, y: 21), CGPoint(x: 7, y: 16), CGPoint(x: 12, y: 25),
            CGPoint(x: 16, y: 23), CGPoint(x: 11, y: 14), CGPoint(x: 19, y: 13)
        ])
        arrow.closeSubpath()
        for (part, (color, width)) in zip(outlines, [(HelixTone.srgb(0xFFFFFF), CGFloat(4)), (ink, 2)]) {
            part.path = arrow
            part.lineJoin = .round
            part.strokeColor = color.cgColor
            part.lineWidth = width
            pointer.addSublayer(part)
        }
    }

    required init?(coder: NSCoder) { nil }

    private func tint() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let accent = NSColor(Color.helixMint).cgColor
            ring.strokeColor = accent
            for part in outlines { part.fillColor = accent }
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshTint()
    }

    func refreshTint() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        tint()
        CATransaction.commit()
    }

    func show(at point: CGPoint, click: Bool = true) {
        guard bounds.contains(point) else { dismiss(); return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        tint()
        pointer.position = point
        // Keep the arrow inside the viewport, with its tip at the actual hit.
        pointer.setAffineTransform(CGAffineTransform(scaleX: point.x + 21 > bounds.maxX ? -1 : 1,
                                                    y: point.y + 27 > bounds.maxY ? -1 : 1))
        ring.isHidden = !click
        if click && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
            let pulse = CABasicAnimation(keyPath: "transform.scale")
            pulse.fromValue = 0.35
            pulse.toValue = 1
            pulse.duration = 0.24
            pulse.timingFunction = CAMediaTimingFunction(name: .easeOut)
            ring.add(pulse, forKey: "pulse")
        } else {
            ring.removeAnimation(forKey: "pulse")
        }
        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.keyTimes = [0, 0.7, 1]
        fade.duration = Self.lifetime
        ring.opacity = 0
        if click {
            fade.values = [1, 1, 0]
            ring.add(fade, forKey: "click")
        }
        pointer.opacity = keepPosition ? 0.68 : 0
        fade.values = [1, 1, pointer.opacity]
        pointer.add(fade, forKey: "show")
    }

    func dismiss() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        pointer.opacity = 0
        pointer.removeAnimation(forKey: "show")
        ring.removeAllAnimations()
        CATransaction.commit()
    }
}
