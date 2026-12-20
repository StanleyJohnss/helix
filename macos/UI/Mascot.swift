import AppKit
import SwiftUI

/// Keep the original 36-unit outline from helixTemplate@2x. The compositor moves
/// the cloud and both eyes independently without updating the sidebar each frame.
struct HelixMascot: NSViewRepresentable {
    static let size: CGFloat = 26
    let running: Bool

    func makeNSView(context: Context) -> Cloud { Cloud() }

    func updateNSView(_ view: Cloud, context: Context) {
        let environment = context.environment
        view.configure(running: running, environment: environment)
    }

    final class Cloud: NSView {
        private let cloud = CAShapeLayer()
        private let eyes = CAShapeLayer()
        private var motionAllowed = false
        private var running = false
        private enum Motion { case resting, working }
        private var motion: Motion?
        private let cycle: CFTimeInterval = 2.4

        override var isFlipped: Bool { true }

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            let size = HelixMascot.size
            var scale = CGAffineTransform(scaleX: size / 36, y: size / 36)
            let mark = CGMutablePath()
            mark.move(to: CGPoint(x: 7.5, y: 8.2))
            mark.addCurve(to: CGPoint(x: 22, y: 4.5), control1: CGPoint(x: 8.3, y: 0.9), control2: CGPoint(x: 17.8, y: -1.5))
            mark.addCurve(to: CGPoint(x: 31.8, y: 14.5), control1: CGPoint(x: 28.4, y: 2.4), control2: CGPoint(x: 33.3, y: 8.2))
            mark.addCurve(to: CGPoint(x: 28, y: 28.6), control1: CGPoint(x: 37.4, y: 18.8), control2: CGPoint(x: 35, y: 27.7))
            mark.addCurve(to: CGPoint(x: 14, y: 32.1), control1: CGPoint(x: 26.4, y: 35), control2: CGPoint(x: 18.4, y: 37))
            mark.addCurve(to: CGPoint(x: 3.8, y: 22), control1: CGPoint(x: 7.8, y: 34.1), control2: CGPoint(x: 1.9, y: 28.2))
            mark.addCurve(to: CGPoint(x: 7.5, y: 8.2), control1: CGPoint(x: -1.2, y: 17.7), control2: CGPoint(x: 1, y: 9.5))
            mark.closeSubpath()
            cloud.path = mark.copy(using: &scale)
            cloud.frame = CGRect(x: 0, y: 0, width: size, height: size)
            layer?.addSublayer(cloud)

            let pair = CGMutablePath()
            for x: CGFloat in [13.1, 20.6] {
                pair.addRoundedRect(in: CGRect(x: x, y: 12.6, width: 4.25, height: 6.7),
                                    cornerWidth: 2.1, cornerHeight: 2.1)
            }
            eyes.path = pair.copy(using: &scale)
            let rect = pair.boundingBoxOfPath.applying(scale)
            eyes.bounds = rect
            eyes.position = CGPoint(x: rect.midX, y: rect.midY)
            cloud.addSublayer(eyes)
        }

        required init?(coder: NSCoder) { nil }

        func configure(running: Bool, environment: EnvironmentValues) {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            cloud.contentsScale = environment.displayScale
            eyes.contentsScale = environment.displayScale
            cloud.fillColor = Color.helixConversation.resolve(in: environment).cgColor
            eyes.fillColor = Color.helixSidebar.resolve(in: environment).cgColor
            CATransaction.commit()
            self.running = running
            motionAllowed = !environment.accessibilityReduceMotion
            updateMotion()
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            if let window {
                for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification,
                             NSWindow.didChangeOcclusionStateNotification] {
                    center.addObserver(self, selector: #selector(updateMotion(_:)), name: name, object: window)
                }
            }
            updateMotion()
        }

        override func viewDidHide() { super.viewDidHide(); updateMotion() }
        override func viewDidUnhide() { super.viewDidUnhide(); updateMotion() }

        @objc private func updateMotion(_ notification: Notification? = nil) {
            let visible = window?.isKeyWindow == true && window?.occlusionState.contains(.visible) == true
            let next: Motion? = motionAllowed && visible && !isHiddenOrHasHiddenAncestor
                ? (running ? .working : .resting) : nil
            guard motion != next else { return }
            motion = next
            guard next != nil else {
                cloud.removeAllAnimations()
                eyes.removeAllAnimations()
                return
            }

            // A greeting plays once. A running task gets two lifts per glance.
            let lift = keyframes("transform.translation.y", [0, -1.35, 0], [0, 0.46, 1])
            let tilt = keyframes("transform.rotation.z", [0, 0.055, 0], [0, 0.42, 1])
            let blink = keyframes("transform.scale.y", [1, 0.18, 1], [0, 0.44, 1])
            blink.beginTime = 0.56
            blink.duration = 0.19
            let glance = keyframes("transform.translation.x", [0, 1.35, 1.35, 0], [0, 0.2, 0.72, 1])
            glance.beginTime = 1.06
            glance.duration = 1.12
            let now = CACurrentMediaTime()
            animate(cloud, [lift, tilt], at: now, duration: cycle)
            animate(eyes, [blink, glance], at: now, duration: running ? cycle * 2 : cycle)
        }

        private func keyframes(_ path: String, _ values: [NSNumber], _ times: [NSNumber]) -> CAKeyframeAnimation {
            let motion = CAKeyframeAnimation(keyPath: path)
            motion.values = values
            motion.keyTimes = times
            motion.duration = cycle
            motion.timingFunctions = Array(repeating: CAMediaTimingFunction(name: .easeInEaseOut), count: values.count - 1)
            return motion
        }

        private func animate(_ layer: CALayer, _ steps: [CAAnimation], at now: CFTimeInterval, duration: CFTimeInterval) {
            let group = CAAnimationGroup()
            group.beginTime = now
            // Finish the current gesture when a run ends, without snapping back.
            if let last = layer.animation(forKey: "float") {
                let elapsed = now - last.beginTime
                if last.repeatCount.isInfinite {
                    group.beginTime -= elapsed.truncatingRemainder(dividingBy: last.duration)
                } else if elapsed < last.duration {
                    group.beginTime = last.beginTime
                }
            }
            group.duration = duration
            group.animations = steps
            group.repeatCount = running ? .infinity : 0
            group.preferredFrameRateRange = CAFrameRateRange(minimum: 15, maximum: 30, preferred: 30)
            layer.add(group, forKey: "float")
        }
    }
}
