import AppKit
import MetalKit
import SwiftUI
import simd

extension Transport: HelixDocumentService {}

private struct Failure: LocalizedError {
    let errorDescription: String?
}

@MainActor @main struct SolidCheck {
    static func require(_ value: Bool, _ message: String, line: Int = #line) throws {
        if !value { throw Failure(errorDescription: "Line \(line): \(message)") }
    }

    static func wait(_ message: String, line: Int = #line, _ done: () async -> Bool) async throws {
        for _ in 0..<400 {
            if await done() { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw Failure(errorDescription: "Line \(line): \(message)")
    }

    static func main() {
        NSApplication.shared.setActivationPolicy(.accessory)
        let transport = Transport()
        Task {
            var code: Int32 = 0
            do {
                let folder = URL(fileURLWithPath: CommandLine.arguments[1])
                try await works(transport, folder)
                try await moves(transport, folder)
                try await mends(transport, folder)
                try await opens(transport, folder)
                try await speed(transport, folder)
                if let cycles = ProcessInfo.processInfo.environment["HELIX_SOLID_CYCLES"] {
                    guard let count = Int(cycles), count > 0 else {
                        throw Failure(errorDescription: "HELIX_SOLID_CYCLES must be a positive number.")
                    }
                    try await repeatGearbox(transport, folder, count)
                }
                if !CommandLine.arguments[2].isEmpty { try await render(transport, folder, CommandLine.arguments[2]) }
                print("3D viewer checks passed")
            } catch {
                print(error.localizedDescription)
                code = 1
            }
            _ = try? await transport.send("stop", [:])
            exit(code)
        }
        NSApplication.shared.run()
    }

    @MainActor final class Stage {
        let workspace = HelixWorkspace()
        let tab: HelixDocumentTab
        let window: NSWindow
        var model: HelixSolidModel { tab.page as! HelixSolidModel }
        var view: HelixSolidView { model.view! }

        init(_ service: HelixDocumentService, _ file: URL, _ size: CGSize = CGSize(width: 900, height: 700), dark: Bool = false) async throws {
            workspace.service = service
            tab = workspace.open(HelixDocumentAddress(path: file.path))
            await tab.settled()
            try require(tab.load == .ready, "\(file.lastPathComponent): \(tab.load)")
            window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: size.width, height: size.height),
                              styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = NSHostingView(rootView: HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in })
                .background(Color.helixSidebar).environment(\.colorScheme, dark ? .dark : .light))
            window.orderBack(nil)
            let tab = tab
            try await wait("\(file.lastPathComponent): no viewer") { (tab.page as? HelixSolidModel)?.view != nil }
            await settle()
            try require(model.ready && model.failure == nil, "\(file.lastPathComponent): \(model.failure ?? "\(tab.load)")")
        }

        func settle() async {
            await tab.settled()
            await model.settled()
            try? await Task.sleep(for: .milliseconds(60))
            await model.settled()
        }

        func close() {
            window.close()
            tab.stop()
        }
    }

    /// The first point of the picture where this part is in front.
    static func spot(_ stage: Stage, _ part: String) -> (CGPoint, HelixSolidHit)? {
        let size = stage.view.bounds.size
        for y in stride(from: 40.0, to: size.height - 20, by: 17) {
            for x in stride(from: 40.0, to: size.width - 20, by: 17) {
                if let hit = stage.model.renderer?.hit(CGPoint(x: x, y: y), in: size), stage.model.scene.parts[hit.part].id == part {
                    return (CGPoint(x: x, y: y), hit)
                }
            }
        }
        return nil
    }

    static func works(_ service: HelixDocumentService, _ folder: URL) async throws {
        let file = folder.appendingPathComponent("enclosure.hcad")
        let stage = try await Stage(service, file)
        let model = stage.model, tab = stage.tab
        try require(tab.model == nil && !tab.version.isEmpty && tab.shown == tab.version,
                    "A native CAD tab retained a web page or lost the base for parameter edits")
        try require(model.scene.parts.map(\.id) == ["case", "lid"], "parts \(model.scene.parts.map(\.id))")
        try require(model.scene.parts.allSatisfy { ($0.mesh?.triangles ?? 0) > 100 }, "empty meshes")

        // A click names the part and the face under it.
        guard let (point, hit) = spot(stage, "lid") else { throw Failure(errorDescription: "The lid is not in the picture") }
        model.clicked(hit, at: point)
        try require(tab.selection?.at.hasPrefix("part=lid&face=lid") == true, "selection \(tab.selection?.at ?? "none")")
        try require(tab.selection?.text.hasPrefix("Lid, lid") == true, "words \(tab.selection?.text ?? "")")
        let picture = model.pictured()?.image
        try require(picture.flatMap { NSBitmapImageRep(data: $0) }?.pixelsWide ?? 0 >= 1200, "no picture with the question")
        let address = HelixLocation(tab.selection!.at)
        model.choose(nil)
        try require(tab.selection == nil && model.chosen == nil, "the choice stays")
        tab.go(to: tab.location.isEmpty ? "part=lid" : "part=lid&face=" + address.values["face"]!)
        try await wait("link to a face") { model.chosen?.part == 1 && model.chosen?.face == hit.face }
        tab.go(to: "view=top")
        try await wait("link to a view") { abs((model.renderer?.camera.elevation ?? 0) - 90) < 0.01 }

        // The same hit test and snapping must work without a pointer.
        func key(_ code: UInt16, _ flags: NSEvent.ModifierFlags = []) throws {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
                                              windowNumber: stage.window.windowNumber, context: nil,
                                              characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: code)
            else { throw Failure(errorDescription: "No measurement key event") }
            stage.view.keyDown(with: event)
        }
        model.measuring = true
        try key(36)
        try require(model.measured?.a != nil, "Return did not choose the first measurement point")
        for _ in 0..<5 { try key(124, .option) }
        try key(36)
        try require((model.measured?.distance ?? 0) > 0, "Option-Right did not move the second measurement point")
        try key(53)
        try require(!model.measuring && model.measured == nil, "Escape kept a measurement active")

        // Measuring across the case gives its size.
        model.choose(nil)
        tab.go(to: "view=iso")
        model.measuring = true
        let box = model.renderer!.box(0)
        model.clicked(HelixSolidHit(part: 0, triangle: 0, face: 0, at: box.min, normal: SIMD3(1, 0, 0)), at: CGPoint(x: -99, y: -99))
        model.clicked(HelixSolidHit(part: 0, triangle: 0, face: 0, at: SIMD3(box.max.x, box.min.y, box.min.z), normal: SIMD3(1, 0, 0)),
                      at: CGPoint(x: -99, y: -99))
        try require(abs((model.measured?.distance ?? 0) - (box.max.x - box.min.x)) < 0.01, "measured \(String(describing: model.measured?.distance))")
        model.measuring = false

        // A slider shows the new shape at once and writes the file once.
        guard let param = model.scene.params.first(where: { $0.formula == nil && $0.max != nil && $0.name == "wall" }) else {
            throw Failure(errorDescription: "No wall parameter")
        }
        let before = try String(contentsOf: file, encoding: .utf8), mass = model.scene.parts[0].mass
        let widest = param.max!
        for step in 1...8 { model.attempt(param, param.value + (widest - param.value) * Double(step) / 8) }
        await stage.settle()
        try require(model.scene.parts[0].mass > mass * 1.1, "the shape did not follow the slider")
        try require(try String(contentsOf: file, encoding: .utf8) == before, "a slider that is held wrote the file")
        model.save(param)
        await stage.settle()
        let after = try String(contentsOf: file, encoding: .utf8)
        try require(after != before && after.count < before.count + 8, "the value was not written in place")
        try await wait("values after saving") { model.values.isEmpty && model.scene.params.first { $0.name == "wall" }?.value == widest }

        // A slider that rests before it is let go has the tried value in its own row by then.
        let rested = { model.scene.params.first { $0.name == "wall" }! }
        for typed in [2.6, 2.4321] {
            model.choose(part: "case")
            model.attempt(rested(), typed, typed: typed == 2.4321)
            await stage.settle()
            try require(rested().value == typed && rested().saved != typed, "tried \(rested())")
            model.save(rested())
            await stage.settle()
            try await wait("a rested value is not saved") { model.values.isEmpty && rested().saved == typed }
            try require(tab.selection?.at == "part=case", "the choice after a save: \(tab.selection?.at ?? "none")")
        }
        model.choose(nil)
        model.attempt(rested(), rested().saved + 0.4)
        await stage.settle()
        let written = try String(contentsOf: file, encoding: .utf8)
        model.attempt(rested(), 2.4321, typed: true)
        await stage.settle()
        model.save(rested())
        await stage.settle()
        try require(try String(contentsOf: file, encoding: .utf8) == written && model.values.isEmpty, "a value put back was written")

        // What the file cannot build is said, and the last shape stays.
        let shown = model.scene.parts[0].file
        model.attempt(param, param.value)
        await stage.settle()
        try require(model.scene.parts[0].file != shown, "the shape did not go back")
        model.save(param)
        await stage.settle()

        model.set(.printing)
        await stage.settle()
        try require(model.note == nil && model.report != nil && !model.renderer!.marks.isEmpty, "print check: \(model.note ?? "nothing")")
        model.set(.section)
        try require(model.renderer?.look.cut != nil, "no cut")
        let cut = model.cut, size = stage.view.bounds.size
        var onCut = 0
        for y in stride(from: 60.0, to: size.height - 40, by: 23) {
            for x in stride(from: 60.0, to: size.width - 40, by: 23) {
                let point = CGPoint(x: x, y: y)
                guard let hit = model.renderer!.hit(point, in: size) else { continue }
                // Behind the plane nothing is drawn, so nothing there can be clicked or snapped to.
                let side = { (at: SIMD3<Float>) in (at[cut.axis] - cut.at) * (cut.axis == 1 ? 1 : -1) }
                let snapped = model.renderer!.snap(hit, near: point, in: size, reach: 30)
                try require(side(hit.at) > -0.01 && side(snapped) > -0.02, "a click went through the cut: \(hit) \(snapped)")
                if hit.face == -1 { onCut += 1 }
            }
        }
        try require(onCut > 0, "no click met the cut itself")
        for mode in model.modes where mode != .physics {
            model.set(mode)
            await stage.settle()
            try require(model.png(CGSize(width: 200, height: 150)) != nil, "\(mode) draws nothing")
        }
        model.set(.shaded)

        for type in ["stl", "3mf", "step", "glb"] {
            let to = folder.appendingPathComponent("made." + type)
            model.destination = { _ in to }
            await model.export(type)
            try require((try? Data(contentsOf: to).count) ?? 0 > 1000, "\(type): \(tab.notice ?? "nothing written")")
        }
        let taken = folder.appendingPathComponent("taken.stl")
        try Data("mine".utf8).write(to: taken)
        model.destination = { _ in folder.appendingPathComponent("taken") }
        await model.export("stl")
        try require(try Data(contentsOf: taken).count == 4 && tab.notice != nil, "a file nobody asked about was replaced")
        tab.go(to: "view=1e30,10")
        try await Task.sleep(for: .milliseconds(100))

        // Another tab in between keeps the camera; closing frees the drawing.
        model.renderer!.camera.distance *= 0.5
        model.renderer!.camera.target.x += 3
        let camera = model.renderer!.camera
        struct ViewerLifetime {
            weak var view: HelixSolidView?
            weak var model: HelixSolidModel?
            weak var renderer: HelixSolidRenderer?
            weak var mesh: HelixSolidMesh?
            weak var buffer: MTLBuffer?
        }
        let tracked = ViewerLifetime(
            view: stage.view, model: stage.model, renderer: stage.model.renderer,
            mesh: model.scene.parts.first?.mesh, buffer: model.scene.parts.first?.mesh?.buffer
        )
        stage.window.contentView = nil
        try await wait("the drawing outlives its place") { tracked.view == nil }
        stage.window.contentView = NSHostingView(rootView: HelixDocumentView(tab: tab, workspace: stage.workspace, openLink: { _ in }))
        try await wait("no viewer again") { tracked.model?.view != nil }
        tracked.model?.view?.draw()
        try require(tracked.model?.renderer?.camera == camera, "the camera was lost")
        stage.window.contentView = nil
        try await wait("the second drawing outlives its place") { tracked.model?.view == nil }
        stage.close()
        try require(tracked.model?.renderer == nil, "the model outlives its tab")
        try await wait("CAD renderer, mesh or Metal buffer survived close") {
            tracked.renderer == nil && tracked.mesh == nil && tracked.buffer == nil
        }
    }

    @MainActor private final class MotionProbe: HelixDocumentService {
        let service: HelixDocumentService
        var steps = 0
        var starts = 0
        var holdStart = false
        var held: CheckedContinuation<Void, Never>?

        init(_ service: HelixDocumentService) { self.service = service }

        func send(_ cmd: String, _ args: [String: Any]) async throws -> Any {
            if cmd == "document.motion", args.string("op") == "step" { steps += 1 }
            if cmd == "document.motion", args.string("op") == "start" {
                starts += 1
                if holdStart {
                    holdStart = false
                    await withCheckedContinuation { held = $0 }
                }
            }
            return try await service.send(cmd, args)
        }
    }

    static func moves(_ service: HelixDocumentService, _ folder: URL) async throws {
        let probe = MotionProbe(service)
        let stage = try await Stage(probe, folder.appendingPathComponent("phone-stand.hcad"))
        let model = stage.model
        model.set(.physics)
        try await wait("physics \(model.note ?? "")") { model.renderer?.look.poses != nil }
        try require(model.motion.contains("Tips over at"), "steadiness: \(model.motion)")
        try await wait("the stand never rests") { !model.playing }
        // A hidden canvas can still belong to a visible window. It should
        // resume the same simulation when its tab comes back.
        let settled = probe.steps
        stage.window.contentView?.isHidden = true
        model.togglePlay()
        try await wait("play did not start") { model.playing || probe.steps > settled }
        try require(probe.steps == settled && stage.view.isPaused, "the hidden stand kept moving")
        stage.window.contentView?.isHidden = false
        try await wait("physics did not resume") { probe.steps > settled && !model.playing }
        guard let (_, hit) = spot(stage, "phone") else { throw Failure(errorDescription: "The phone is not in the picture") }
        let rest = model.renderer!.look.poses![hit.part]
        model.grab(hit)
        for step in 1...20 {
            model.drag(to: hit.at + SIMD3(0, 0, Float(step) * 4))
            try await Task.sleep(for: .milliseconds(20))
        }
        let pulled = model.renderer!.look.poses![hit.part]
        try require(simd_distance(rest.columns.3, pulled.columns.3) > 1, "the hand does not pull")
        model.letGo()
        try await wait("the stand does not rest again") { !model.playing }
        // Hold the request instead of guessing when a fast Mac will process it.
        model.set(.shaded)
        probe.holdStart = true
        model.set(.physics)
        try await wait("missing start request") { probe.held != nil }
        let starts = probe.starts
        model.resetMotion()
        // Let any start that Reset queued on the main actor run first.
        await Task { @MainActor in }.value
        let overlapped = probe.starts != starts
        probe.held?.resume()
        probe.held = nil
        try require(!overlapped, "A reset overtook a pending simulation request")
        try await wait("no start after a reset") { model.renderer?.look.poses != nil || model.note != nil }
        try require(probe.starts == starts + 1 && !model.playing && model.note == nil,
                    "The reset did not install a paused simulation: \(model.note ?? "")")
        // Starting over ends the run before it, and only that one.
        for _ in 0..<3 { model.resetMotion(); model.togglePlay() }
        try await wait("physics after starting over") { model.renderer?.look.poses != nil && model.playing }
        try await Task.sleep(for: .milliseconds(200))
        try require(model.playing, "an ended run stopped the current one")
        model.set(.shaded)
        try require(model.renderer?.look.poses == nil, "the parts stay where physics left them")
        stage.close()

        let clip = try await Stage(service, folder.appendingPathComponent("headphone-clip.hcad"))
        clip.model.set(.stress)
        await clip.settle()
        let strain = clip.model.strain
        try require((strain?.safety ?? 0) > 1.5 && (strain?.peak ?? 0) > 0.5, "stress \(clip.model.note ?? "\(String(describing: strain))")")
        try require(clip.model.renderer?.look.stress != nil, "stress is not drawn")
        // Bent as it is drawn, a clicked place still lies on the ray of the click.
        let size = clip.view.bounds.size
        var seen = 0
        for y in stride(from: 60.0, to: size.height - 40, by: 31) {
            for x in stride(from: 60.0, to: size.width - 40, by: 31) {
                guard let hit = clip.model.renderer!.hit(CGPoint(x: x, y: y), in: size) else { continue }
                seen += 1
                let stress = clip.model.renderer!.look.stress!
                let corners = stress.mesh.corners(hit.triangle, bend: stress.bend)
                let box = corners.reduce(into: HelixSolidBounds()) { $0.add(clip.model.renderer!.pose(hit.part).point($1)) }
                let away = simd_length(simd_max(simd_max(box.min - hit.at, hit.at - box.max), .zero))
                try require(away < 0.3, "a click on the bent shape is \(away) mm off")
            }
        }
        try require(seen > 10, "the bent shape cannot be clicked")
        clip.close()
    }

    /// Files from elsewhere open in the same viewer.
    /// Two parts that touch, and a load that meets the lower one only when it is long enough.
    static func mends(_ service: HelixDocumentService, _ folder: URL) async throws {
        let file = folder.appendingPathComponent("touching.hcad")
        try """
        {"schema_version": 1, "params": {"long": {"value": 30, "min": 20, "max": 60}},
         "parts": [{"id": "base", "shape": {"op": "box", "size": ["long", 30, 10]}},
          {"id": "post", "at": [0, 0, 10], "shape": {"op": "cylinder", "r": 8, "h": 20}}],
         "simulation": {"stress": [{"part": "base", "fixed": [{"box": [[-31, -16, -1], [-8, 16, 11]]}],
          "loads": [{"at": {"box": [[20, -16, -1], [31, 16, 11]]}, "force": [0, 0, -20]}]}]}}
        """.write(to: file, atomically: true, encoding: .utf8)
        let stage = try await Stage(service, file)
        let model = stage.model
        model.set(.stress)
        await stage.settle()
        try require(model.note?.contains("No load touches") == true && model.strain == nil, "stress without a load: \(model.note ?? "nothing")")
        let long = { model.scene.params.first { $0.name == "long" }! }
        // Let go at once, so that the save overtakes the answer for the tried value.
        model.attempt(long(), 60)
        model.save(long())
        await stage.settle()
        try require(model.note == nil && model.strain != nil, "stress after the repair: \(model.note ?? "nothing") \(long())")

        // Seen from above, the cut of the post hides the plate it stands on.
        model.set(.section)
        model.cut.axis = 1
        model.cut.at = 0
        (model.renderer!.camera.azimuth, model.renderer!.camera.elevation) = (0, 50)
        let size = stage.view.bounds.size
        var post = 0
        for y in stride(from: 20.0, to: size.height, by: 7) {
            for x in stride(from: 20.0, to: size.width, by: 7) {
                guard let hit = model.renderer!.hit(CGPoint(x: x, y: y), in: size) else { continue }
                // Where the ray meets the plane of the cut decides what is seen.
                let eye = model.renderer!.camera.eye, ray = hit.at - eye
                let met = eye + ray * (-eye.y / ray.y)
                guard abs(met.x) < 7.9, met.z > 10.1, met.z < 29.9 else { continue }
                post += 1
                try require(hit.part == 1 && hit.face == -1 && simd_distance(hit.at, met) < 0.05, "the cut of the post at \(met) gives \(hit)")
            }
        }
        try require(post > 50, "the cut of the post was not met: \(post)")
        stage.close()
    }

    static func opens(_ service: HelixDocumentService, _ folder: URL) async throws {
        for type in ["stl", "3mf", "step", "glb"] {
            let stage = try await Stage(service, folder.appendingPathComponent("made." + type))
            try require(!stage.model.scene.parts.isEmpty && stage.model.scene.params.isEmpty, "\(type): \(stage.model.scene.parts.count) parts")
            stage.model.set(.printing)
            await stage.settle()
            try require(stage.model.report != nil, "\(type): \(stage.model.note ?? "no check")")
            stage.close()
        }
        let broken = folder.appendingPathComponent("broken.hcad")
        try Data(#"{"schema_version": 1, "parts": [{"id": "a", "shape": {"op": "blob"}}]}"#.utf8).write(to: broken)
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: broken.path))
        await tab.settled()
        let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: 500, height: 400), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        window.orderBack(nil)
        try await wait("a broken model says nothing: \(tab.load)") {
            if case .unreadable(let why) = tab.load { return why.contains("blob") }
            return false
        }
        window.close()
        tab.stop()
    }

    static func speed(_ service: HelixDocumentService, _ folder: URL) async throws {
        func line(_ name: String, _ seconds: [Double]) {
            let sorted = seconds.sorted()
            guard !sorted.isEmpty else { return print("\(name): nothing measured") }
            let at = { (share: Double) in String(format: "%.2f", sorted[min(sorted.count - 1, Int(Double(sorted.count) * share))] * 1000) }
            print("\(name): median \(at(0.5)) ms, p95 \(at(0.95)), worst \(at(1)) (\(sorted.count))")
        }
        for name in ["enclosure", "gearbox", "bolt-and-nut", "phone-stand", "headphone-clip"] {
            let stage = try await Stage(service, folder.appendingPathComponent(name + ".hcad"))
            let model = stage.model, renderer = model.renderer!
            // Whole frames at 1800 × 1400, from encoding to the end of the graphics work.
            var frames: [Double] = []
            let texture = { (format: MTLPixelFormat, samples: Int) -> MTLTexture in
                let made = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: format, width: 1800, height: 1400, mipmapped: false)
                made.usage = .renderTarget
                made.storageMode = .private
                made.sampleCount = samples
                made.textureType = samples > 1 ? .type2DMultisample : .type2D
                return renderer.gpu.device.makeTexture(descriptor: made)!
            }
            let color = texture(HelixSolidDevice.color, HelixSolidDevice.samples), depth = texture(HelixSolidDevice.depth, HelixSolidDevice.samples)
            let flat = texture(HelixSolidDevice.color, 1)
            for turn in 0..<120 {
                renderer.camera.azimuth = Float(turn) * 3
                let start = CACurrentMediaTime()
                let pass = MTLRenderPassDescriptor()
                pass.colorAttachments[0].texture = color
                pass.colorAttachments[0].resolveTexture = flat
                pass.colorAttachments[0].loadAction = .clear
                pass.colorAttachments[0].storeAction = .multisampleResolve
                pass.depthAttachment.texture = depth
                pass.depthAttachment.clearDepth = 1
                pass.stencilAttachment.texture = depth
                let buffer = renderer.gpu.queue.makeCommandBuffer()!
                renderer.draw(buffer, pass, size: CGSize(width: 1800, height: 1400), scale: 2)
                buffer.commit()
                await buffer.completed()
                try require(buffer.status == .completed, "\(name): \(buffer.error?.localizedDescription ?? "no picture")")
                frames.append(CACurrentMediaTime() - start)
            }
            line("\(name) frame", frames)
            if let param = model.scene.params.first(where: { $0.formula == nil && $0.min != nil && $0.max != nil }) {
                var waits: [Double] = []
                for step in 0..<20 {
                    let start = CACurrentMediaTime(), before = model.scene.parts.map(\.file)
                    model.attempt(param, param.min! + (param.max! - param.min!) * (0.3 + 0.4 * Double(step) / 19))
                    await model.settled()
                    // Neighbouring steps of a coarse parameter are the same value.
                    if model.scene.parts.map(\.file) != before { waits.append(CACurrentMediaTime() - start) }
                }
                line("\(name) \(param.name) to a new shape", waits)
            }
            stage.close()
        }
    }

    /// An offscreen window may never present a drawable. Finish one Metal
    /// render and readback for every assembly before tearing down the tab.
    static func repeatGearbox(_ service: HelixDocumentService, _ folder: URL, _ count: Int) async throws {
        guard let gpu = await HelixSolidDevice.shared.value else { throw Failure(errorDescription: "No Metal device") }
        let file = folder.appendingPathComponent("gearbox.hcad")
        for cycle in 1...count {
            let stage = try await Stage(service, file, dark: cycle.isMultiple(of: 2))
            let viewerReleased = { [weak view = stage.view, weak renderer = stage.model.renderer] in
                view == nil && renderer == nil
            }
            let released = stage.model.scene.parts.compactMap(\.mesh).map { mesh in
                { [weak mesh, weak buffer = mesh.buffer] in mesh == nil && buffer == nil }
            }
            let drawn = autoreleasepool {
                stage.model.renderer?.picture(CGSize(width: 800, height: 600), scale: 1) != nil
            }
            try require(!released.isEmpty && drawn, "No gearbox frame at cycle \(cycle)")
            let loaded = gpu.device.currentAllocatedSize
            stage.window.contentView = nil
            stage.close()
            try await wait("The gearbox kept Metal resources after cycle \(cycle)") {
                viewerReleased() && released.allSatisfy { $0() }
            }
            print("Gearbox \(cycle) Metal bytes loaded \(loaded), closed \(gpu.device.currentAllocatedSize)")
        }
    }

    // MARK: Pictures

    static func snapshot(_ stage: Stage, _ url: URL) async throws {
        let view = stage.window.contentView!, solid = stage.view
        // Metal leaves nothing in a cached display, so its picture goes under the overlays.
        solid.draw()
        let picture = NSImageView(frame: solid.bounds)
        if let image = stage.model.renderer?.picture(solid.bounds.size) { picture.image = NSImage(cgImage: image, size: solid.bounds.size) }
        solid.addSubview(picture, positioned: .below, relativeTo: solid.subviews.first)
        defer { picture.removeFromSuperview() }
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { throw Failure(errorDescription: "No bitmap") }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        try bitmap.representation(using: .png, properties: [:])!.write(to: url)
    }

    static func render(_ service: HelixDocumentService, _ folder: URL, _ path: String) async throws {
        let output = URL(fileURLWithPath: path)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        for dark in [false, true] {
            let shade = dark ? "dark" : "light"
            for (name, mode, drawer, part) in [
                ("enclosure", HelixSolidModel.Mode.shaded, HelixSolidModel.Drawer?.some(.parameters), "lid"),
                ("enclosure", .section, nil, nil), ("gearbox", .exploded, .parts, nil), ("gearbox", .xray, nil, nil),
                ("bolt-and-nut", .wire, nil, nil), ("bolt-and-nut", .printing, .build, nil),
                ("phone-stand", .physics, nil, nil), ("headphone-clip", .stress, nil, nil)
            ] as [(String, HelixSolidModel.Mode, HelixSolidModel.Drawer?, String?)] {
                for width in dark ? [900.0] : [900.0, 400.0] {
                    let stage = try await Stage(service, folder.appendingPathComponent(name + ".hcad"), CGSize(width: width, height: 640), dark: dark)
                    stage.model.set(mode)
                    stage.model.drawer = drawer
                    stage.model.refreshMode()
                    if let part { stage.model.choose(part: part) }
                    await stage.settle()
                    try await Task.sleep(for: .milliseconds(400))
                    stage.model.fit()
                    try await Task.sleep(for: .milliseconds(100))
                    try await snapshot(stage, output.appendingPathComponent("\(name)-\(mode.rawValue)-\(Int(width))-\(shade).png"))
                    stage.close()
                }
            }
        }
    }
}
