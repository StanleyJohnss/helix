import AppKit
import MetalKit
import SwiftUI
import simd

/// The drawing itself. It draws when something changed and rests otherwise.
@MainActor final class HelixSolidView: MTKView, MTKViewDelegate {
    private let model: HelixSolidModel
    private let marks = HelixSolidMarks()
    private let cube = HelixViewCube()
    private var flight: (from: HelixSolidCamera, to: HelixSolidCamera, start: CFTimeInterval)?
    private var press: (point: CGPoint, moved: Bool, hit: HelixSolidHit?, depth: Float)?
    /// Seconds each frame took to encode, for checks.
    private(set) var spent: [Double] = []

    init(_ model: HelixSolidModel) {
        self.model = model
        super.init(frame: CGRect(x: 0, y: 0, width: 400, height: 400), device: nil)
        colorPixelFormat = HelixSolidDevice.color
        depthStencilPixelFormat = HelixSolidDevice.depth
        sampleCount = HelixSolidDevice.samples
        colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        framebufferOnly = true
        isPaused = true
        enableSetNeedsDisplay = true
        delegate = self
        marks.autoresizingMask = [.width, .height]
        marks.frame = bounds
        addSubview(marks)
        cube.turn = { [weak model] azimuth, elevation in model?.look(azimuth, elevation) }
        addSubview(cube)
        setAccessibilityElement(true)
        setAccessibilityRole(.image)
        setAccessibilityLabel("3D model")
        setAccessibilityIdentifier("helix.solid.canvas")
        setAccessibilityHelp("Drag or use the arrow keys to turn. Scroll to move, pinch to zoom, F to fit. In Measure, use Option with arrows and Return.")
    }
    required init(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    var aspect: Float { bounds.height > 1 ? Float(bounds.width / bounds.height) : 1.4 }

    var windowVisible = true {
        didSet { if oldValue != windowVisible { visibilityChanged() } }
    }

    var canAnimate: Bool {
        windowVisible && window?.isVisible == true && !isHiddenOrHasHiddenAncestor && delegate != nil
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        preferredFramesPerSecond = window?.screen?.maximumFramesPerSecond ?? 60
        visibilityChanged()
    }

    override func viewDidHide() {
        super.viewDidHide()
        visibilityChanged()
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        visibilityChanged()
    }

    private func visibilityChanged() {
        if canAnimate {
            model.resumeIfVisible()
            redraw()
        } else if let flight {
            model.renderer?.camera = flight.to
            land()
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        cube.needsDisplay = true
        redraw()
    }

    override func layout() {
        super.layout()
        cube.frame = CGRect(x: bounds.width - 84, y: 8, width: 76, height: 76)
        redraw()
    }

    /// Asks for one frame.
    func redraw() {
        guard delegate != nil else { return }
        if device == nil, let renderer = model.renderer {
            device = renderer.gpu.device
        }
        if isPaused, canAnimate { needsDisplay = true }
    }

    func release() {
        if model.view === self { model.view = nil }
        delegate = nil
        isPaused = true
        flight = nil
        releaseDrawables()
        device = nil
    }

    // MARK: Drawing

    static func color(_ color: Color, _ appearance: NSAppearance) -> SIMD3<Float> {
        var found = SIMD3<Float>(repeating: 0.5)
        appearance.performAsCurrentDrawingAppearance {
            if let made = NSColor(color).usingColorSpace(.sRGB) {
                found = SIMD3(Float(made.redComponent), Float(made.greenComponent), Float(made.blueComponent))
            }
        }
        return found
    }

    private var colors: HelixSolidRenderer.Colors {
        let look = effectiveAppearance
        let paper = Self.color(.helixSidebar, look)
        return .init(paper: paper, ink: Self.color(.helixConversation, look), accent: Self.color(.helixMint, look),
                     dark: simd_dot(paper, SIMD3(0.3, 0.6, 0.1)) < 0.5)
    }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) { redraw() }

    func draw(in view: MTKView) {
        guard canAnimate, let renderer = model.renderer, model.ready, bounds.width > 1, drawableSize.width > 1 else { return }
        let start = CACurrentMediaTime()
        if !model.fitted {
            // The first real size; until now the shape of the view was a guess.
            renderer.camera.fit(renderer.bounds, aspect: aspect)
            model.fitted = bounds.width >= 40
        }
        if let flight {
            let t = min(1, Float((start - flight.start) / 0.32))
            renderer.camera = .blend(flight.from, flight.to, 1 - pow(1 - t, 3))
            if t >= 1 { land() }
        }
        renderer.colors = colors
        guard let pass = currentRenderPassDescriptor, let drawable = currentDrawable,
              let buffer = renderer.gpu.queue.makeCommandBuffer() else { return }
        renderer.draw(buffer, pass, size: drawableSize, scale: Float(drawableSize.width / bounds.width))
        buffer.present(drawable)
        buffer.commit()
        marks.show(model.measured, renderer.matrix(bounds.size), bounds.size)
        cube.show(renderer.camera, ink: .helixConversation)
        if spent.count < 100_000 { spent.append(CACurrentMediaTime() - start) }
    }

    func fly(to camera: HelixSolidCamera) {
        guard let renderer = model.renderer else { return }
        if !canAnimate || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion || window?.occlusionState.contains(.visible) != true {
            land()
            renderer.camera = camera
            return redraw()
        }
        flight = (renderer.camera, camera, CACurrentMediaTime())
        enableSetNeedsDisplay = false
        isPaused = false
    }

    private func land() {
        flight = nil
        isPaused = true
        enableSetNeedsDisplay = true
    }

    private func turn(_ change: (inout HelixSolidCamera) -> Void) {
        guard let renderer = model.renderer else { return }
        if flight != nil { land() }
        change(&renderer.camera)
        model.turned(renderer.camera)
        redraw()
    }

    // MARK: Pointer

    private func point(_ event: NSEvent) -> CGPoint { convert(event.locationInWindow, from: nil) }

    /// -1 to 1 with y up, as the camera takes it.
    private func spot(_ point: CGPoint) -> SIMD2<Float> {
        SIMD2(Float(point.x / max(bounds.width, 1)) * 2 - 1, 1 - Float(point.y / max(bounds.height, 1)) * 2)
    }

    private func pan(_ dx: CGFloat, _ dy: CGFloat) {
        turn { camera in
            let axes = camera.axes
            let scale = 2 * camera.distance * tan(HelixSolidCamera.field / 2) / Float(max(bounds.height, 1))
            camera.target += (axes.up * Float(dy) - axes.right * Float(dx)) * scale
        }
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        clearAim()
        let point = point(event)
        press = (point, false, nil, 0)
        if model.mode == .physics, let renderer = model.renderer, let hit = renderer.hit(point, in: bounds.size) {
            press = (point, false, hit, simd_dot(renderer.camera.eye - hit.at, renderer.camera.axes.back))
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard var now = press else { return }
        let point = point(event)
        if !now.moved {
            guard hypot(point.x - now.point.x, point.y - now.point.y) > 3 else { return }
            now.moved = true
            press = now
            if let hit = now.hit { model.grab(hit) }
        }
        if now.hit != nil, let renderer = model.renderer {
            let camera = renderer.camera, ray = camera.ray(spot(point), aspect: aspect)
            model.drag(to: camera.eye + ray * (now.depth / -simd_dot(ray, camera.axes.back)))
        } else if event.modifierFlags.contains(.shift) {
            pan(event.deltaX, event.deltaY)
        } else {
            turn { $0.orbit(Float(event.deltaX) * 0.45, Float(event.deltaY) * 0.45) }
        }
    }

    override func mouseUp(with event: NSEvent) {
        guard let now = press else { return }
        press = nil
        if now.hit != nil, now.moved { return model.letGo() }
        guard !now.moved else { return }
        let point = point(event)
        if let hit = now.hit, let renderer = model.renderer {
            return model.push(hit, along: renderer.camera.ray(spot(point), aspect: aspect))
        }
        let hit = model.renderer?.hit(point, in: bounds.size)
        if event.clickCount == 2, !model.measuring { return model.fit(hit?.part) }
        model.clicked(hit, at: point)
    }

    override func rightMouseDragged(with event: NSEvent) { pan(event.deltaX, event.deltaY) }
    override func otherMouseDragged(with event: NSEvent) { pan(event.deltaX, event.deltaY) }

    override func scrollWheel(with event: NSEvent) {
        if event.hasPreciseScrollingDeltas, event.modifierFlags.intersection([.command, .option]).isEmpty {
            pan(event.scrollingDeltaX, event.scrollingDeltaY)
        } else {
            let step = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY * 0.01 : event.scrollingDeltaY * 0.08
            zoom(exp(-Float(step)), point(event))
        }
    }

    override func magnify(with event: NSEvent) { zoom(1 / max(0.2, 1 + Float(event.magnification)), point(event)) }

    private func zoom(_ factor: Float, _ point: CGPoint) {
        let limits = model.limits
        turn { $0.zoom(factor, at: spot(point), aspect: aspect, limits: limits) }
    }

    func clearAim() {
        guard marks.target != nil else { return }
        marks.target = nil
        setAccessibilityValue(nil)
        redraw()
    }

    /// Both input methods use the same visible surfaces and corner snapping.
    private func measure(_ event: NSEvent) -> Bool {
        guard model.measuring, model.ready, let renderer = model.renderer,
              event.modifierFlags.isDisjoint(with: [.command, .control]) else { return false }
        var point = marks.target ?? CGPoint(x: bounds.midX, y: bounds.midY)
        let pick = event.keyCode == 36 || event.keyCode == 76
        if pick && event.isARepeat { return true }
        if !pick {
            guard event.modifierFlags.contains(.option) else { return false }
            let step: CGFloat = event.modifierFlags.contains(.shift) ? 1 : 8
            switch event.keyCode {
            case 123: point.x -= step
            case 124: point.x += step
            case 125: point.y += step
            case 126: point.y -= step
            default: return false
            }
        }
        point.x = max(0, min(bounds.width - 1, point.x))
        point.y = max(0, min(bounds.height - 1, point.y))
        marks.target = point
        redraw()
        let hit = renderer.hit(point, in: bounds.size)
        if pick { model.clicked(hit, at: point) }
        let value: String
        if let hit {
            let location = renderer.snap(hit, near: point, in: bounds.size)
            let coordinates = [location.x, location.y, location.z].map(HelixSolidFormat.length).joined(separator: ", ")
            value = model.scene.parts[hit.part].name + ", " + coordinates + " mm"
        } else {
            value = "Outside the model"
        }
        setAccessibilityValue(value)
        NSAccessibility.post(element: self, notification: .valueChanged)
        if pick && hit == nil { AccessibilityNotification.Announcement(value).post() }
        return true
    }

    override func keyDown(with event: NSEvent) {
        if measure(event) { return }
        guard event.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return super.keyDown(with: event) }
        switch event.keyCode {
        case 123: turn { $0.orbit(-10, 0) }
        case 124: turn { $0.orbit(10, 0) }
        case 125: turn { $0.orbit(0, -10) }
        case 126: turn { $0.orbit(0, 10) }
        case 53:
            if model.measuring { model.measuring = false } else { model.clearSelection() }
        default:
            switch event.charactersIgnoringModifiers {
            case "f": model.fit(model.chosen?.part)
            case "+", "=": model.zoom(1)
            case "-": model.zoom(-1)
            default: super.keyDown(with: event)
            }
        }
    }
}

/// The measured line over the drawing.
private final class HelixSolidMarks: NSView {
    private let line = CAShapeLayer(), dots = CAShapeLayer()
    private let halo = CAShapeLayer(), cross = CAShapeLayer()
    var target: CGPoint?
    private let text = CATextLayer()

    override init(frame: CGRect) {
        super.init(frame: frame)
        wantsLayer = true
        for part in [line, dots, text, halo, cross] { layer?.addSublayer(part) }
        // A two-tone cross remains visible on dark and light materials alike.
        halo.fillColor = nil
        cross.fillColor = nil
        halo.strokeColor = NSColor.white.cgColor
        halo.lineWidth = 3
        cross.strokeColor = NSColor.black.cgColor
        cross.lineWidth = 1
        line.fillColor = nil
        line.lineWidth = 1.5
        text.fontSize = 12
        text.font = NSFont.monospacedDigitSystemFont(ofSize: 12, weight: .semibold)
        text.alignmentMode = .center
        text.cornerRadius = 5
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(_ measured: HelixSolidModel.Measured?, _ matrix: simd_float4x4, _ size: CGSize) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        isHidden = measured == nil && target == nil
        if let target {
            let aim = CGMutablePath()
            aim.addLines(between: [CGPoint(x: target.x - 8, y: target.y), CGPoint(x: target.x + 8, y: target.y)])
            aim.move(to: CGPoint(x: target.x, y: target.y - 8))
            aim.addLine(to: CGPoint(x: target.x, y: target.y + 8))
            halo.path = aim
            cross.path = aim
        } else {
            halo.path = nil
            cross.path = nil
        }
        guard let measured else {
            line.path = nil
            dots.path = nil
            text.isHidden = true
            return
        }
        effectiveAppearance.performAsCurrentDrawingAppearance {
            line.strokeColor = NSColor(Color.helixMint).cgColor
            dots.fillColor = NSColor(Color.helixMint).cgColor
            text.foregroundColor = NSColor(Color.helixConversation).cgColor
            text.backgroundColor = NSColor(Color.helixPopover).cgColor
        }
        text.contentsScale = window?.backingScaleFactor ?? 2
        let ends = [measured.from, measured.to].compactMap { $0 }
            .compactMap { HelixSolidRenderer.project($0, matrix, size) }
        let path = CGMutablePath(), round = CGMutablePath()
        for end in ends { round.addEllipse(in: CGRect(x: end.x - 3.5, y: end.y - 3.5, width: 7, height: 7)) }
        if ends.count == 2 { path.addLines(between: ends) }
        line.path = path
        dots.path = round
        text.isHidden = ends.count < 2
        if ends.count == 2, let distance = measured.distance {
            text.string = HelixSolidFormat.length(distance) + " mm"
            let width = CGFloat((text.string as? String ?? "").count) * 7.4 + 12
            text.frame = CGRect(x: (ends[0].x + ends[1].x - width) / 2, y: (ends[0].y + ends[1].y) / 2 - 22, width: width, height: 17)
        }
    }
}

/// A small cube that turns with the model. A click on a side looks at it.
final class HelixViewCube: NSView {
    var turn: (Float, Float) -> Void = { _, _ in }
    private var camera = HelixSolidCamera()
    private var ink = Color.primary
    private var hover: Int?

    private static let sides: [(title: String, normal: SIMD3<Float>, up: SIMD3<Float>, azimuth: Float, elevation: Float)] = [
        ("Front", SIMD3(0, -1, 0), SIMD3(0, 0, 1), 0, 0), ("Right", SIMD3(1, 0, 0), SIMD3(0, 0, 1), 90, 0),
        ("Back", SIMD3(0, 1, 0), SIMD3(0, 0, 1), 180, 0), ("Left", SIMD3(-1, 0, 0), SIMD3(0, 0, 1), 270, 0),
        ("Top", SIMD3(0, 0, 1), SIMD3(0, 1, 0), 0, 90), ("Bottom", SIMD3(0, 0, -1), SIMD3(0, -1, 0), 0, -90)
    ]

    override var isFlipped: Bool { true }

    override init(frame: CGRect) {
        super.init(frame: frame)
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("View cube")
        setAccessibilityIdentifier("helix.solid.cube")
        setAccessibilityHelp("Choose a face to look at that side of the model.")
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ next: HelixSolidCamera, ink: Color) {
        if next.azimuth != camera.azimuth || next.elevation != camera.elevation || self.ink != ink { needsDisplay = true }
        camera = next
        self.ink = ink
    }

    private func place(_ p: SIMD3<Float>) -> CGPoint {
        let axes = camera.axes, scale = Float(bounds.width) * 0.29
        return CGPoint(x: bounds.midX + CGFloat(simd_dot(p, axes.right) * scale), y: bounds.midY - CGFloat(simd_dot(p, axes.up) * scale))
    }

    private func corners(_ side: Int) -> [CGPoint] {
        let (_, n, up, _, _) = Self.sides[side]
        let right = simd_cross(up, n)
        return [n - right + up, n + right + up, n + right - up, n - right - up].map(place)
    }

    private func facing(_ side: Int) -> Float { simd_dot(Self.sides[side].normal, camera.axes.back) }

    private func side(at point: CGPoint) -> Int? {
        Self.sides.indices.filter { facing($0) > 0.08 }.first { side in
            let path = CGMutablePath()
            path.addLines(between: corners(side))
            path.closeSubpath()
            return path.contains(point)
        }
    }

    override func draw(_ dirty: NSRect) {
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        let ink = NSColor(ink)
        for side in Self.sides.indices where facing(side) > 0.001 {
            let points = corners(side), path = CGMutablePath()
            path.addLines(between: points)
            path.closeSubpath()
            context.addPath(path)
            context.setFillColor(NSColor(hover == side ? Color.helixSelection : Color.helixPopover).cgColor)
            context.fillPath()
            context.addPath(path)
            context.setStrokeColor(ink.withAlphaComponent(0.35).cgColor)
            context.setLineWidth(1)
            context.strokePath()
            let facing = facing(side)
            guard facing > 0.3 else { continue }
            let title = Self.sides[side].title as NSString
            let look: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: 11, weight: .semibold),
                                                       .foregroundColor: ink.withAlphaComponent(CGFloat(min(1, facing * 1.4)))]
            let size = title.size(withAttributes: look)
            // The word lies on its side: the side's own axes become the text's.
            let across = CGVector(dx: (points[1].x - points[0].x) / 44, dy: (points[1].y - points[0].y) / 44)
            let down = CGVector(dx: (points[3].x - points[0].x) / 44, dy: (points[3].y - points[0].y) / 44)
            let middle = CGPoint(x: (points[0].x + points[2].x) / 2, y: (points[0].y + points[2].y) / 2)
            context.saveGState()
            context.concatenate(CGAffineTransform(a: across.dx, b: across.dy, c: down.dx, d: down.dy, tx: middle.x, ty: middle.y))
            title.draw(at: CGPoint(x: -size.width / 2, y: -size.height / 2), withAttributes: look)
            context.restoreGState()
        }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                       owner: self))
    }
    private func point(_ event: NSEvent) -> CGPoint { convert(event.locationInWindow, from: nil) }
    override func mouseMoved(with event: NSEvent) {
        let next = side(at: point(event))
        if next != hover { hover = next; needsDisplay = true }
    }
    override func mouseExited(with event: NSEvent) { hover = nil; needsDisplay = true }
    override func mouseDown(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {
        guard let side = side(at: point(event)) else { return turn(35, 30) }
        turn(Self.sides[side].azimuth, Self.sides[side].elevation)
    }
    override func accessibilityChildren() -> [Any]? {
        Self.sides.indices.map { side in
            let child = HelixCubeSide()
            child.setAccessibilityRole(.button)
            child.setAccessibilityLabel(Self.sides[side].title + " view")
            child.setAccessibilityIdentifier("helix.solid.cube." + Self.sides[side].title.lowercased())
            child.setAccessibilityHelp("Turns the model to this view.")
            child.setAccessibilityParent(self)
            child.press = { [weak self] in self?.turn(Self.sides[side].azimuth, Self.sides[side].elevation) }
            return child
        }
    }
}

private final class HelixCubeSide: NSAccessibilityElement {
    var press: () -> Void = {}
    override func accessibilityPerformPress() -> Bool { press(); return true }
}

struct HelixSolidCanvas: NSViewRepresentable {
    let model: HelixSolidModel
    @Environment(\.helixWindowVisible) private var windowVisible

    func makeNSView(context: Context) -> HelixSolidView {
        let view = HelixSolidView(model)
        view.windowVisible = windowVisible
        model.view = view
        return view
    }

    func updateNSView(_ view: HelixSolidView, context: Context) {
        model.view = view
        view.windowVisible = windowVisible
        model.resumeIfVisible()
    }

    static func dismantleNSView(_ view: HelixSolidView, coordinator: ()) { view.release() }
}
