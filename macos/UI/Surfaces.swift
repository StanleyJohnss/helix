import AppKit
import SwiftUI

extension EnvironmentValues {
    @Entry var helixLocalAccent: Color?
}

extension View {
    /// Native links and strands need the same local ink as SwiftUI links.
    @ViewBuilder func helixLocalAccent(_ color: Color?) -> some View {
        if let color { tint(color).environment(\.helixLocalAccent, color) }
        else { self }
    }
}

/// Custom themes color system secondary text too. The default leaves it to AppKit.
struct HelixInks: ViewModifier {
    func body(content: Content) -> some View {
        if HelixStyle.current.inks {
            content.foregroundStyle(Color.helixConversation, Color.helixOutput, Color.helixMuted).tint(.helixMint)
        } else if HelixStyle.current.overridesAccent {
            content.tint(.helixMint)
        } else {
            content
        }
    }
}

/// Every rounded surface in the app. The theme decides how its corners are
/// drawn; with the default this is a plain `RoundedRectangle`.
struct HelixShape: InsettableShape {
    private let radius: CGFloat
    private let style: RoundedCornerStyle?
    private let corner: HelixStyle.Corner
    /// Rounds only the top, for the shelf tucked under the composer.
    private let top: Bool
    private var inset: CGFloat = 0

    /// `theme` is for miniatures of themes other than the chosen one.
    init(_ radius: CGFloat, _ style: RoundedCornerStyle? = nil, top: Bool = false, theme: HelixStyle = .current) {
        self.radius = radius * theme.radius
        self.style = style
        self.corner = theme.corner
        self.top = top
    }

    func inset(by amount: CGFloat) -> HelixShape {
        var shape = self
        shape.inset += amount
        return shape
    }

    func path(in rect: CGRect) -> Path {
        switch corner {
        case .round: round(rect)
        case .cut: cut(rect.insetBy(dx: inset, dy: inset))
        case .painted: painted(rect.insetBy(dx: inset, dy: inset))
        }
    }

    private func round(_ rect: CGRect) -> Path {
        if top {
            return UnevenRoundedRectangle(topLeadingRadius: radius, topTrailingRadius: radius, style: style ?? .continuous)
                .inset(by: inset).path(in: rect)
        }
        let shape = style.map { RoundedRectangle(cornerRadius: radius, style: $0) } ?? RoundedRectangle(cornerRadius: radius)
        return shape.inset(by: inset).path(in: rect)
    }

    /// The top right and bottom left corners are sliced off.
    private func cut(_ rect: CGRect) -> Path {
        let size = min(min(12, max(4, radius * 0.7)), min(rect.width, rect.height) / 2)
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX - size, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + size))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY))
        if top {
            path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY))
        } else {
            path.addLine(to: CGPoint(x: rect.minX + size, y: rect.maxY))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY - size))
        }
        path.closeSubpath()
        return path
    }

    /// A rounded rectangle whose edge wanders a little, like a brush. The
    /// wander depends only on the distance along the edge, so it never shimmers.
    private func painted(_ rect: CGRect) -> Path {
        let r = min(radius, min(rect.width, rect.height) / 2)
        let reach: CGFloat = min(1.5, rect.height / 20)
        var points: [(CGPoint, CGVector)] = []
        func edge(_ from: CGPoint, _ to: CGPoint, _ normal: CGVector) {
            let length = hypot(to.x - from.x, to.y - from.y)
            let steps = max(1, Int(length / 3))
            for step in 0..<steps {
                let t = CGFloat(step) / CGFloat(steps)
                points.append((CGPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t), normal))
            }
        }
        func arc(_ center: CGPoint, _ start: CGFloat, _ radius: CGFloat) {
            let steps = max(1, Int(radius / 2))
            for step in 0..<steps {
                let angle = start + .pi / 2 * CGFloat(step) / CGFloat(steps)
                let normal = CGVector(dx: cos(angle), dy: sin(angle))
                points.append((CGPoint(x: center.x + normal.dx * radius, y: center.y + normal.dy * radius), normal))
            }
        }
        let low = top ? 0 : r
        edge(CGPoint(x: rect.minX + r, y: rect.minY), CGPoint(x: rect.maxX - r, y: rect.minY), CGVector(dx: 0, dy: -1))
        arc(CGPoint(x: rect.maxX - r, y: rect.minY + r), -.pi / 2, r)
        edge(CGPoint(x: rect.maxX, y: rect.minY + r), CGPoint(x: rect.maxX, y: rect.maxY - low), CGVector(dx: 1, dy: 0))
        if low > 0 { arc(CGPoint(x: rect.maxX - low, y: rect.maxY - low), 0, low) }
        edge(CGPoint(x: rect.maxX - low, y: rect.maxY), CGPoint(x: rect.minX + low, y: rect.maxY), CGVector(dx: 0, dy: 1))
        if low > 0 { arc(CGPoint(x: rect.minX + low, y: rect.maxY - low), .pi / 2, low) }
        edge(CGPoint(x: rect.minX, y: rect.maxY - low), CGPoint(x: rect.minX, y: rect.minY + r), CGVector(dx: -1, dy: 0))
        arc(CGPoint(x: rect.minX + r, y: rect.minY + r), .pi, r)
        var path = Path()
        var distance: CGFloat = 0
        var last = points.first?.0 ?? .zero
        for (index, item) in points.enumerated() {
            let (point, normal) = item
            distance += hypot(point.x - last.x, point.y - last.y)
            last = point
            let wander = reach * (0.55 * sin(distance * 0.19) + 0.3 * sin(distance * 0.067 + 1.7) + 0.25 * sin(distance * 0.53))
            let moved = CGPoint(x: point.x + normal.dx * wander, y: point.y + normal.dy * wander)
            if index == 0 { path.move(to: moved) } else { path.addLine(to: moved) }
        }
        path.closeSubpath()
        return path
    }
}

/// Theme textures, drawn once into a tile.
@MainActor private enum HelixTile {
    private static var tiles: [String: Image] = [:]

    static func image(_ texture: HelixStyle.Texture, dark: Bool) -> Image? {
        let key = "\(texture) \(dark)"
        if let tile = tiles[key] { return tile }
        guard texture != .none else { return nil }
        let side: CGFloat = switch texture {
        case .grain: 180
        case .fiber: 216
        case .fineGrain: 128
        case .dots: 18
        case .grid: 24
        case .halftone: 6
        default: 3
        }
        let scale: CGFloat = 2
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: Int(side * scale), height: Int(side * scale), bitsPerComponent: 8,
                                      bytesPerRow: 0, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.scaleBy(x: scale, y: scale)
        func fill(_ hex: Int, _ alpha: CGFloat) { context.setFillColor(HelixTone.srgb(hex, alpha: alpha).cgColor) }
        // A fixed generator, so every launch and every capture is the same paper.
        var seed: UInt64 = 0x48454C49
        func next(_ limit: CGFloat) -> CGFloat {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            return CGFloat(seed >> 40) / CGFloat(1 << 24) * limit
        }
        switch texture {
        case .grain:
            for _ in 0..<5200 {
                fill(dark ? 0xFFF4DC : 0x6E5432, 0.02 + next(dark ? 0.035 : 0.085))
                context.fill(CGRect(x: next(side - 1), y: next(side - 1), width: 0.5 + next(1), height: 0.5 + next(1)))
            }
        case .dots:
            fill(dark ? 0xB9D0F1 : 0x273E6A, dark ? 0.22 : 0.19)
            context.fillEllipse(in: CGRect(x: 8.25, y: 8.25, width: 1.5, height: 1.5))
        case .fiber:
            // Short, gently tilted fibers wrap at the edge of the sheet.
            context.setStrokeColor(HelixTone.srgb(dark ? 0xF6E7D0 : 0x735332).cgColor)
            context.setLineCap(.round)
            for _ in 0..<950 {
                let x = next(side), y = next(side)
                let length = 2 + next(20), drift = next(1.5) - 0.75
                context.setAlpha(0.018 + next(dark ? 0.044 : 0.07))
                context.setLineWidth(0.4 + next(0.45))
                func fiber(from start: CGFloat) {
                    context.move(to: CGPoint(x: start, y: y))
                    context.addLine(to: CGPoint(x: start + length, y: y + drift))
                    context.strokePath()
                }
                fiber(from: x)
                if x + length > side { fiber(from: x - side) }
            }
        case .fineGrain:
            fill(dark ? 0xD8E6D5 : 0x274535, 1)
            for _ in 0..<14_000 {
                context.setAlpha(0.012 + next(dark ? 0.035 : 0.055))
                context.fill(CGRect(x: floor(next(side * scale)) / scale, y: floor(next(side * scale)) / scale,
                                    width: 1 / scale, height: 1 / scale))
            }
        case .grid:
            fill(dark ? 0xBEDCFF : 0x1450A0, 0.09)
            context.fill(CGRect(x: 0, y: 0, width: side, height: 1))
            context.fill(CGRect(x: 0, y: 1, width: 1, height: side - 1))
        case .halftone:
            fill(0x17216B, 0.11)
            context.fillEllipse(in: CGRect(x: 1, y: 1, width: 1.6, height: 1.6))
        case .scanlines:
            fill(0x78C8FF, 0.045)
            context.fill(CGRect(x: 0, y: 0, width: side, height: 1))
        case .none: break
        }
        guard let cg = context.makeImage() else { return nil }
        let tile = Image(decorative: cg, scale: scale)
        tiles[key] = tile
        return tile
    }
}

/// A surface color with the theme's texture over it. Tiles line up across
/// neighboring surfaces. `decor` adds paint or light near the edges.
struct HelixBackdrop: View {
    let color: Color
    var decor = false
    var textured = true
    var style: HelixStyle = .current
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceTransparency) private var opaque

    var body: some View {
        let plain = contrast == .increased || opaque
        color.overlay {
            if !plain, textured, let tile = HelixTile.image(style.texture, dark: scheme == .dark) {
                GeometryReader { proxy in
                    let origin = proxy.frame(in: .global).origin
                    Canvas { context, size in
                        context.fill(Path(CGRect(origin: .zero, size: size)),
                                     with: .tiledImage(tile, origin: CGPoint(x: -origin.x, y: -origin.y)))
                    }
                }
                .allowsHitTesting(false)
            }
        }
        .overlay {
            if !plain, decor { HelixDecor(kind: style.decor, dark: scheme == .dark) }
        }
        .accessibilityHidden(true)
    }
}

private struct HelixDecor: View {
    let kind: HelixStyle.Decor
    let dark: Bool
    /// The widest the message column gets.
    private static let column: CGFloat = 744

    var body: some View {
        switch kind {
        case .none: EmptyView()
        case .vignette:
            let edge = Color(nsColor: HelixTone.srgb(dark ? 0x050208 : 0x3B2732, alpha: dark ? 0.4 : 0.07))
            EllipticalGradient(colors: [edge.opacity(0), edge], center: .center,
                               startRadiusFraction: 0.29, endRadiusFraction: 0.68)
                .allowsHitTesting(false)
        case .swatches:
            // Loose strokes of paint in the gutters beside the reading column,
            // never under it. A narrow pane has no room, so they go.
            Canvas { context, size in
                let gutter = (size.width - HelixDecor.column) / 2 - 12
                guard gutter >= 40 else { return }
                func blot(_ rect: CGRect, _ hex: Int, _ alpha: CGFloat) {
                    context.fill(Path(ellipseIn: rect), with: .color(Color(nsColor: HelixTone.srgb(hex, alpha: alpha))))
                }
                let wide = min(135, gutter)
                blot(CGRect(x: size.width - wide, y: -50, width: wide * 2, height: 100), 0xE3A72F, dark ? 0.18 : 0.42)
                blot(CGRect(x: size.width - wide * 0.7, y: -36, width: wide * 1.2, height: 68), 0x2F4A9C, dark ? 0.3 : 0.5)
                let narrow = min(35, gutter)
                blot(CGRect(x: -narrow, y: size.height - 150, width: narrow * 2, height: 210), 0x14705C, 0.2)
            }
            .allowsHitTesting(false)
        case .glow:
            Canvas { context, size in
                func light(_ center: CGPoint, _ hex: Int) {
                    let color = Color(nsColor: HelixTone.srgb(hex, alpha: 0.11))
                    context.fill(Path(CGRect(origin: .zero, size: size)), with: .radialGradient(
                        Gradient(colors: [color, color.opacity(0)]), center: center, startRadius: 0,
                        endRadius: size.width * 0.55))
                }
                light(CGPoint(x: size.width, y: 0), 0x2BD9F0)
                light(CGPoint(x: 0, y: size.height), 0xFF4D9D)
            }
            .allowsHitTesting(false)
        }
    }
}

/// Marks on the composer and code blocks, also drawn to scale in Settings.
struct HelixFrameMark: View {
    var style: HelixStyle = .current
    var scale: CGFloat = 1

    var body: some View {
        mark.allowsHitTesting(false).accessibilityHidden(true)
    }

    @ViewBuilder private var mark: some View {
        switch style.mark {
        case .none: EmptyView()
        case .stripe:
            Canvas { context, size in
                context.scaleBy(x: scale, y: scale)
                var x: CGFloat = 0
                while x * scale < size.width {
                    var path = Path()
                    path.addLines([CGPoint(x: x, y: 3), CGPoint(x: x + 3, y: 0), CGPoint(x: x + 10, y: 0),
                                   CGPoint(x: x + 7, y: 3)])
                    path.closeSubpath()
                    context.fill(path, with: .color(style.primary.fill))
                    x += 14
                }
            }
            .frame(height: 3 * scale)
            .padding(.horizontal, 14 * scale)
            .frame(maxHeight: .infinity, alignment: .top)
        case .ticks:
            Canvas { context, size in
                context.scaleBy(x: scale, y: scale)
                let size = CGSize(width: size.width / scale, height: size.height / scale)
                var path = Path()
                path.addLines([CGPoint(x: 0.5, y: 10), CGPoint(x: 0.5, y: 0.5), CGPoint(x: 10, y: 0.5)])
                path.move(to: CGPoint(x: size.width - 10, y: size.height - 0.5))
                path.addLines([CGPoint(x: size.width - 10, y: size.height - 0.5),
                               CGPoint(x: size.width - 0.5, y: size.height - 0.5),
                               CGPoint(x: size.width - 0.5, y: size.height - 10)])
                context.stroke(path, with: .color(style.colors.ink), lineWidth: 1)
            }
            .padding(-3 * scale)
        case .brackets:
            Canvas { context, size in
                let width = 1.5 * scale
                let reach = min(12 * scale, size.height / 3, size.width / 3)
                var path = Path()
                for dx: CGFloat in [1, -1] {
                    for dy: CGFloat in [1, -1] {
                        let x = dx > 0 ? width / 2 : size.width - width / 2
                        let y = dy > 0 ? width / 2 : size.height - width / 2
                        path.move(to: CGPoint(x: x + dx * reach, y: y))
                        path.addLine(to: CGPoint(x: x, y: y))
                        path.addLine(to: CGPoint(x: x, y: y + dy * reach))
                    }
                }
                context.stroke(path, with: .color(style.primary.fill), lineWidth: width)
            }
        case .doubleRule:
            let border = HelixShape(16 * scale, .continuous, theme: style)
            border.inset(by: 3 * scale).strokeBorder(style.colors.frame, lineWidth: 0.75 * scale)
            border.inset(by: 5 * scale).strokeBorder(style.colors.frame, lineWidth: 0.5 * scale)
        case .bar:
            Rectangle().fill(style.primary.fill)
                .frame(width: 4 * scale)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// The name of a page or a chat, set in the theme's heading face.
struct HelixTitle: ViewModifier {
    let size: CGFloat
    var style: HelixStyle = .current
    var scale: CGFloat = 1
    @Environment(\.colorSchemeContrast) private var contrast

    func body(content: Content) -> some View {
        let echo = contrast == .increased ? [] : style.echo
        content
            .modifier(HelixHead(face: style.headFace, size: size * style.headScale))
            .textCase(style.capitals ? .uppercase : nil)
            .shadow(color: echo.first?.color ?? .clear, radius: 0,
                    x: (echo.first?.x ?? 0) * scale, y: (echo.first?.y ?? 0) * scale)
            .shadow(color: echo.dropFirst().first?.color ?? .clear, radius: 0,
                    x: (echo.dropFirst().first?.x ?? 0) * scale, y: (echo.dropFirst().first?.y ?? 0) * scale)
            .overlay(alignment: .bottom) {
                if style.underline {
                    HelixShape(3 * scale, theme: style).fill(style.primary.fill)
                        .frame(height: 3 * scale).offset(y: 4 * scale).allowsHitTesting(false)
                }
            }
    }

    private struct HelixHead: ViewModifier {
        let face: String?
        let size: CGFloat
        func body(content: Content) -> some View {
            if let face { content.font(.custom(face, fixedSize: size).weight(.semibold)) } else { content }
        }
    }
}

extension View {
    func helixTitle(_ size: CGFloat) -> some View { modifier(HelixTitle(size: size)) }
}

extension View {
    /// The fill of a popover. It reaches past the content into the arrow,
    /// which would otherwise keep the system's color.
    func helixPopoverSurface() -> some View {
        background(Color.helixPopover.padding(-24)).helixDismissiblePopover()
    }

    func helixDismissiblePopover() -> some View { modifier(HelixPopoverDismissal()) }
}

private struct HelixPopoverDismissal: ViewModifier {
    @Environment(\.dismiss) private var dismiss

    func body(content: Content) -> some View {
        content
            .onExitCommand {
                if (NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() != true { dismiss() }
            }
            .accessibilityAction(.escape) { dismiss() }
    }
}
