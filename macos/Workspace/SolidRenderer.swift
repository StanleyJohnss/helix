import AppKit
import Metal
import MetalPerformanceShaders
import simd

/// How the scene is shown.
struct HelixSolidLook: Equatable {
    enum Style { case shaded, wire, xray }
    struct Cut: Equatable {
        var axis = 1
        var at: Float = 0
        /// Keeps the other half.
        var flipped = false
    }
    struct Stress: Equatable {
        var part: Int
        var mesh: HelixSolidMesh
        /// The top of the color scale.
        var top: Float
        /// How much the bending is exaggerated, 0 for the shape at rest.
        var bend: Float
        static func == (a: Self, b: Self) -> Bool {
            a.part == b.part && a.mesh === b.mesh && a.top == b.top && a.bend == b.bend
        }
    }

    var style = Style.shaded
    var cut: Cut?
    /// 0 to 1.
    var explode: Float = 0
    var hidden: Set<String> = []
    var part: Int?
    var face: Int?
    var printing = false
    var stress: Stress?
    /// From the simulation, in place of the parts' own.
    var poses: [simd_float4x4]?
}

struct HelixSolidHit: Equatable {
    let part: Int, triangle: Int, face: Int
    /// In the assembly as shown.
    let at: SIMD3<Float>
    let normal: SIMD3<Float>
}

/// The device and pipelines, made once for all models.
final class HelixSolidDevice: @unchecked Sendable {
    static let color = MTLPixelFormat.bgra8Unorm, depth = MTLPixelFormat.depth32Float_stencil8, samples = 4
    /// Compiling takes a moment, so the first model waits for it off the main thread.
    static let shared = Task.detached(priority: .userInitiated) { HelixSolidDevice() }

    let device: MTLDevice, queue: MTLCommandQueue
    let solid, ghost, edge, stencil, cap, ground, shade, pick, pickStencil, pickCap: MTLRenderPipelineState
    let write, read, all, count, fill: MTLDepthStencilState

    private init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue(),
              let library = try? device.makeLibrary(source: helixSolidShaders, options: nil) else { return nil }
        self.device = device
        self.queue = queue
        func pipeline(_ vertex: String, _ fragment: String?, blend: Bool = false, colors: Bool = true,
                      change: (MTLRenderPipelineDescriptor) -> Void = { _ in }) -> MTLRenderPipelineState? {
            let made = MTLRenderPipelineDescriptor()
            made.vertexFunction = library.makeFunction(name: vertex)
            made.fragmentFunction = fragment.flatMap(library.makeFunction)
            made.rasterSampleCount = Self.samples
            made.depthAttachmentPixelFormat = Self.depth
            made.stencilAttachmentPixelFormat = Self.depth
            let target = made.colorAttachments[0]!
            target.pixelFormat = Self.color
            if !colors { target.writeMask = [] }
            if blend {
                target.isBlendingEnabled = true
                target.sourceRGBBlendFactor = .sourceAlpha
                target.destinationRGBBlendFactor = .oneMinusSourceAlpha
                target.sourceAlphaBlendFactor = .one
                target.destinationAlphaBlendFactor = .oneMinusSourceAlpha
            }
            change(made)
            return try? device.makeRenderPipelineState(descriptor: made)
        }
        func plain(_ made: MTLRenderPipelineDescriptor, _ format: MTLPixelFormat) {
            made.rasterSampleCount = 1
            made.stencilAttachmentPixelFormat = .invalid
            made.colorAttachments[0].pixelFormat = format
        }
        func single(_ made: MTLRenderPipelineDescriptor) {
            made.rasterSampleCount = 1
            made.colorAttachments[0].pixelFormat = .rg32Uint
        }
        guard let solid = pipeline("solid_vertex", "solid_fragment"),
              let ghost = pipeline("solid_vertex", "solid_fragment", blend: true),
              let edge = pipeline("edge_vertex", "edge_fragment", blend: true),
              let stencil = pipeline("solid_vertex", nil, colors: false),
              let cap = pipeline("cap_vertex", "cap_fragment"),
              let ground = pipeline("ground_vertex", "ground_fragment", blend: true, change: {
                  $0.colorAttachments[0].sourceRGBBlendFactor = .one
              }),
              let shade = pipeline("shade_vertex", "shade_fragment", blend: true, change: {
                  plain($0, .r8Unorm)
                  $0.depthAttachmentPixelFormat = .invalid
                  $0.colorAttachments[0].rgbBlendOperation = .max
                  $0.colorAttachments[0].sourceRGBBlendFactor = .one
                  $0.colorAttachments[0].destinationRGBBlendFactor = .one
              }),
              let pick = pipeline("solid_vertex", "pick_fragment", change: single),
              let pickStencil = pipeline("solid_vertex", nil, colors: false, change: single),
              let pickCap = pipeline("cap_vertex", "pick_cap_fragment", change: single) else { return nil }
        (self.solid, self.ghost, self.edge, self.stencil) = (solid, ghost, edge, stencil)
        (self.cap, self.ground, self.shade, self.pick) = (cap, ground, shade, pick)
        (self.pickStencil, self.pickCap) = (pickStencil, pickCap)

        func depth(_ compare: MTLCompareFunction, write: Bool, change: (MTLDepthStencilDescriptor) -> Void = { _ in })
            -> MTLDepthStencilState {
            let made = MTLDepthStencilDescriptor()
            made.depthCompareFunction = compare
            made.isDepthWriteEnabled = write
            change(made)
            return device.makeDepthStencilState(descriptor: made)!
        }
        self.write = depth(.less, write: true)
        read = depth(.lessEqual, write: false)
        all = depth(.always, write: false)
        count = depth(.always, write: false) {
            let front = MTLStencilDescriptor(), back = MTLStencilDescriptor()
            front.depthStencilPassOperation = .decrementWrap
            back.depthStencilPassOperation = .incrementWrap
            $0.frontFaceStencil = front
            $0.backFaceStencil = back
        }
        fill = depth(.less, write: true) {
            let face = MTLStencilDescriptor()
            face.stencilCompareFunction = .notEqual
            face.depthFailureOperation = .zero
            face.depthStencilPassOperation = .zero
            $0.frontFaceStencil = face
            $0.backFaceStencil = face
        }
    }
}

/// Draws a scene into any target of the right format. It holds no view, so
/// the same code fills the window and makes pictures.
@MainActor final class HelixSolidRenderer {
    private struct Frame {
        var matrix = matrix_identity_float4x4
        var eye = SIMD4<Float>(), right = SIMD4<Float>(), up = SIMD4<Float>(), back = SIMD4<Float>()
        var plane = SIMD4<Float>()
        var ink = SIMD4<Float>(), accent = SIMD4<Float>(), paper = SIMD4<Float>()
        var size = SIMD2<Float>()
        var ground: Float = 0, radius: Float = 1
        var middle = SIMD4<Float>()
        var dark: Float = 0, line: Float = 1
        var cut: UInt32 = 0, pad: UInt32 = 0
    }
    private struct Part {
        var pose = matrix_identity_float4x4
        var color = SIMD4<Float>(repeating: 1)
        var metallic: Float = 0, roughness: Float = 0.6, alpha: Float = 1, bend: Float = 0
        var top: Float = 1
        var face: Int32 = -1
        var paint: UInt32 = 0, chosen: UInt32 = 0
        var id: UInt32 = 0, pad0: UInt32 = 0, pad1: UInt32 = 0, pad2: UInt32 = 0
    }
    struct Colors: Equatable {
        var paper = SIMD3<Float>(repeating: 1), ink = SIMD3<Float>(repeating: 0), accent = SIMD3<Float>(0, 0.7, 0.5)
        var dark = false
    }

    let gpu: HelixSolidDevice
    var scene = HelixSolidScene() { didSet { measure() } }
    var look = HelixSolidLook() {
        didSet {
            if look.explode != oldValue.explode || look.poses != oldValue.poses || look.hidden != oldValue.hidden { measure() }
            if look.cut != oldValue.cut { shadowed = false }
        }
    }
    /// Print marks by part.
    var marks: [Int: MTLBuffer] = [:]
    var colors = Colors()
    var camera = HelixSolidCamera()
    /// What is on screen, as posed now.
    private(set) var bounds = HelixSolidBounds()
    /// The size and floor the camera limits, grid and shadow follow.
    private(set) var ground: Float = 0
    private(set) var radius: Float = 1
    private(set) var middle = SIMD3<Float>.zero
    private(set) var frames = 0
    private var shadow: (sharp: MTLTexture, soft: MTLTexture)?
    private var shadowed = false

    init(_ gpu: HelixSolidDevice) { self.gpu = gpu }

    // MARK: Poses

    func pose(_ index: Int) -> simd_float4x4 {
        if let poses = look.poses, poses.indices.contains(index) { return poses[index] }
        var pose = scene.parts[index].pose
        pose.columns.3 += SIMD4(scene.parts[index].explode * look.explode, 0)
        return pose
    }

    func shows(_ index: Int) -> Bool { scene.parts[index].mesh != nil && !look.hidden.contains(scene.parts[index].id) }

    func box(_ index: Int) -> HelixSolidBounds {
        var box = HelixSolidBounds()
        let pose = pose(index)
        for corner in scene.parts[index].bounds.corners where !scene.parts[index].bounds.isEmpty { box.add(pose.point(corner)) }
        return box
    }

    /// The simulation keeps the floor and scale it started with.
    private func measure() {
        shadowed = false
        var next = HelixSolidBounds()
        for index in scene.parts.indices where shows(index) {
            let box = box(index)
            if !box.isEmpty { next.add(box.min); next.add(box.max) }
        }
        bounds = next
        guard look.poses == nil, !next.isEmpty else { return }
        (ground, radius, middle) = (next.min.z, next.radius, next.center)
    }

    // MARK: Drawing

    private func plane(_ cut: HelixSolidLook.Cut) -> SIMD4<Float> {
        var normal = SIMD3<Float>.zero
        // The usual cut takes away the half towards the viewer of that side:
        // right for x, front for y, top for z.
        let sign: Float = (cut.axis == 1 ? 1 : -1) * (cut.flipped ? -1 : 1)
        normal[cut.axis] = sign
        return SIMD4(normal, -sign * cut.at)
    }

    private var shownCut: HelixSolidLook.Cut? { look.cut }

    func matrix(_ size: CGSize) -> simd_float4x4 {
        let reach = simd_length(camera.eye - middle)
        let near = max(camera.distance * 0.01, reach - radius * 9), far = reach + radius * 9
        return HelixSolidCamera.projection(aspect: Float(size.width / max(size.height, 1)), near: near, far: max(far, near * 2))
            * camera.view
    }

    private func frame(_ size: CGSize, line: Float) -> Frame {
        var frame = Frame()
        let axes = camera.axes
        frame.matrix = matrix(size)
        frame.eye = SIMD4(camera.eye, 1)
        (frame.right, frame.up, frame.back) = (SIMD4(axes.right, 0), SIMD4(axes.up, 0), SIMD4(axes.back, 0))
        (frame.ink, frame.accent, frame.paper) = (SIMD4(colors.ink, 1), SIMD4(colors.accent, 1), SIMD4(colors.paper, 1))
        frame.size = SIMD2(Float(size.width), Float(size.height))
        (frame.ground, frame.radius, frame.middle) = (ground, radius, SIMD4(middle, 1))
        frame.dark = colors.dark ? 1 : 0
        frame.line = line
        if let cut = shownCut {
            frame.plane = plane(cut)
            frame.cut = 1
        }
        return frame
    }

    private func part(_ index: Int) -> (Part, HelixSolidMesh)? {
        guard shows(index), var mesh = scene.parts[index].mesh else { return nil }
        let source = scene.parts[index]
        var part = Part()
        part.pose = pose(index)
        part.color = SIMD4(source.color, 1)
        (part.metallic, part.roughness) = (source.metallic, source.roughness)
        part.id = UInt32(index)
        if look.part == index {
            part.chosen = 1
            part.face = Int32(look.face ?? -1)
        }
        if let stress = look.stress {
            if stress.part == index, stress.mesh.extraOffset != nil {
                mesh = stress.mesh
                (part.paint, part.top, part.bend, part.chosen) = (2, stress.top, stress.bend, 0)
            } else {
                part.alpha = 0.12
            }
        } else if look.printing {
            if marks[index] != nil { part.paint = 1 } else { part.alpha = 0.15 }
        }
        return (part, mesh)
    }

    /// Encodes one picture. The pass clears to `colors.paper`.
    func draw(_ buffer: MTLCommandBuffer, _ pass: MTLRenderPassDescriptor, size: CGSize, scale: Float) {
        frames += 1
        let parts = scene.parts.indices.compactMap(part)
        if !shadowed { shade(buffer, parts) }
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(colors.paper.x), green: Double(colors.paper.y),
                                                            blue: Double(colors.paper.z), alpha: 1)
        pass.colorAttachments[0].loadAction = .clear
        pass.depthAttachment.clearDepth = 1
        pass.depthAttachment.loadAction = .clear
        pass.stencilAttachment.loadAction = .clear
        guard let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        var frame = frame(size, line: 0.6 * scale)
        encoder.setVertexBytes(&frame, length: MemoryLayout<Frame>.stride, index: 0)
        encoder.setFragmentBytes(&frame, length: MemoryLayout<Frame>.stride, index: 0)
        encoder.setFrontFacing(.counterClockwise)

        let ghostly = look.style == .xray
        for (var part, mesh) in parts where part.alpha == 1 && !ghostly {
            if look.style == .wire, part.paint == 0 {
                part.paint = 3
                part.color = SIMD4(colors.paper, 1)
                // The surface only hides what is behind it.
                encoder.setDepthBias(1, slopeScale: 1.5, clamp: 0)
                solid(encoder, gpu.solid, gpu.write, part, mesh)
                encoder.setDepthBias(0, slopeScale: 0, clamp: 0)
                let tint: Float = look.part == Int(part.id) ? 1 : 0
                part.color = SIMD4(simd_mix(simd_mix(colors.paper, colors.ink, SIMD3(repeating: 0.34)), colors.accent,
                                            SIMD3(repeating: tint)), 1)
                encoder.setTriangleFillMode(.lines)
                solid(encoder, gpu.solid, gpu.read, part, mesh)
                encoder.setTriangleFillMode(.fill)
            } else {
                solid(encoder, gpu.solid, gpu.write, part, mesh)
            }
        }
        if shownCut != nil && !ghostly {
            for (part, mesh) in parts where part.alpha == 1 { cap(encoder, part, mesh) }
        }
        for (part, mesh) in parts where part.bend == 0 {
            edges(encoder, part, mesh, hidden: ghostly || part.alpha < 1)
        }

        encoder.setRenderPipelineState(gpu.ground)
        encoder.setDepthStencilState(gpu.read)
        encoder.setFragmentTexture(shadow?.soft, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)

        for (var part, mesh) in parts where ghostly || part.alpha < 1 {
            if ghostly, part.alpha == 1 { part.alpha = look.part == Int(part.id) ? 0.5 : 0.24 }
            // The far side first, so that the near one lies over it everywhere.
            for side in [MTLCullMode.front, .back] {
                encoder.setCullMode(side)
                solid(encoder, gpu.ghost, gpu.read, part, mesh)
            }
        }
        encoder.endEncoding()
    }

    private func solid(_ encoder: MTLRenderCommandEncoder, _ pipeline: MTLRenderPipelineState, _ depth: MTLDepthStencilState,
                       _ part: Part, _ mesh: HelixSolidMesh) {
        var part = part
        encoder.setRenderPipelineState(pipeline)
        encoder.setDepthStencilState(depth)
        encoder.setVertexBytes(&part, length: MemoryLayout<Part>.stride, index: 1)
        encoder.setFragmentBytes(&part, length: MemoryLayout<Part>.stride, index: 1)
        encoder.setVertexBuffer(mesh.buffer, offset: HelixSolidMesh.vertexOffset, index: 2)
        encoder.setVertexBuffer(mesh.buffer, offset: mesh.extraOffset ?? 0, index: 3)
        encoder.setFragmentBuffer(mesh.buffer, offset: mesh.faceOffset, index: 2)
        encoder.setFragmentBuffer(part.paint == 1 ? marks[Int(part.id)] : mesh.buffer, offset: 0, index: 3)
        encoder.drawIndexedPrimitives(type: .triangle, indexCount: mesh.triangles * 3, indexType: .uint32,
                                      indexBuffer: mesh.buffer, indexBufferOffset: mesh.indexOffset)
    }

    private func cap(_ encoder: MTLRenderCommandEncoder, _ part: Part, _ mesh: HelixSolidMesh, picking: Bool = false) {
        solid(encoder, picking ? gpu.pickStencil : gpu.stencil, gpu.count, part, mesh)
        encoder.setRenderPipelineState(picking ? gpu.pickCap : gpu.cap)
        encoder.setDepthStencilState(gpu.fill)
        encoder.setStencilReferenceValue(0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
    }

    private func edges(_ encoder: MTLRenderCommandEncoder, _ part: Part, _ mesh: HelixSolidMesh, hidden: Bool) {
        guard mesh.edges > 0 else { return }
        var part = part
        encoder.setRenderPipelineState(gpu.edge)
        encoder.setVertexBytes(&part, length: MemoryLayout<Part>.stride, index: 1)
        encoder.setVertexBuffer(mesh.buffer, offset: mesh.edgeOffset, index: 2)
        func draw(_ alpha: Float, _ depth: MTLDepthStencilState) {
            // Dark lines on the part's own color, light ones when it is dark itself.
            let bright = simd_dot(simd_make_float3(part.color), SIMD3(0.3, 0.6, 0.1))
            let plain = look.style != .shaded || part.alpha < 1
            let line = plain ? colors.ink : SIMD3<Float>(repeating: bright < 0.22 ? 0.62 : 0.06)
            var color = SIMD4(line, alpha)
            encoder.setFragmentBytes(&color, length: 16, index: 4)
            encoder.setDepthStencilState(depth)
            encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: mesh.edges * 6)
        }
        if hidden { draw(part.alpha < 1 ? 0.14 : 0.42, gpu.all) } else { draw(0.72, gpu.read) }
    }

    /// The soft darkness under the model: how close each point above is to the ground.
    private func shade(_ buffer: MTLCommandBuffer, _ parts: [(Part, HelixSolidMesh)]) {
        if shadow == nil {
            let made = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .r8Unorm, width: 256, height: 256, mipmapped: false)
            made.usage = [.renderTarget, .shaderRead, .shaderWrite]
            made.storageMode = .private
            guard let sharp = gpu.device.makeTexture(descriptor: made), let soft = gpu.device.makeTexture(descriptor: made)
            else { return }
            shadow = (sharp, soft)
        }
        guard let shadow else { return }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = shadow.sharp
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        guard let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        var frame = frame(CGSize(width: 256, height: 256), line: 1)
        encoder.setVertexBytes(&frame, length: MemoryLayout<Frame>.stride, index: 0)
        encoder.setRenderPipelineState(gpu.shade)
        for (var part, mesh) in parts where part.alpha == 1 {
            encoder.setVertexBytes(&part, length: MemoryLayout<Part>.stride, index: 1)
            encoder.setVertexBuffer(mesh.buffer, offset: HelixSolidMesh.vertexOffset, index: 2)
            encoder.drawIndexedPrimitives(type: .triangle, indexCount: mesh.triangles * 3, indexType: .uint32,
                                          indexBuffer: mesh.buffer, indexBufferOffset: mesh.indexOffset)
        }
        encoder.endEncoding()
        let blur = MPSImageGaussianBlur(device: gpu.device, sigma: 5)
        blur.edgeMode = .zero
        blur.encode(commandBuffer: buffer, sourceTexture: shadow.sharp, destinationTexture: shadow.soft)
        shadowed = true
    }

    // MARK: Picking and pictures

    /// What is under a point of the view, in its points from the top left.
    func hit(_ point: CGPoint, in size: CGSize) -> HelixSolidHit? {
        guard size.width > 1, size.height > 1 else { return nil }
        let x = Float(point.x / size.width) * 2 - 1, y = 1 - Float(point.y / size.height) * 2
        func texture(_ format: MTLPixelFormat, _ mode: MTLStorageMode) -> MTLTexture? {
            let made = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: format, width: 1, height: 1, mipmapped: false)
            made.usage = .renderTarget
            made.storageMode = mode
            return gpu.device.makeTexture(descriptor: made)
        }
        guard let ids = texture(.rg32Uint, .private), let depth = texture(HelixSolidDevice.depth, .private),
              let read = gpu.device.makeBuffer(length: 256, options: .storageModeShared),
              let buffer = gpu.queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = ids
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.depthAttachment.texture = depth
        pass.depthAttachment.loadAction = .clear
        pass.depthAttachment.clearDepth = 1
        pass.stencilAttachment.texture = depth
        pass.stencilAttachment.loadAction = .clear
        guard let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return nil }
        encoder.setFrontFacing(.counterClockwise)
        // The one pixel of the target covers one point of the view.
        let w = Float(size.width), h = Float(size.height)
        var frame = frame(size, line: 1)
        frame.matrix = simd_float4x4(rows: [SIMD4(w, 0, 0, -x * w), SIMD4(0, h, 0, -y * h), SIMD4(0, 0, 1, 0), SIMD4(0, 0, 0, 1)])
            * frame.matrix
        encoder.setVertexBytes(&frame, length: MemoryLayout<Frame>.stride, index: 0)
        encoder.setFragmentBytes(&frame, length: MemoryLayout<Frame>.stride, index: 0)
        let parts = scene.parts.indices.compactMap(part).filter { $0.0.alpha == 1 }
        for (part, mesh) in parts { solid(encoder, gpu.pick, gpu.write, part, mesh) }
        if look.cut != nil {
            for (part, mesh) in parts { cap(encoder, part, mesh, picking: true) }
        }
        encoder.endEncoding()
        guard let copy = buffer.makeBlitCommandEncoder() else { return nil }
        copy.copy(from: ids, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(), sourceSize: MTLSize(width: 1, height: 1, depth: 1),
                  to: read, destinationOffset: 0, destinationBytesPerRow: 256, destinationBytesPerImage: 256)
        copy.endEncoding()
        buffer.commit()
        buffer.waitUntilCompleted()
        let found = read.contents().loadUnaligned(as: SIMD2<UInt32>.self)
        let index = Int(found.x) - 1, triangle = Int(found.y)
        guard scene.parts.indices.contains(index), let (drawn, mesh) = part(index) else { return nil }
        let ray = camera.ray(SIMD2(x, y), aspect: w / h), eye = camera.eye
        if let cut = look.cut, found.y == .max {
            // The filled cut of a part rather than one of its triangles.
            let plane = plane(cut), across = SIMD3(plane.x, plane.y, plane.z), fall = simd_dot(ray, across)
            guard abs(fall) > 1e-5 else { return nil }
            let at = eye - ray * ((simd_dot(across, eye) + plane.w) / fall)
            return HelixSolidHit(part: index, triangle: 0, face: -1, at: at, normal: -across)
        }
        guard triangle < mesh.triangles else { return nil }
        // The exact place comes from the triangle rather than from the depth.
        let corners = mesh.corners(triangle, bend: drawn.paint == 2 ? drawn.bend : 0).map(pose(index).point)
        let normal = simd_normalize(simd_cross(corners[1] - corners[0], corners[2] - corners[0]))
        let slope = simd_dot(ray, normal)
        let at = abs(slope) > 1e-5 ? eye + ray * (simd_dot(corners[0] - eye, normal) / slope)
            : (corners[0] + corners[1] + corners[2]) / 3
        return HelixSolidHit(part: index, triangle: triangle, face: mesh.face(triangle), at: at, normal: normal)
    }

    /// A corner of the part's drawn edges within a few points of the click.
    func snap(_ hit: HelixSolidHit, near point: CGPoint, in size: CGSize, reach: CGFloat = 9) -> SIMD3<Float> {
        // Bent shapes are drawn without their edges in place.
        guard look.stress == nil, let mesh = scene.parts[hit.part].mesh, mesh.edges < 200_000 else { return hit.at }
        let plane = look.cut.map(plane)
        let pose = pose(hit.part), matrix = matrix(size)
        var best = (hit.at, reach)
        // A corner behind the surface that was clicked is not what was meant.
        let depth = simd_length(hit.at - camera.eye) + radius * 0.03
        for index in 0..<mesh.edges {
            let (a, b) = mesh.edge(index)
            for corner in [a, b] {
                let world = pose.point(corner)
                if let plane, simd_dot(plane, SIMD4(world, 1)) < -1e-4 * radius { continue }
                guard let shown = Self.project(world, matrix, size) else { continue }
                let away = hypot(shown.x - point.x, shown.y - point.y)
                if away < best.1, simd_length(world - camera.eye) < depth { best = (world, away) }
            }
        }
        return best.0
    }

    /// From the assembly to points of the view, from its top left.
    static func project(_ point: SIMD3<Float>, _ matrix: simd_float4x4, _ size: CGSize) -> CGPoint? {
        let p = matrix * SIMD4(point, 1)
        guard p.w > 1e-6 else { return nil }
        return CGPoint(x: CGFloat(p.x / p.w + 1) / 2 * size.width, y: CGFloat(1 - p.y / p.w) / 2 * size.height)
    }

    /// The view as an image.
    func picture(_ size: CGSize, scale: Float = 2) -> CGImage? {
        let width = Int(size.width), height = Int(size.height)
        guard width > 0, height > 0, width <= 8192, height <= 8192 else { return nil }
        func texture(_ format: MTLPixelFormat, samples: Int, _ mode: MTLStorageMode) -> MTLTexture? {
            let made = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: format, width: width, height: height, mipmapped: false)
            made.usage = .renderTarget
            made.storageMode = mode
            if samples > 1 { (made.textureType, made.sampleCount) = (.type2DMultisample, samples) }
            return gpu.device.makeTexture(descriptor: made)
        }
        let row = (width * 4 + 255) & ~255
        guard let many = texture(HelixSolidDevice.color, samples: HelixSolidDevice.samples, .private),
              let depth = texture(HelixSolidDevice.depth, samples: HelixSolidDevice.samples, .private),
              let flat = texture(HelixSolidDevice.color, samples: 1, .private),
              let read = gpu.device.makeBuffer(length: row * height, options: .storageModeShared),
              let buffer = gpu.queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = many
        pass.colorAttachments[0].resolveTexture = flat
        pass.colorAttachments[0].storeAction = .multisampleResolve
        pass.depthAttachment.texture = depth
        pass.stencilAttachment.texture = depth
        draw(buffer, pass, size: size, scale: scale)
        guard let copy = buffer.makeBlitCommandEncoder() else { return nil }
        copy.copy(from: flat, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(),
                  sourceSize: MTLSize(width: width, height: height, depth: 1),
                  to: read, destinationOffset: 0, destinationBytesPerRow: row, destinationBytesPerImage: row * height)
        copy.endEncoding()
        buffer.commit()
        buffer.waitUntilCompleted()
        guard buffer.status == .completed, let space = CGColorSpace(name: CGColorSpace.sRGB),
              let data = CGDataProvider(data: Data(bytes: read.contents(), count: row * height) as CFData) else { return nil }
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: row, space: space,
                       bitmapInfo: info, provider: data, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}

extension simd_float4x4 {
    func point(_ p: SIMD3<Float>) -> SIMD3<Float> { simd_make_float3(self * SIMD4(p, 1)) }
}
