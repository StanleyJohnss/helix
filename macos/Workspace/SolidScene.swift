import Foundation
import Metal
import simd

/// One part's `HXM1` file in a single buffer. Streams are read by offset.
final class HelixSolidMesh: @unchecked Sendable {
    static let vertexStride = 28

    let buffer: MTLBuffer
    let vertices: Int, triangles: Int, edges: Int
    let indexOffset: Int, faceOffset: Int, edgeOffset: Int
    /// Nil without a stress field.
    let extraOffset: Int?
    static let vertexOffset = 20

    init?(_ data: Data, device: MTLDevice) {
        guard data.count >= Self.vertexOffset, data.prefix(4) == Data("HXM1".utf8) else { return nil }
        let counts = data.withUnsafeBytes { raw in
            (1...4).map { Int(UInt32(littleEndian: raw.loadUnaligned(fromByteOffset: $0 * 4, as: UInt32.self))) }
        }
        (vertices, triangles, edges) = (counts[0], counts[1], counts[2])
        indexOffset = Self.vertexOffset + vertices * Self.vertexStride
        faceOffset = indexOffset + triangles * 12
        edgeOffset = faceOffset + triangles * 4
        let extras = edgeOffset + edges * 24
        extraOffset = counts[3] == 0 ? nil : extras
        guard triangles > 0, counts[3] == 0 || counts[3] == vertices, data.count == extras + counts[3] * 16,
              let buffer = data.withUnsafeBytes({ raw in
                  device.makeBuffer(bytes: raw.baseAddress!, length: data.count, options: .storageModeShared)
              }) else { return nil }
        self.buffer = buffer
    }

    private func point(_ offset: Int) -> SIMD3<Float> {
        let at = buffer.contents().advanced(by: offset)
        return SIMD3(at.loadUnaligned(as: Float.self), at.loadUnaligned(fromByteOffset: 4, as: Float.self),
                     at.loadUnaligned(fromByteOffset: 8, as: Float.self))
    }

    /// With `bend`, where the load moves them, that many times exaggerated.
    func corners(_ triangle: Int, bend: Float = 0) -> [SIMD3<Float>] {
        (0..<3).map { corner in
            let index = Int(buffer.contents().loadUnaligned(fromByteOffset: indexOffset + triangle * 12 + corner * 4, as: UInt32.self))
            let at = point(Self.vertexOffset + index * Self.vertexStride)
            guard bend != 0, let extraOffset else { return at }
            return at + point(extraOffset + index * 16 + 4) * bend
        }
    }

    func face(_ triangle: Int) -> Int {
        Int(buffer.contents().loadUnaligned(fromByteOffset: faceOffset + triangle * 4, as: UInt32.self))
    }

    func edge(_ index: Int) -> (SIMD3<Float>, SIMD3<Float>) {
        (point(edgeOffset + index * 24), point(edgeOffset + index * 24 + 12))
    }
}

struct HelixSolidBounds: Equatable {
    var min = SIMD3<Float>(repeating: .infinity)
    var max = SIMD3<Float>(repeating: -.infinity)

    var isEmpty: Bool { min.x > max.x }
    var center: SIMD3<Float> { isEmpty ? .zero : (min + max) / 2 }
    var size: SIMD3<Float> { isEmpty ? .zero : max - min }
    var radius: Float { Swift.max(simd_length(size) / 2, 0.5) }
    var corners: [SIMD3<Float>] {
        (0..<8).map { SIMD3($0 & 1 == 0 ? min.x : max.x, $0 & 2 == 0 ? min.y : max.y, $0 & 4 == 0 ? min.z : max.z) }
    }

    mutating func add(_ point: SIMD3<Float>) {
        min = simd_min(min, point)
        max = simd_max(max, point)
    }
}

struct HelixSolidPart: Identifiable {
    let id: String, name: String, file: String
    let material: String
    let color: SIMD3<Float>
    let metallic: Float, roughness: Float
    let bought: Bool
    let pose: simd_float4x4
    let explode: SIMD3<Float>
    let bounds: HelixSolidBounds
    let volume: Double, mass: Double
    let faces: [String]
    var mesh: HelixSolidMesh?

    init?(_ value: [String: Any]) {
        guard let pose = Self.matrix(value["pose"]) else { return nil }
        id = value.string("id")
        name = value.string("name").isEmpty ? id : value.string("name")
        file = value.string("file")
        material = value.string("material")
        color = Self.vector(value["color"]) ?? SIMD3(repeating: 0.7)
        metallic = Float(Self.double(value["metallic"]) ?? 0)
        roughness = Float(Self.double(value["roughness"]) ?? 0.6)
        bought = value.flag("bought")
        self.pose = pose
        explode = Self.vector(value["explode"]) ?? .zero
        var bounds = HelixSolidBounds()
        if let low = Self.vector(value["min"]), let high = Self.vector(value["max"]) {
            bounds.add(low)
            bounds.add(high)
        }
        self.bounds = bounds
        volume = Self.double(value["volume_cm3"]) ?? 0
        mass = Self.double(value["mass_g"]) ?? 0
        faces = value.strings("faces")
    }

    static func double(_ value: Any?) -> Double? { (value as? NSNumber)?.doubleValue }

    static func vector(_ value: Any?) -> SIMD3<Float>? {
        guard let list = value as? [NSNumber], list.count == 3 else { return nil }
        return SIMD3(list[0].floatValue, list[1].floatValue, list[2].floatValue)
    }

    /// Three rows of four, as the service writes a pose.
    static func matrix(_ value: Any?) -> simd_float4x4? {
        guard let rows = value as? [[NSNumber]], rows.count == 3, rows.allSatisfy({ $0.count == 4 }) else { return nil }
        let lines = rows.map { SIMD4($0[0].floatValue, $0[1].floatValue, $0[2].floatValue, $0[3].floatValue) }
        return simd_float4x4(rows: [lines[0], lines[1], lines[2], SIMD4(0, 0, 0, 1)])
    }

    var sizeText: String {
        [bounds.size.x, bounds.size.y, bounds.size.z].map(HelixSolidFormat.length).joined(separator: " × ") + " mm"
    }
}

enum HelixSolidFormat {
    static func length(_ value: Float) -> String { number(Double(value), 2) }

    static func number(_ value: Double, _ digits: Int) -> String {
        let scale = pow(10, Double(digits))
        let rounded = (value * scale).rounded() / scale
        return (rounded == 0 ? 0 : rounded).formatted(.number.precision(.fractionLength(0...digits)).grouping(.never)
            .locale(Locale(identifier: "en_US_POSIX")))
    }

    static func mass(_ grams: Double) -> String {
        grams >= 1000 ? number(grams / 1000, 2) + " kg" : number(grams, grams < 10 ? 2 : 1) + " g"
    }
}

/// Everything in one reply of `document.solid`, with its meshes loaded.
struct HelixSolidScene {
    struct Param: Identifiable, Equatable {
        let name: String, label: String, unit: String, group: String
        let value: Double
        /// The value in the file, while another one is tried.
        let saved: Double
        let formula: String?
        let min: Double?, max: Double?, step: Double?
        var id: String { name }
    }

    struct Case: Identifiable, Equatable {
        let name: String, part: String
        var id: String { name }
    }

    var title = ""
    var parts: [HelixSolidPart] = []
    var params: [Param] = []
    var cases: [Case] = []
    /// Whether joints let something move.
    var moves = false
    var milliseconds = 0.0

    func index(_ part: String) -> Int? { parts.firstIndex { $0.id == part } }

    /// Reads the files the reply names. Known meshes are used again.
    static func load(_ reply: [String: Any], known: [String: HelixSolidMesh], device: MTLDevice) async throws -> Self {
        var scene = Self()
        scene.title = reply.string("title")
        scene.moves = reply.flag("moves")
        scene.milliseconds = HelixSolidPart.double(reply["milliseconds"]) ?? 0
        scene.parts = reply.rows("parts").compactMap(HelixSolidPart.init)
        scene.cases = reply.rows("stress").map { Case(name: $0.string("name"), part: $0.string("part")) }
        scene.params = reply.rows("params").compactMap { row in
            guard let value = HelixSolidPart.double(row["value"]) else { return nil }
            let name = row.string("name"), label = row.string("label")
            return Param(name: name, label: label.isEmpty ? name : label, unit: row.string("unit"), group: row.string("group"),
                         value: value, saved: HelixSolidPart.double(row["saved"]) ?? value, formula: row["formula"] as? String, min: HelixSolidPart.double(row["min"]),
                         max: HelixSolidPart.double(row["max"]), step: HelixSolidPart.double(row["step"]))
        }
        let folder = URL(fileURLWithPath: reply.string("folder"), isDirectory: true)
        let wanted = Set(scene.parts.map(\.file)).subtracting(known.keys)
        let loaded = try await readMeshes(wanted, in: folder, device: device)
        for index in scene.parts.indices {
            let file = scene.parts[index].file
            scene.parts[index].mesh = known[file] ?? loaded[file]
        }
        return scene
    }

    /// Closing a document cancels the load, including any remaining mesh uploads.
    @concurrent private static func readMeshes(_ files: Set<String>, in folder: URL, device: MTLDevice) async throws -> [String: HelixSolidMesh] {
        var meshes: [String: HelixSolidMesh] = [:]
        for file in files {
            try Task.checkCancellation()
            meshes[file] = try mesh(folder, file, device)
        }
        return meshes
    }

    static func mesh(_ folder: URL, _ file: String, _ device: MTLDevice) throws -> HelixSolidMesh {
        guard !file.isEmpty, !file.contains("/"), file != "..",
              let mesh = HelixSolidMesh(try Data(contentsOf: folder.appendingPathComponent(file)), device: device)
        else { throw CocoaError(.fileReadCorruptFile) }
        return mesh
    }
}

/// Where the viewer stands: degrees around z from the front towards the right
/// side, and degrees above the ground. The same numbers as in `view=az,el`.
struct HelixSolidCamera: Equatable {
    var azimuth: Float = 35
    var elevation: Float = 30
    var target = SIMD3<Float>.zero
    var distance: Float = 100

    static let field: Float = 26 * .pi / 180
    static let names: [(name: String, azimuth: Float, elevation: Float)] = [
        ("iso", 35, 30), ("front", 0, 0), ("right", 90, 0), ("back", 180, 0), ("left", 270, 0), ("top", 0, 90), ("bottom", 0, -90)
    ]

    /// Right, up and towards the viewer.
    var axes: (right: SIMD3<Float>, up: SIMD3<Float>, back: SIMD3<Float>) {
        let a = azimuth * .pi / 180, e = elevation * .pi / 180
        let back = SIMD3(sin(a) * cos(e), -cos(a) * cos(e), sin(e))
        let right = SIMD3(cos(a), sin(a), 0)
        return (right, simd_cross(back, right), back)
    }

    var eye: SIMD3<Float> { target + axes.back * distance }

    var view: simd_float4x4 {
        let (right, up, back) = axes, eye = eye
        return simd_float4x4(rows: [SIMD4(right, -simd_dot(right, eye)), SIMD4(up, -simd_dot(up, eye)),
                                    SIMD4(back, -simd_dot(back, eye)), SIMD4(0, 0, 0, 1)])
    }

    /// Depth runs from 0 at `near` to 1 at `far`.
    static func projection(aspect: Float, near: Float, far: Float) -> simd_float4x4 {
        let y = 1 / tan(field / 2)
        return simd_float4x4(rows: [SIMD4(y / aspect, 0, 0, 0), SIMD4(0, y, 0, 0),
                                    SIMD4(0, 0, far / (near - far), near * far / (near - far)), SIMD4(0, 0, -1, 0)])
    }

    mutating func orbit(_ dx: Float, _ dy: Float) {
        azimuth = (azimuth - dx).truncatingRemainder(dividingBy: 360)
        elevation = min(90, max(-90, elevation + dy))
    }

    /// Fits the box into a view of this shape.
    mutating func fit(_ bounds: HelixSolidBounds, aspect: Float) {
        guard !bounds.isEmpty else { return }
        target = bounds.center
        let (right, up, back) = axes, y = tan(Self.field / 2), x = y * aspect
        var need: Float = 0
        for corner in bounds.corners {
            let at = corner - target, depth = simd_dot(at, back)
            need = max(need, depth + abs(simd_dot(at, right)) / x, depth + abs(simd_dot(at, up)) / y)
        }
        distance = max(need * 1.18, 0.5)
    }

    /// The direction from the eye through a point of the view, -1 to 1, y up.
    func ray(_ point: SIMD2<Float>, aspect: Float) -> SIMD3<Float> {
        let (right, up, back) = axes, y = tan(Self.field / 2)
        return simd_normalize(right * point.x * y * aspect + up * point.y * y - back)
    }

    /// Changes the distance while the point under the cursor stays there.
    mutating func zoom(_ factor: Float, at point: SIMD2<Float>, aspect: Float, limits: ClosedRange<Float>) {
        let next = min(limits.upperBound, max(limits.lowerBound, distance * factor))
        let (right, up, _) = axes, y = tan(Self.field / 2)
        target += (right * point.x * y * aspect + up * point.y * y) * (distance - next)
        distance = next
    }

    static func blend(_ a: Self, _ b: Self, _ t: Float) -> Self {
        var turn = (b.azimuth - a.azimuth).truncatingRemainder(dividingBy: 360)
        if turn > 180 { turn -= 360 }
        if turn < -180 { turn += 360 }
        return Self(azimuth: a.azimuth + turn * t, elevation: a.elevation + (b.elevation - a.elevation) * t,
                    target: a.target + (b.target - a.target) * t, distance: a.distance * pow(b.distance / a.distance, t))
    }
}
