import AppKit
import SwiftUI

/// The life of a step, as its row shows it.
enum HelixStepState: Equatable { case idle, running, success, failed }

/// The small movement a running step makes. Points are on the 16 pt grid.
enum HelixStepMotion {
    case blink, draw
    case shift(x: CGFloat, y: CGFloat)
    case pulse(CGPoint)
    case spin(CGPoint)
    case flip(x: CGFloat)
    case grow(y: CGFloat)
}

/// Path data on the icon grid. `M`, `L`, `C` and `Z` as in `HelixIcon`, plus
/// `O cx,cy,r` for a circle and `R x,y,w,h,r` for a rounded rectangle.
/// docs/design/icons/build.py reads this table, so keep one case per line.
struct HelixStepArt {
    var base = ""
    var baseFill = ""
    var mover = ""
    var moverFill = ""
    var motion: HelixStepMotion = .blink
}

extension HelixStepKind {
    var art: HelixStepArt {
        switch self {
        case .terminal: HelixStepArt(base: "R2,2.75,12,10.5,2.5 M5,6 L7,8 L5,10", mover: "M8.75,10.25 L11.25,10.25")
        case .codeMode: HelixStepArt(base: "M5,4.5 L2,8 L5,11.5 M11,4.5 L14,8 L11,11.5", mover: "M9.25,3.25 L6.75,12.75", motion: .draw)
        case .patch: HelixStepArt(base: "M3.5,13 L12.5,3", mover: "M2.5,5 L7.5,5 M5,2.5 L5,7.5 M8.5,11 L13.5,11", motion: .draw)
        case .readFile: HelixStepArt(base: "M3.5,4 C3.5,3.2,4.2,2.5,5,2.5 L9,2.5 L12.5,6 L12.5,12 C12.5,12.8,11.8,13.5,11,13.5 L5,13.5 C4.2,13.5,3.5,12.8,3.5,12 Z M9,2.5 L9,6 L12.5,6", mover: "M5.75,8.5 L10.25,8.5 M5.75,11 L8.75,11", motion: .draw)
        case .searchFiles: HelixStepArt(base: "M6,13.5 L4.5,13.5 C3.7,13.5,3,12.8,3,12 L3,4 C3,3.2,3.7,2.5,4.5,2.5 L9,2.5 L12,5.5 L12,6.5 M5,6 L7.5,6 M5,8.5 L6,8.5", mover: "O10,10.25,2.75 M12,12.25 L14,14.25", motion: HelixStepMotion.shift(x: -1.5, y: -1))
        case .webSearch: HelixStepArt(base: "O7,7,4.75 M10.5,10.5 L14,14 M2.25,7 L11.75,7", mover: "M7,2.25 C9.5,5,9.5,9,7,11.75 C4.5,9,4.5,5,7,2.25 Z", motion: .flip(x: 7))
        case .findInPage: HelixStepArt(base: "M2.5,3.5 L13.5,3.5 M2.5,12.5 L10,12.5 M2.5,8 L3.5,8 M12.5,8 L13.5,8", mover: "R5,6,6,4,1.5", motion: HelixStepMotion.shift(x: 0, y: 3))
        case .pageOpen: HelixStepArt(base: "M13.5,8.5 L13.5,11 C13.5,12.1,12.6,13,11.5,13 L4.5,13 C3.4,13,2.5,12.1,2.5,11 L2.5,5 C2.5,3.9,3.4,3,4.5,3 L7,3", mover: "M9.5,2.75 L13.25,2.75 L13.25,6.5 M13.25,2.75 L8,8", motion: HelixStepMotion.shift(x: 1.25, y: -1.25))
        case .pageClick: HelixStepArt(base: "M6,6 L13,8.75 L10,10 L8.75,13 Z", mover: "M6,2 L6,3.75 M2,6 L3.75,6 M3.25,3.25 L4.5,4.5 M8.75,3.25 L7.75,4.25 M3.25,8.75 L4.25,7.75", motion: .pulse(CGPoint(x: 6, y: 6)))
        case .pageType: HelixStepArt(base: "R1.75,4.5,12.5,7,2 M4.25,8 L4.5,8 M6.5,8 L6.75,8", mover: "M9.5,2.75 L11.5,2.75 M10.5,2.75 L10.5,13.25 M9.5,13.25 L11.5,13.25")
        case .pageKey: HelixStepArt(base: "R1.75,3.75,12.5,8.5,2 M4.25,6.5 L4.5,6.5 M6.75,6.5 L7,6.5 M9.25,6.5 L9.5,6.5 M11.5,6.5 L11.75,6.5", mover: "M5.25,9.5 L10.75,9.5", motion: HelixStepMotion.shift(x: 0, y: 1.25))
        case .pageScroll: HelixStepArt(base: "R4.5,1.75,7,12.5,3.5", mover: "M8,4.5 L8,7", motion: HelixStepMotion.shift(x: 0, y: 3.5))
        case .pageRead: HelixStepArt(base: "R2,2.75,12,10.5,2.5 M2,5.75 L14,5.75", mover: "M4.5,8.25 L11.5,8.25 M4.5,10.75 L9,10.75", motion: .draw)
        case .pageScript: HelixStepArt(base: "R2,2.75,12,10.5,2.5 M2,5.75 L14,5.75", mover: "M6.5,7.5 C5.4,7.5,6.2,9.25,5,9.5 C6.2,9.75,5.4,11.5,6.5,11.5 M9.5,7.5 C10.6,7.5,9.8,9.25,11,9.5 C9.8,9.75,10.6,11.5,9.5,11.5", motion: .draw)
        case .screenshot: HelixStepArt(base: "M2.5,5 L2.5,4 C2.5,3.2,3.2,2.5,4,2.5 L5,2.5 M11,2.5 L12,2.5 C12.8,2.5,13.5,3.2,13.5,4 L13.5,5 M13.5,11 L13.5,12 C13.5,12.8,12.8,13.5,12,13.5 L11,13.5 M5,13.5 L4,13.5 C3.2,13.5,2.5,12.8,2.5,12 L2.5,11", mover: "O8,8,2.75", motion: .pulse(CGPoint(x: 8, y: 8)))
        case .pageUpload: HelixStepArt(base: "M2.75,10 L2.75,11.5 C2.75,12.5,3.5,13.25,4.5,13.25 L11.5,13.25 C12.5,13.25,13.25,12.5,13.25,11.5 L13.25,10", mover: "M8,10 L8,3 M5,6 L8,3 L11,6", motion: HelixStepMotion.shift(x: 0, y: -1.75))
        case .tabs: HelixStepArt(base: "R2,2.75,12,10.5,2.5 M2,6.25 L14,6.25 M8,2.75 L8,6.25", mover: "M4,4.5 L6,4.5", motion: HelixStepMotion.shift(x: 6, y: 0))
        case .sharedChrome: HelixStepArt(base: "O8,8,5.75 O8,8,2.25", mover: "M8,5.75 L13,5.75 M6.05,9.1 L3.55,4.75 M9.95,9.1 L7.45,13.7", motion: .spin(CGPoint(x: 8, y: 8)))
        case .macControl: HelixStepArt(base: "R1.75,2.75,12.5,8.5,1.75 M6,13.75 L10,13.75 M8,11.25 L8,13.75", mover: "M6,4.75 L10.5,7 L8.5,7.5 L7.75,9.25 Z", motion: HelixStepMotion.shift(x: 1.5, y: -0.75))
        case .gmail: HelixStepArt(base: "R2,3.5,12,9,2", mover: "M2.75,4.75 L8,8.75 L13.25,4.75", motion: HelixStepMotion.shift(x: 0, y: 1.25))
        case .memory: HelixStepArt(base: "M2.75,8.25 L8,11 L13.25,8.25 M4.75,11.75 L8,13.5 L11.25,11.75", mover: "M8,2.25 L13.25,5 L8,7.75 L2.75,5 Z", motion: HelixStepMotion.shift(x: 0, y: -1.25))
        case .subagent: HelixStepArt(base: "O8,3.75,1.75 M8,5.5 L8,8 M4,10.5 C4,7.5,12,8.5,12,10.5 M4,10.5 L4,10.5", mover: "O4,12.25,1.75 O12,12.25,1.75", motion: .pulse(CGPoint(x: 8, y: 12.25)))
        case .schedule: HelixStepArt(base: "R2.5,3.5,11,10,2 M2.5,6.75 L13.5,6.75 M5.5,2 L5.5,4.5 M10.5,2 L10.5,4.5", moverFill: "O10,10.25,1.5", motion: .blink)
        case .wait: HelixStepArt(base: "O8,8,5.75 M8,8 L10.5,8", mover: "M8,8 L8,4.5", motion: .spin(CGPoint(x: 8, y: 8)))
        case .question: HelixStepArt(base: "M2.5,4.5 C2.5,3.4,3.4,2.5,4.5,2.5 L11.5,2.5 C12.6,2.5,13.5,3.4,13.5,4.5 L13.5,9 C13.5,10.1,12.6,11,11.5,11 L7.5,11 L4.5,13.5 L4.5,11 C3.4,11,2.5,10.1,2.5,9 Z", mover: "M6.25,5.5 C6.5,4,9.75,4,9.75,5.75 C9.75,6.9,8,6.9,8,8 M8,9.4 L8,9.5", motion: HelixStepMotion.shift(x: 0, y: -0.75))
        case .artifact: HelixStepArt(base: "M2.5,2.5 L2.5,13.5 L13.5,13.5", mover: "M5.25,13.5 L5.25,8.5 M8.25,13.5 L8.25,4.5 M11.25,13.5 L11.25,6.5", motion: .grow(y: 13.5))
        case .extensionTool: HelixStepArt(base: "M2.5,6 L5,6 C4.2,3.2,8.8,3.2,8,6 L10,6 L10,8 C12.8,7.2,12.8,11.8,10,11 L10,13.5 L2.5,13.5 Z", mover: "R10.5,2,3.5,3.5,1", motion: HelixStepMotion.shift(x: -1.25, y: 1.25))
        case .snapshot: HelixStepArt(base: "R2.5,5.5,9,8,1.75", mover: "M5,3 L12,3 C13,3,13.75,3.75,13.75,4.75 L13.75,10.5", motion: HelixStepMotion.shift(x: -1.25, y: 1.25))
        case .fork: HelixStepArt(base: "M5,4.5 L5,11.5 M5,9 C5,7,11,8,11,5.75", mover: "O5,3,1.5 O5,13,1.5 O11,4.25,1.5", motion: .blink)
        case .download: HelixStepArt(base: "M2.75,10 L2.75,11.5 C2.75,12.5,3.5,13.25,4.5,13.25 L11.5,13.25 C12.5,13.25,13.25,12.5,13.25,11.5 L13.25,10", mover: "M8,2.5 L8,9.5 M5,6.5 L8,9.5 L11,6.5", motion: HelixStepMotion.shift(x: 0, y: 1.75))
        case .image: HelixStepArt(base: "R2,2.75,12,10.5,2.5 M2.5,11.5 L6,8 L9,11 L11,9 L13.75,11.75", moverFill: "O10.75,6,1.35", motion: HelixStepMotion.shift(x: 0, y: -1.25))
        case .video: HelixStepArt(base: "R1.75,3,12.5,10,2.5", moverFill: "M6.25,5.75 L10.75,8 L6.25,10.25 Z", motion: .pulse(CGPoint(x: 8, y: 8)))
        case .document: HelixStepArt(base: "M3.5,4 C3.5,3.2,4.2,2.5,5,2.5 L11,2.5 C11.8,2.5,12.5,3.2,12.5,4 L12.5,12 C12.5,12.8,11.8,13.5,11,13.5 L5,13.5 C4.2,13.5,3.5,12.8,3.5,12 Z", mover: "M5.75,5.75 L10.25,5.75 M5.75,8.25 L10.25,8.25 M5.75,10.75 L8.25,10.75", motion: .draw)
        case .documentation: HelixStepArt(base: "M8,4.5 C6.5,2.9,3.8,2.9,2,3.5 L2,12.5 C3.8,11.9,6.5,11.9,8,13.5 C9.5,11.9,12.2,11.9,14,12.5 L14,3.5 C12.2,2.9,9.5,2.9,8,4.5 Z", mover: "M8,4.5 L8,13.5", motion: .flip(x: 8))
        case .fileWatch: HelixStepArt(base: "M1.75,8 C3.2,5.3,5.4,3.9,8,3.9 C10.6,3.9,12.8,5.3,14.25,8 C12.8,10.7,10.6,12.1,8,12.1 C5.4,12.1,3.2,10.7,1.75,8 Z", mover: "O8,8,2", motion: HelixStepMotion.shift(x: 2, y: 0))
        case .config: HelixStepArt(base: "M2.5,5 L13.5,5 M2.5,11 L13.5,11", moverFill: "O10.25,5,2 O5.75,11,2", motion: HelixStepMotion.shift(x: -2.5, y: 0))
        case .jobs: HelixStepArt(base: "M7.5,4.5 L13.5,4.5 M7.5,8 L13.5,8 M7.5,11.5 L13.5,11.5", mover: "M2.5,4.5 L3.5,5.5 L5.25,3.5 M2.5,11.5 L3.5,12.5 L5.25,10.5 O3.75,8,0.75", motion: .draw)
        case .reasoning: HelixStepArt(base: "M7,3 C7.5,6,8.5,7.5,11.5,8 C8.5,8.5,7.5,10,7,13 C6.5,10,5.5,8.5,2.5,8 C5.5,7.5,6.5,6,7,3 Z", mover: "M12,2 L12,5 M10.5,3.5 L13.5,3.5", motion: .pulse(CGPoint(x: 12, y: 3.5)))
        case .tool: HelixStepArt(base: "M8,2.25 L13,5.1 L13,10.9 L8,13.75 L3,10.9 L3,5.1 Z", mover: "O8,8,2", motion: .pulse(CGPoint(x: 8, y: 8)))
        }
    }
}

extension HelixStepKind {
    static func of(_ event: HelixObject) -> Self {
        let data = event.object("data")
        return of(tool: data.string("tool", event.string("kind")), op: data.string("op"),
                  activity: data.string("activity"), surface: data.string("surface"),
                  action: data.string("action"), title: event.string("text"))
    }
}

/// A step's glyph. Settled rows are a cheap canvas; only a running or just
/// finished step gets Core Animation layers.
struct HelixStepIcon: View {
    let kind: HelixStepKind
    var state = HelixStepState.idle
    var color = Color.helixMuted
    var size: CGFloat = 16
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var settling: HelixStepState?

    private var animated: Bool { !reduceMotion && (state == .running || settling != nil) }

    var body: some View {
        glyph
            .frame(width: size, height: size)
            .accessibilityHidden(true)
            .onChange(of: state) { old, new in
                let finished = new == HelixStepState.success || new == HelixStepState.failed
                settling = old == HelixStepState.running && finished ? new : nil
            }
            .task(id: settling) {
                guard settling != nil else { return }
                try? await Task.sleep(for: .seconds(0.5))
                if !Task.isCancelled { settling = nil }
            }
    }

    @ViewBuilder private var glyph: some View {
        if animated {
            live
        } else {
            HelixStepStill(kind: kind, failed: state == .failed, color: color)
        }
    }

    private var live: some View {
        let ink: Color = state == .failed ? Color.helixBad : color
        let running = state == .running
        let settled = settling
        let kind = self.kind
        return HelixVisibleMotion { visible in
            HelixStepLayers(kind: kind, running: running && visible, settling: settled, color: ink)
        }
    }
}

private struct HelixStepStill: View {
    let kind: HelixStepKind
    let failed: Bool
    let color: Color

    var body: some View {
        Canvas { context, canvas in
            context.scaleBy(x: canvas.width / 16, y: canvas.width / 16)
            let art = kind.art, ink = failed ? Color.helixBad : color
            let style = StrokeStyle(lineWidth: 1.4, lineCap: .round, lineJoin: .round)
            var glyph = context
            if failed {
                glyph.clip(to: Path(ellipseIn: CGRect(x: 8.25, y: 8.25, width: 8.5, height: 8.5)), options: .inverse)
            }
            for path in [art.base, art.mover] { glyph.stroke(HelixIcon.path(path), with: .color(ink), style: style) }
            for path in [art.baseFill, art.moverFill] { glyph.fill(HelixIcon.path(path), with: .color(ink)) }
            if failed {
                context.stroke(HelixIcon.path(HelixStepLayers.cross), with: .color(ink), style: style)
            }
        }
    }
}

/// The running and settling glyph. Every movement is a layer animation, so a
/// working row costs no redraws.
private struct HelixStepLayers: NSViewRepresentable {
    static let cross = "M10.75,10.75 L14.25,14.25 M14.25,10.75 L10.75,14.25"

    let kind: HelixStepKind
    let running: Bool
    let settling: HelixStepState?
    let color: Color

    func makeNSView(context: Context) -> StepView { StepView() }
    func updateNSView(_ view: StepView, context: Context) {
        view.apply(kind: kind, running: running, settling: settling, color: color)
    }

    final class StepView: NSView {
        private let glyph = CALayer(), mover = CALayer(), cut = CAShapeLayer()
        private let base = CAShapeLayer(), baseFill = CAShapeLayer()
        private let line = CAShapeLayer(), lineFill = CAShapeLayer(), badge = CAShapeLayer()
        private var kind: HelixStepKind?
        private var running = false
        private var settling: HelixStepState?
        private var color = Color.helixMuted
        private var built = CGSize.zero

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layer?.addSublayer(glyph)
            layer?.addSublayer(badge)
            [base, baseFill, mover].forEach(glyph.addSublayer)
            [line, lineFill].forEach(mover.addSublayer)
        }

        required init?(coder: NSCoder) { nil }
        override var isFlipped: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        func apply(kind: HelixStepKind, running: Bool, settling: HelixStepState?, color: Color) {
            let rebuild = self.kind != kind
            let restart = rebuild || self.running != running
            let finished = settling != nil && self.settling != settling
            self.kind = kind
            self.running = running
            self.settling = settling
            self.color = color
            if rebuild { build() }
            paint()
            if restart { run() }
            if finished { settle() }
        }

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
            guard built != bounds.size else { return }
            build()
            run()
        }

        private func build() {
            guard let kind, bounds.width > 0 else { return }
            built = bounds.size
            let art = kind.art, scale = bounds.width / 16
            var transform = CGAffineTransform(scaleX: scale, y: scale)
            let scaled = { (data: String) in HelixIcon.path(data).cgPath.copy(using: &transform) }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            for layer in [glyph, mover, base, baseFill, line, lineFill, badge] { layer.frame = bounds }
            for (layer, data) in [(base, art.base), (line, art.mover), (badge, HelixStepLayers.cross)] {
                layer.path = scaled(data)
                layer.lineWidth = 1.4 * scale
                layer.lineCap = .round
                layer.lineJoin = .round
            }
            baseFill.path = scaled(art.baseFill)
            lineFill.path = scaled(art.moverFill)
            // A failed step leaves room for its cross.
            let hole = CGMutablePath()
            hole.addRect(bounds)
            hole.addEllipse(in: CGRect(x: 8.25 * scale, y: 8.25 * scale, width: 8.5 * scale, height: 8.5 * scale))
            cut.frame = bounds
            cut.path = hole
            cut.fillRule = .evenOdd
            CATransaction.commit()
        }

        private func paint() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            effectiveAppearance.performAsCurrentDrawingAppearance {
                let ink = NSColor(color).cgColor
                for layer in [base, line, badge] {
                    layer.strokeColor = ink
                    layer.fillColor = nil
                }
                for layer in [baseFill, lineFill] { layer.fillColor = ink }
            }
            badge.isHidden = settling != .failed
            glyph.mask = settling == .failed ? cut : nil
            CATransaction.commit()
        }

        private func run() {
            mover.removeAllAnimations()
            line.removeAllAnimations()
            anchor(CGPoint(x: 8, y: 8))
            guard running, window != nil, bounds.width > 0, let kind else { return }
            let scale = bounds.width / 16
            func loop(_ path: String, _ values: [CGFloat], _ seconds: Double, reverse: Bool = true,
                      on layer: CALayer) {
                let animation = CAKeyframeAnimation(keyPath: path)
                animation.values = values
                animation.duration = seconds
                animation.autoreverses = reverse
                animation.repeatCount = .infinity
                animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                animation.isRemovedOnCompletion = false
                layer.add(animation, forKey: path)
            }
            switch kind.art.motion {
            case .blink: loop("opacity", [1, 1, 0.15], 0.6, on: mover)
            case .draw: loop("strokeEnd", [0.05, 1, 1], 1.1, reverse: false, on: line)
            case let .shift(x, y):
                if x != 0 { loop("transform.translation.x", [0, x * scale], 0.7, on: mover) }
                if y != 0 { loop("transform.translation.y", [0, y * scale], 0.7, on: mover) }
            case .pulse(let point):
                anchor(point)
                loop("transform.scale", [0.72, 1.08], 0.65, on: mover)
                loop("opacity", [0.4, 1], 0.65, on: mover)
            case .spin(let point):
                anchor(point)
                loop("transform.rotation.z", [0, 2 * .pi], 2.2, reverse: false, on: mover)
            case .flip(let x):
                anchor(CGPoint(x: x, y: 8))
                loop("transform.scale.x", [1, 0.1], 0.8, on: mover)
            case .grow(let y):
                anchor(CGPoint(x: 8, y: y))
                loop("transform.scale.y", [0.45, 1], 0.7, on: mover)
            }
        }

        /// Turns and scales happen around this grid point.
        private func anchor(_ point: CGPoint) {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            mover.anchorPoint = CGPoint(x: point.x / 16, y: point.y / 16)
            mover.frame = bounds
            CATransaction.commit()
        }

        private func settle() {
            guard window != nil else { return }
            glyph.anchorPoint = CGPoint(x: 0.5, y: 0.5)
            glyph.frame = bounds
            let success = settling == .success
            let animation = CAKeyframeAnimation(keyPath: success ? "transform.scale" : "transform.translation.x")
            animation.values = success ? [0.82, 1.14, 1] : [0, -1.5, 1.5, -0.75, 0]
            animation.duration = 0.38
            animation.timingFunction = CAMediaTimingFunction(name: .easeOut)
            glyph.add(animation, forKey: "settle")
        }
    }
}
