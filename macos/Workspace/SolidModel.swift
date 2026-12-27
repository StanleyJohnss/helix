import AppKit
import SwiftUI
import UniformTypeIdentifiers
import simd

/// What the 3D viewer shows and asks the service for. It lives as long as the
/// tab, so another tab in between loses neither the view nor what is chosen.
@MainActor final class HelixSolidModel: ObservableObject, HelixDocumentViewer {
    enum Mode: String, CaseIterable, Identifiable {
        case shaded, wire, xray, section, exploded, printing, stress, physics
        var id: String { rawValue }
        var title: String {
            switch self {
            case .shaded: "Shaded"
            case .wire: "Wireframe"
            case .xray: "X-Ray"
            case .section: "Section"
            case .exploded: "Exploded"
            case .printing: "Printability"
            case .stress: "Stress Test"
            case .physics: "Physics"
            }
        }
        var icon: String {
            switch self {
            case .shaded: "cube.fill"
            case .wire: "cube"
            case .xray: "cube.transparent"
            case .section: "square.split.diagonal.2x2"
            case .exploded: "arrow.up.left.and.arrow.down.right"
            case .printing: "printer"
            case .stress: "thermometer.medium"
            case .physics: "figure.fall"
            }
        }
    }
    enum Drawer: String, CaseIterable, Identifiable {
        case parameters = "Parameters", parts = "Parts", build = "Build It"
        var id: String { rawValue }
    }
    struct Measured: Equatable {
        var a: HelixSolidHit, from: SIMD3<Float>
        var b: HelixSolidHit?, to: SIMD3<Float>?

        var delta: SIMD3<Float>? { to.map { simd_abs($0 - from) } }
        var distance: Float? { to.map { simd_length($0 - from) } }
        /// Between two parallel faces, square to them.
        var gap: Float? {
            guard let b, let to, abs(simd_dot(a.normal, b.normal)) > 0.9999 else { return nil }
            let gap = abs(simd_dot(to - from, a.normal))
            return gap > 1e-3 ? gap : nil
        }
    }
    struct Strain: Equatable {
        var name = "", peak = 0.0, safety = 0.0, deflection = 0.0, face = ""
        var warnings: [String] = []
    }

    weak var tab: HelixDocumentTab?
    private(set) var renderer: HelixSolidRenderer?
    weak var view: HelixSolidView? { didSet { if view != nil { view?.redraw() } } }

    @Published private(set) var scene = HelixSolidScene()
    @Published private(set) var ready = false
    /// Why the newest file or value could not be built. The last good shape stays.
    @Published private(set) var failure: String?
    @Published private(set) var mode = Mode.shaded
    @Published var drawer: Drawer?
    /// Values tried but not saved.
    @Published private(set) var values: [String: Double] = [:]
    @Published private(set) var chosen: HelixSolidHit?
    @Published private(set) var highlighted: String?
    @Published var measuring = false {
        didSet {
            if !measuring {
                view?.clearAim()
                measured = nil
            }
        }
    }
    @Published private(set) var measured: Measured? { didSet { view?.redraw() } }
    @Published var cut = HelixSolidLook.Cut() { didSet { relook() } }
    @Published var explode = 1.0 { didSet { unmark(); relook() } }
    @Published private(set) var hidden: Set<String> = []
    @Published private(set) var report: [String: Any]?
    @Published private(set) var checking = false
    @Published var load = 0 { didSet { if load != oldValue { (strain, note) = (nil, nil); refreshMode() } } }
    @Published var bend = true { didSet { relook() } }
    @Published private(set) var strain: Strain?
    @Published private(set) var playing = false
    @Published private(set) var motion = ""
    /// Something the strip of the mode has to say.
    @Published private(set) var note: String?
    @Published private(set) var exported: URL?

    private var meshes: [String: HelixSolidMesh] = [:]
    private var stress: HelixSolidLook.Stress?
    private var poses: [simd_float4x4]?
    private var dragging: String?
    private var wanted = false, loading: Task<Void, Never>?
    private var check: Task<Void, Never>?, strained: Task<Void, Never>?, moving: Task<Void, Never>?
    private var revision = -1, token = 0, generation = 0, checked = -1
    private var closed = false, held = false
    /// Which run of the physics is the current one.
    private var run = 0, resume = false
    /// The camera has seen the real size of the view.
    var fitted = false
    private var pending: [[String: Any]] = []
    private var pull: SIMD3<Float>?

    init(_ tab: HelixDocumentTab) { self.tab = tab }

    // MARK: Loading

    /// Follows the tab: a new revision is built, a link is shown.
    func update() {
        guard let tab, !closed else { return }
        if revision != tab.revision {
            revision = tab.revision
            values = values.filter { $0.key == dragging }
            request()
        }
        if let reveal = tab.reveal, reveal.token != token, ready {
            token = reveal.token
            go(HelixLocation(reveal.at))
        }
    }

    private func args(_ extra: [String: Any] = [:]) -> [String: Any] {
        var args = extra
        args["path"] = tab?.path
        if !values.isEmpty { args["set"] = values }
        return args
    }

    private func send(_ cmd: String, _ args: [String: Any]) async throws -> [String: Any] {
        guard let reply = try await tab?.service?.send(cmd, args) as? [String: Any] else { throw CocoaError(.coderReadCorrupt) }
        return reply
    }

    /// One request at a time: values that change meanwhile go with the next.
    private func request() {
        wanted = true
        guard loading == nil else { return }
        loading = Task { [weak self] in
            while let self, self.wanted, !self.closed {
                self.wanted = false
                await self.build()
            }
            self?.loading = nil
        }
    }

    private func build() async {
        if renderer == nil {
            let device = await HelixSolidDevice.shared.value
            guard !closed else { return }
            guard let device else {
                tab?.fail("This Mac can’t draw 3D models: Metal is not available.")
                return
            }
            renderer = HelixSolidRenderer(device)
        }
        guard let renderer else { return }
        do {
            let reply = try await send("document.solid", args())
            guard !closed else { return }
            let next = try await HelixSolidScene.load(reply, known: meshes, device: renderer.gpu.device)
            guard !closed else { return }
            failure = nil
            show(next)
        } catch {
            guard !closed, !(error is CancellationError) else { return }
            failure = error.localizedDescription
            if !ready { tab?.fail(error.localizedDescription) }
        }
    }

    private func show(_ next: HelixSolidScene) {
        let same = scene.parts.map(\.id) == next.parts.map(\.id)
        let face = chosen.flatMap { hit in scene.parts[hit.part].faces.indices.contains(hit.face) ? scene.parts[hit.part].faces[hit.face] : nil }
        generation += 1
        scene = next
        // What was said about the old shape may be wrong for this one.
        (strain, stress, note) = (nil, nil, nil)
        meshes = Dictionary(next.parts.compactMap { part in part.mesh.map { (part.file, $0) } }, uniquingKeysWith: { a, _ in a })
        if !same {
            hidden = hidden.intersection(next.parts.map(\.id))
            choose(nil)
        } else if let hit = chosen {
            // A save took the tab's selection away, and faces may be counted anew.
            choose(HelixSolidHit(part: hit.part, triangle: 0, face: face.flatMap { next.parts[hit.part].faces.firstIndex(of: $0) } ?? -1,
                                 at: hit.at, normal: hit.normal))
        }
        measured = nil
        renderer?.marks = [:]
        renderer?.scene = next
        stopMotion()
        if !ready {
            ready = true
            renderer?.camera.fit(renderer?.bounds ?? .init(), aspect: view?.aspect ?? 1.4)
            if let at = tab?.location, tab?.reveal == nil, !at.isEmpty { go(HelixLocation(at)) }
            update()
        }
        relook()
        refreshMode()
    }

    func settled() async {
        while loading != nil || check != nil || strained != nil {
            await loading?.value
            await check?.value
            await strained?.value
        }
    }

    func close() {
        closed = true
        for task in [loading, check, strained, moving] { task?.cancel() }
        view?.release()
        view = nil
        renderer = nil
        meshes = [:]
        scene = HelixSolidScene()
        (stress, measured, chosen) = (nil, nil, nil)
    }

    // MARK: Parameters

    func value(_ param: HelixSolidScene.Param) -> Double { values[param.name] ?? param.value }

    /// Shows the shape with this value. The file stays as it is.
    func attempt(_ param: HelixSolidScene.Param, _ value: Double, typed: Bool = false) {
        let value = typed ? Self.inside(value, param) : Self.rounded(value, param)
        guard values[param.name] != value else { return }
        dragging = param.name
        values[param.name] = value
        request()
    }

    /// Saves what the slider was left at, as one version.
    func save(_ param: HelixSolidScene.Param) {
        dragging = nil
        guard let value = values[param.name] else { return }
        guard value != scene.params.first(where: { $0.name == param.name })?.saved || loading != nil else {
            values[param.name] = nil
            return refreshMode()
        }
        tab?.edit([["at": "param=" + param.name, "value": value]], from: tab?.version)
    }

    static func inside(_ value: Double, _ param: HelixSolidScene.Param) -> Double {
        min(param.max ?? value, max(param.min ?? value, value))
    }

    static func rounded(_ value: Double, _ param: HelixSolidScene.Param) -> Double {
        var value = value
        if let step = param.step, step > 0 {
            let start = param.min ?? 0
            value = start + ((value - start) / step).rounded() * step
        } else if let low = param.min, let high = param.max, high > low {
            let step = pow(10, (log10(high - low) - 2.5).rounded(.down))
            value = (value / step).rounded() * step
        }
        return (inside(value, param) * 1e6).rounded() / 1e6
    }

    func commit() async {
        if let name = dragging, let param = scene.params.first(where: { $0.name == name }) { save(param) }
    }

    // MARK: Modes

    var modes: [Mode] { Mode.allCases.filter { $0 != .stress || !scene.cases.isEmpty } }

    func set(_ next: Mode) {
        guard next != mode else { return }
        if mode == .physics { stopMotion() }
        mode = next
        note = nil
        measured = nil
        if next == .section, let renderer {
            let bounds = renderer.bounds
            if !(bounds.min[cut.axis]...max(bounds.max[cut.axis], bounds.min[cut.axis])).contains(cut.at) || cut.at == 0 {
                cut.at = bounds.center[cut.axis]
            }
        }
        relook()
        refreshMode()
    }

    func section(_ axis: Int) {
        cut = HelixSolidLook.Cut(axis: axis, at: renderer?.bounds.center[axis] ?? 0, flipped: false)
    }

    /// Where a cut along the axis still meets the model.
    var reach: ClosedRange<Float> {
        guard let bounds = renderer?.bounds, !bounds.isEmpty, bounds.max[cut.axis] > bounds.min[cut.axis] else { return 0...1 }
        return bounds.min[cut.axis]...bounds.max[cut.axis]
    }

    private func relook() {
        guard let renderer else { return }
        var look = HelixSolidLook()
        look.style = mode == .wire ? .wire : mode == .xray ? .xray : .shaded
        look.cut = mode == .section ? cut : nil
        look.explode = mode == .exploded ? Float(explode) : 0
        look.printing = mode == .printing && !renderer.marks.isEmpty
        look.hidden = hidden
        look.part = chosen?.part
        look.face = chosen?.face
        if mode == .stress, var stress {
            stress.bend = bend ? stress.bend : 0
            look.stress = stress
        }
        look.poses = mode == .physics ? poses : nil
        if look != renderer.look { renderer.look = look }
        view?.redraw()
    }

    /// Asks for what the mode or the drawer shows, unless it is known already.
    func refreshMode() {
        guard ready, !closed, dragging == nil else { return }
        if mode == .printing || drawer == .build { runCheck() }
        if mode == .stress { runStress() }
        if mode == .physics, poses == nil { startMotion() }
    }

    private func runCheck() {
        guard check == nil, checked != generation else { return }
        checking = true
        check = Task { [weak self] in
            await self?.fetchCheck()
            self?.check = nil
            self?.checking = false
            // The shape may have changed meanwhile.
            if self?.note == nil { self?.refreshMode() }
        }
    }

    private func fetchCheck() async {
        let asked = generation
        do {
            let reply = try await send("document.check", args())
            guard asked == generation, !closed, let renderer else { return }
            checked = asked
            let folder = URL(fileURLWithPath: reply.string("folder"), isDirectory: true)
            var marks: [Int: MTLBuffer] = [:]
            for (part, file) in reply["marks"] as? [String: String] ?? [:] {
                guard let index = scene.index(part), let mesh = scene.parts[index].mesh, !file.contains("/"),
                      let data = try? Data(contentsOf: folder.appendingPathComponent(file)), data.count == mesh.triangles else { continue }
                marks[index] = data.withUnsafeBytes {
                    renderer.gpu.device.makeBuffer(bytes: $0.baseAddress!, length: data.count, options: .storageModeShared)
                }
            }
            renderer.marks = marks
            report = reply
            note = nil
            relook()
        } catch {
            if asked == generation, !closed { note = error.localizedDescription }
        }
    }

    private func runStress() {
        guard strained == nil, scene.cases.indices.contains(load) else { return }
        if strain != nil, stressed == generation { return }
        strained = Task { [weak self] in
            await self?.fetchStress()
            self?.strained = nil
            if self?.note == nil { self?.refreshMode() }
        }
    }
    private var stressed = -1

    private func fetchStress() async {
        let asked = generation, load = load
        do {
            let reply = try await send("document.stress", args(["case": load]))
            guard asked == generation, load == self.load, !closed, let renderer,
                  let index = scene.index(reply.string("part")) else { return }
            let folder = URL(fileURLWithPath: reply.string("folder"), isDirectory: true)
            let mesh = try HelixSolidScene.mesh(folder, reply.string("file"), renderer.gpu.device)
            let peak = reply["peak"] as? [String: Any] ?? [:]
            var next = Strain()
            next.name = scene.cases[load].name
            next.peak = HelixSolidPart.double(peak["stress"]) ?? 0
            next.face = peak.string("face")
            next.safety = HelixSolidPart.double(reply["safety"]) ?? 0
            next.deflection = HelixSolidPart.double(reply["deflection"]) ?? 0
            next.warnings = reply.strings("warnings")
            strain = next
            stressed = asked
            let bend = next.deflection > 0 ? min(1000, 0.12 * Double(renderer.radius) / next.deflection) : 0
            stress = .init(part: index, mesh: mesh, top: Float(max(next.peak, 1e-6)), bend: Float(max(bend, 1)))
            note = nil
            relook()
        } catch {
            if asked == generation, load == self.load, !closed { note = error.localizedDescription }
        }
    }

    var exaggeration: Double { Double(stress?.bend ?? 1) }

    // MARK: Physics

    private func apply(_ reply: [String: Any]) -> Bool {
        let next = (reply["poses"] as? [Any] ?? []).compactMap(HelixSolidPart.matrix)
        guard next.count == scene.parts.count else { return false }
        if next != poses { unmark() }
        poses = next
        relook()
        return reply.flag("moving")
    }

    private func startMotion(play: Bool = true) {
        guard moving == nil else {
            if play { resume = true }
            return
        }
        run += 1
        let run = run
        moving = Task { [weak self] in
            guard let self else { return }
            let suspended = await simulate(play, run: run)
            self.moving = nil
            guard !closed else { return }
            if self.run != run {
                if mode == .physics, dragging == nil { startMotion(play: resume) }
            } else if suspended {
                resumeIfVisible()
            } else {
                playing = false
            }
        }
    }

    /// A hidden tab holds the last pose without a task polling the window.
    func resumeIfVisible() {
        if playing, moving == nil, !closed, view?.canAnimate == true { startMotion() }
    }

    /// True when the view needs to resume the current simulation later.
    private func simulate(_ play: Bool, run: Int) async -> Bool {
        var current: Bool { self.run == run && mode == .physics && !closed && !Task.isCancelled }
        guard current else { return false }
        do {
            if poses == nil {
                let reply = try await send("document.motion", args(["op": "start"]))
                guard current else { return false }
                motion = Self.steadiness(reply)
                _ = apply(reply)
            }
            // Play may have been pressed while the simulation was being built.
            playing = play || resume
            resume = false
            var last = CACurrentMediaTime()
            var still = 0
            while playing, current {
                guard view?.canAnimate == true else { return true }
                let acts = pending
                pending = []
                for act in acts {
                    _ = try await send("document.motion", args(act))
                    guard current else { return false }
                }
                let now = CACurrentMediaTime()
                var step: [String: Any] = ["op": "step", "seconds": min(now - last, 0.05)]
                last = now
                if held, let pull { step["to"] = Self.numbers(pull) }
                let reply = try await send("document.motion", args(step))
                guard current else { return false }
                still = apply(reply) || held || !pending.isEmpty ? 0 : still + 1
                if still > 20 { break }
                let left = 1.0 / Double(view?.preferredFramesPerSecond ?? 60) - (CACurrentMediaTime() - now)
                if left > 0 { try await Task.sleep(for: .seconds(left)) }
            }
        } catch {
            // A stopped run ends with whatever its last request made of that.
            if current { note = error.localizedDescription }
        }
        return false
    }

    private static func numbers(_ v: SIMD3<Float>) -> [Double] { [Double(v.x), Double(v.y), Double(v.z)] }

    private static func steadiness(_ reply: [String: Any]) -> String {
        guard let steady = reply["stability"] as? [String: Any], let angle = HelixSolidPart.double(steady["angle"]),
              let margin = HelixSolidPart.double(steady["margin"]) else { return "" }
        return margin <= 0 ? "Falls over by itself" : "Tips over at " + HelixSolidFormat.number(angle, 0) + "°"
    }

    func togglePlay() { if playing { playing = false } else { startMotion() } }

    func resetMotion() {
        stopMotion()
        if mode == .physics { startMotion(play: false) }
    }

    private func stopMotion() {
        // The service holds one world per file. Cancelling the socket does
        // not stop a request already sent. Drain it before the next start.
        run += 1
        playing = false
        (held, pull, pending, resume) = (false, nil, [], false)
        if poses != nil {
            poses = nil
            unmark()
            relook()
        }
    }

    func push(_ hit: HelixSolidHit, along direction: SIMD3<Float>) {
        guard poses != nil else { return }
        pending.append(["op": "push", "part": hit.part, "at": Self.numbers(hit.at), "direction": Self.numbers(direction)])
        startMotion()
    }

    func grab(_ hit: HelixSolidHit) {
        guard poses != nil else { return }
        held = true
        pull = hit.at
        pending.append(["op": "grab", "part": hit.part, "at": Self.numbers(hit.at)])
        startMotion()
    }

    func drag(to point: SIMD3<Float>) { pull = point }

    func letGo() {
        guard held else { return }
        (held, pull) = (false, nil)
        pending.append(["op": "release"])
        startMotion()
    }

    // MARK: Choosing

    /// Marks stand where the parts were, so they go when those move.
    private func unmark() { if measured != nil { measured = nil } }

    func clicked(_ hit: HelixSolidHit?, at point: CGPoint) {
        if measuring {
            guard let hit, let renderer, let view else { return }
            let place = renderer.snap(hit, near: point, in: view.bounds.size)
            if var now = measured, now.b == nil {
                (now.b, now.to) = (hit, place)
                measured = now
            } else {
                measured = Measured(a: hit, from: place)
            }
            return
        }
        choose(hit)
    }

    func choose(_ hit: HelixSolidHit?) {
        chosen = hit
        relook()
        guard let tab else { return }
        guard let hit else {
            if tab.selection != nil { tab.selection = nil }
            return
        }
        let part = scene.parts[hit.part]
        var at = "part=" + part.id
        if part.faces.indices.contains(hit.face) { at += "&face=" + part.faces[hit.face] }
        tab.location = at
        tab.selection = HelixSelection(at: at, text: words(part, hit.face), rect: CGRect(x: 12, y: 12, width: 220, height: 96))
    }

    func choose(part id: String) {
        guard let index = scene.index(id) else { return }
        choose(HelixSolidHit(part: index, triangle: 0, face: -1, at: renderer?.box(index).center ?? .zero, normal: .zero))
    }

    private func words(_ part: HelixSolidPart, _ face: Int) -> String {
        [part.name, part.faces.indices.contains(face) ? part.faces[face] : nil, part.material, part.sizeText,
         HelixSolidFormat.mass(part.mass)].compactMap { $0 }.joined(separator: ", ")
    }

    /// What goes along with a question: the place, and a picture of what is on screen.
    func pictured() -> HelixSelection? {
        guard var selection = tab?.selection else { return nil }
        selection.image = png()
        return selection
    }

    func png(_ size: CGSize = CGSize(width: 1200, height: 900)) -> Data? {
        renderer?.picture(size).flatMap { NSBitmapImageRep(cgImage: $0).representation(using: .png, properties: [:]) }
    }

    func toggle(_ part: String) {
        if hidden.contains(part) { hidden.remove(part) } else { hidden.insert(part) }
        if let hit = chosen, hidden.contains(scene.parts[hit.part].id) { choose(nil) }
        measured = nil
        relook()
    }

    func isolate(_ part: String) {
        hidden = Set(scene.parts.map(\.id)).subtracting([part])
        measured = nil
        relook()
        fit()
    }

    func showAll() {
        hidden = []
        relook()
    }

    // MARK: Camera

    func look(_ name: String) {
        guard let renderer, let named = HelixSolidCamera.names.first(where: { $0.name == name }) else { return }
        look(named.azimuth, named.elevation, in: renderer)
    }

    func look(_ azimuth: Float, _ elevation: Float) { if let renderer { look(azimuth, elevation, in: renderer) } }

    private func look(_ azimuth: Float, _ elevation: Float, in renderer: HelixSolidRenderer) {
        var camera = renderer.camera
        (camera.azimuth, camera.elevation) = (azimuth, elevation)
        camera.fit(renderer.bounds, aspect: view?.aspect ?? 1.4)
        move(camera)
    }

    func fit(_ part: Int? = nil) {
        guard let renderer else { return }
        var camera = renderer.camera
        camera.fit(part.map(renderer.box) ?? renderer.bounds, aspect: view?.aspect ?? 1.4)
        move(camera)
    }

    private func move(_ camera: HelixSolidCamera) {
        if let view { view.fly(to: camera) } else { renderer?.camera = camera }
        turned(camera)
    }

    /// The link to this place follows the camera while nothing is chosen.
    func turned(_ camera: HelixSolidCamera) {
        guard chosen == nil else { return }
        let round = { (value: Float) in "\(Int(value.rounded()))" }
        tab?.location = "view=" + round(camera.azimuth) + "," + round(camera.elevation)
    }

    private func go(_ place: HelixLocation) {
        if let part = place.values["part"], let index = scene.index(part) {
            if hidden.contains(part) { toggle(part) }
            let face = place.values["face"].flatMap { scene.parts[index].faces.firstIndex(of: $0) } ?? -1
            choose(HelixSolidHit(part: index, triangle: 0, face: face, at: renderer?.box(index).center ?? .zero, normal: .zero))
        }
        if let param = place.values["param"], scene.params.contains(where: { $0.name == param }) {
            drawer = .parameters
            highlighted = param
        } else {
            highlighted = nil
        }
        if let view = place.values["view"] {
            let numbers = view.split(separator: ",").compactMap { Float($0) }
            if numbers.count == 2, numbers.allSatisfy(\.isFinite) { look(numbers[0].truncatingRemainder(dividingBy: 360), min(90, max(-90, numbers[1]))) } else { look(view) }
        }
    }

    // MARK: Export

    /// Asks where to put the file. A check answers instead of the panel.
    var destination: (String) async -> URL? = { name in
        let panel = NSSavePanel()
        panel.nameFieldStringValue = name
        panel.canCreateDirectories = true
        if let type = UTType(filenameExtension: (name as NSString).pathExtension) { panel.allowedContentTypes = [type] }
        return await panel.begin() == .OK ? panel.url : nil
    }

    func export(_ type: String) async {
        guard let tab else { return }
        let base = tab.url.deletingPathExtension().lastPathComponent
        guard var url = await destination(base + "." + type) else { return }
        // The panel asked about replacing the name it had, not this one.
        let renamed = url.pathExtension.lowercased() != type
        if renamed { url.appendPathExtension(type) }
        do {
            let reply = try await send("document.export", args(["to": url.path, "replace": !renamed]))
            exported = URL(fileURLWithPath: reply.string("path"))
            if let faceted = reply["note"] as? String { tab.notice = faceted }
        } catch {
            tab.notice = "Couldn’t export the model. " + error.localizedDescription
        }
    }

    // MARK: Viewer

    func find(_ query: String, step: Int) async -> (count: Int, index: Int) {
        guard !query.isEmpty else { return (0, 0) }
        let parts = scene.parts.filter { "\($0.name) \($0.id) \($0.material)".localizedCaseInsensitiveContains(query) }
        let params = scene.params.filter { "\($0.label) \($0.name)".localizedCaseInsensitiveContains(query) }
        let count = parts.count + params.count
        guard count > 0 else { return (0, 0) }
        search = query == searched ? (search + step + count) % count : 0
        searched = query
        if search < parts.count { choose(part: parts[search].id) } else {
            drawer = .parameters
            highlighted = params[search - parts.count].name
        }
        return (count, search + 1)
    }
    private var search = 0, searched = ""

    func zoom(_ step: Int) {
        guard let renderer else { return }
        if step == 0 { return fit() }
        var camera = renderer.camera
        camera.zoom(step > 0 ? 0.8 : 1.25, at: .zero, aspect: 1, limits: limits)
        move(camera)
    }

    var limits: ClosedRange<Float> {
        let radius = renderer?.radius ?? 1
        return radius * 0.02...radius * 40
    }

    func clearSelection() {
        choose(nil)
        highlighted = nil
    }
}
