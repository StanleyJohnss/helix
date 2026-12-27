import AppKit
import simd

/// A full loop is shared by all visible chats. Tint the masks at display time
/// so changing appearance or selecting a sidebar row never restarts a turn.
enum HelixStatusAnimation: Equatable, Sendable {
    case coil
    case cube(width: CGFloat, dash: [CGFloat])

    static var themedCube: Self {
        let style = HelixStyle.current
        return .cube(width: min(1.65, max(1.1, style.strand * 0.85)), dash: style.strandDash)
    }

    static let side: CGFloat = 18
    static let scale: CGFloat = 4

    func frame(at phase: Double) -> CGImage? {
        let pixels = Int(Self.side * Self.scale)
        guard let context = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.translateBy(x: 0, y: CGFloat(pixels))
        context.scaleBy(x: Self.scale, y: -Self.scale)
        context.translateBy(x: Self.side / 2, y: Self.side / 2)
        switch self {
        case .coil: Self.drawCoil(in: context, phase: phase)
        case let .cube(width, dash): Self.drawCube(in: context, phase: phase, width: width, dash: dash)
        }
        return context.makeImage()!
    }

    // Draw the rear half first. The front wire covers it at each crossing.
    private static func drawCoil(in context: CGContext, phase: Double) {
        context.scaleBy(x: 17.0 / 64, y: 17.0 / 64)
        context.rotate(by: 0.20)
        context.setLineCap(.round)
        context.setBlendMode(.copy)
        for front in [false, true] {
            var last = CGPoint.zero
            for step in 0...144 {
                let u = Double(step) / 144
                let angle = (u * 1.74 + 0.49 + phase) * 2 * .pi
                let depth = sin(angle)
                let point = CGPoint(x: 23 * cos(angle), y: 37 * (u - 0.5) + 10 * depth)
                if step > 0 && (depth > 0) == front {
                    context.setStrokeColor(gray: 1, alpha: 0.75 + 0.25 * depth)
                    context.setLineWidth(7.1 + 0.8 * depth)
                    context.move(to: last)
                    context.addLine(to: point)
                    context.strokePath()
                }
                last = point
            }
        }
    }

    // A quarter turn ends in the same isometric pose. Alternate the two
    // horizontal axes, with a gentle stop between turns.
    private static func drawCube(in context: CGContext, phase: Double, width: CGFloat, dash: [CGFloat]) {
        let first = phase < 0.5
        let progress = first ? phase * 2 : phase * 2 - 1
        let angle = (1 - cos(.pi * progress)) * .pi / 4
        let axis = first ? SIMD3<Double>(1, 0, 0) : SIMD3<Double>(0, -1, 0)
        let turn = simd_quatd(angle: angle, axis: axis)
        let camera = simd_double3x3(rows: [
            simd_normalize(SIMD3(1, -1, 0)),
            simd_normalize(SIMD3(1, 1, -2)),
            simd_normalize(SIMD3(1, 1, 1))
        ])
        let basis = camera * simd_double3x3(turn)
        func point(_ v: SIMD3<Double>) -> CGPoint {
            CGPoint(x: 4.2 * v.x, y: 4.2 * v.y)
        }
        context.setLineJoin(.round)
        context.setLineWidth(width)
        context.setLineDash(phase: 0, lengths: dash)
        context.setStrokeColor(gray: 1, alpha: 1)
        for i in 0..<3 {
            // Only one face of each opposing pair can face the viewer.
            let n = basis[i].z < 0 ? -basis[i] : basis[i]
            let u = basis[(i + 1) % 3], v = basis[(i + 2) % 3]
            let light = 0.33 - 0.4 * n.y - 0.15 * n.x
            context.setFillColor(gray: 1, alpha: max(0.08, light))
            context.beginPath()
            context.move(to: point(n - u - v))
            context.addLine(to: point(n + u - v))
            context.addLine(to: point(n + u + v))
            context.addLine(to: point(n - u + v))
            context.closePath()
            context.drawPath(using: .fillStroke)
        }
    }
}

/// Keep only the current theme's cube and the shared coil. Static indicators
/// need just the first frame. The rest are drawn once off the main thread.
@MainActor final class HelixStatusFrames {
    static let coil = HelixStatusFrames(.coil)
    private static var currentCube = HelixStatusFrames(.themedCube)

    static var cube: HelixStatusFrames {
        let shape = HelixStatusAnimation.themedCube
        if currentCube.shape != shape { currentCube = HelixStatusFrames(shape) }
        return currentCube
    }

    private let shape: HelixStatusAnimation
    let still: CGImage?
    lazy var loop = Task.detached(priority: .userInitiated) { [shape] in
        // Four seconds at 60 Hz in the default theme. Omit the duplicate endpoint.
        (0..<240).compactMap { shape.frame(at: Double($0) / 240) }
    }

    private init(_ shape: HelixStatusAnimation) {
        self.shape = shape
        still = shape.frame(at: 0)
    }
}
