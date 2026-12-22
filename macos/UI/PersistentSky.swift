import MetalKit
import SwiftUI

/// Speed of the flight. The picker changes it, the view reads it per frame.
@MainActor final class HelixSkyMotion {
    var pull: Float = 0
    var origin = CGPoint.zero
    fileprivate var boost: Float = 0
    func burst() { boost = 1.15 }
}

/// Layered stars that loop in depth over a faint nebula. Pulling past Max
/// stretches them away from the knob. Without Metal the gradient below stays.
struct HelixSky: NSViewRepresentable {
    let motion: HelixSkyMotion
    let active: Bool
    let still: Bool
    @Environment(\.helixWindowVisible) private var windowVisible

    func makeCoordinator() -> Renderer { Renderer(motion) }

    func makeNSView(context: Context) -> MTKView {
        let view = SkyView(frame: .zero, device: Renderer.device)
        view.colorPixelFormat = .bgra8Unorm
        view.framebufferOnly = false
        view.clearColor = MTLClearColor(red: 0.04, green: 0.06, blue: 0.15, alpha: 1)
        view.delegate = context.coordinator
        view.setAccessibilityElement(false)
        return view
    }

    func updateNSView(_ view: MTKView, context: Context) {
        context.coordinator.still = still
        view.enableSetNeedsDisplay = still
        view.isPaused = still || !active || !windowVisible
        if still && windowVisible { view.needsDisplay = true }
    }

    static func dismantleNSView(_ view: MTKView, coordinator: Renderer) {
        view.isPaused = true
        view.delegate = nil
    }

    private final class SkyView: MTKView {
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }

    @MainActor final class Renderer: NSObject, MTKViewDelegate {
        static let device = MTLCreateSystemDefaultDevice()
        // Compiled once from source, so the build needs no Metal toolchain.
        static let pipeline: MTLRenderPipelineState? = {
            guard let device, let library = try? device.makeLibrary(source: source, options: nil) else { return nil }
            let descriptor = MTLRenderPipelineDescriptor()
            descriptor.vertexFunction = library.makeFunction(name: "cover")
            descriptor.fragmentFunction = library.makeFunction(name: "sky")
            descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
            return try? device.makeRenderPipelineState(descriptor: descriptor)
        }()

        private let motion: HelixSkyMotion
        private let queue = Renderer.device?.makeCommandQueue()
        private let began = CACurrentMediaTime()
        private var last = 0.0
        private var depth: Float = 0
        private var warp: Float = 0
        var still = false

        init(_ motion: HelixSkyMotion) { self.motion = motion }

        func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {}

        func draw(in view: MTKView) {
            guard let pipeline = Self.pipeline, let pass = view.currentRenderPassDescriptor,
                  let drawable = view.currentDrawable, let buffer = queue?.makeCommandBuffer(),
                  let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
            let now = CACurrentMediaTime()
            let step = last == 0 ? 0 : Float(min(0.05, now - last))
            last = now
            warp += (motion.pull - warp) * (1 - exp(-step * 9))
            motion.boost *= exp(-step * 2.4)
            let speed = still ? 0 : min(1.4, warp * 0.7 + motion.boost)
            if !still { depth += step * (0.012 + speed * 0.32) }
            let scale = Float(view.drawableSize.width / max(1, view.bounds.width))
            var values: [Float] = [
                Float(view.drawableSize.width), Float(view.drawableSize.height),
                Float(motion.origin.x) * scale, Float(motion.origin.y) * scale,
                still ? 4 : Float(now - began), depth, speed, 0,
            ]
            encoder.setRenderPipelineState(pipeline)
            encoder.setFragmentBytes(&values, length: values.count * MemoryLayout<Float>.stride, index: 0)
            encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
            encoder.endEncoding()
            buffer.present(drawable)
            buffer.commit()
        }

        private static let source = """
        #include <metal_stdlib>
        using namespace metal;
        struct Values { float2 size; float2 origin; float time; float depth; float warp; float pad; };
        vertex float4 cover(uint i [[vertex_id]]) {
            return float4(i == 1 ? 3.0 : -1.0, i == 2 ? 3.0 : -1.0, 0.0, 1.0);
        }
        static float h(float2 p) { p = fract(p * float2(233.34, 851.73)); p += dot(p, p + 23.45); return fract(p.x * p.y); }
        static float n(float2 p) {
            float2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
            return mix(mix(h(i), h(i + float2(1, 0)), f.x), mix(h(i + float2(0, 1)), h(i + float2(1, 1)), f.x), f.y);
        }
        static float fbm(float2 p) { float v = 0.0, a = 0.5; for (int i = 0; i < 3; i++) { v += a * n(p); p = p * 2.02 + 7.1; a *= 0.5; } return v; }
        fragment float4 sky(float4 at [[position]], constant Values &u [[buffer(0)]]) {
            float2 px = float2(at.x, u.size.y - at.y), o = float2(u.origin.x, u.size.y - u.origin.y);
            float2 uv = (px - o) / min(u.size.x, u.size.y), q = px / u.size;
            float3 col = mix(float3(.030, .038, .105), float3(.055, .045, .150), q.y * .8 + q.x * .2);
            float nb = fbm(q * float2(2.2, 1.6) + float2(u.time * .012, -u.time * .008));
            float nb2 = fbm(q * float2(1.4, 2.4) - float2(u.time * .009, u.time * .006) + 3.7);
            col += float3(.20, .13, .42) * pow(nb, 2.6) * .55 + float3(.04, .22, .30) * pow(nb2, 3.0) * .45;
            float st = 1.0 + u.warp * 5.0;
            float2 rd = length(uv) > 1e-4 ? normalize(uv) : float2(1, 0);
            for (int L = 0; L < 4; L++) {
                float dp = fract(float(L) * .25 + u.depth), fade = dp * (1.0 - smoothstep(.86, 1.0, dp));
                float2 g = uv * mix(16.0, 1.2, dp) + float(L) * 41.3, id = floor(g);
                for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
                    float2 c = id + float2(x, y);
                    float r = h(c);
                    float2 d = g - c - float2(h(c + 3.1), h(c + 7.7));
                    float len = max(1e-4, length(float2(dot(d, rd) / st, dot(d, float2(-rd.y, rd.x)))));
                    float sz = fract(r * 345.67);
                    float glow = (.010 + .030 * sz * sz) / len * (1.0 - smoothstep(0.0, .55, len));
                    float tw = .75 + .25 * sin(u.time * (.6 + 1.6 * fract(r * 91.0)) + r * 40.0);
                    col += mix(float3(.78, .86, 1.0), float3(1.0, .92, .82), fract(r * 13.7)) * glow * fade * tw * (.42 + .4 * sz);
                }
            }
            float2 e = q - .5;
            return float4(col * (1.0 - dot(e, e) * .55), 1.0);
        }
        """
    }
}
