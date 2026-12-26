import AppKit
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import Network

struct HelixBrowserError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

extension Dictionary where Key == String, Value == Any {
    // An optional tool field can be absent or encoded as JSON null.
    func screenOption(_ key: String) -> Any? {
        guard let value = self[key], !(value is NSNull) else { return nil }
        return value
    }

    func screenPoint() throws -> CGPoint {
        guard let x = self["x"] as? NSNumber, let y = self["y"] as? NSNumber,
              CFGetTypeID(x) != CFBooleanGetTypeID(), CFGetTypeID(y) != CFBooleanGetTypeID(),
              x.doubleValue.isFinite, y.doubleValue.isFinite else {
            throw HelixBrowserError("Specify numbers for x and y.")
        }
        return CGPoint(x: x.doubleValue, y: y.doubleValue)
    }
}

// Only locally encoded bytes can go directly between JSON string quotes.
struct HelixSnapshotPayload {
    let base64: Data

    init(encoded: NSData) { base64 = encoded.base64EncodedData() }
}

enum HelixSnapshotFormat: String, Sendable {
    case png, jpeg

    init(_ request: [String: Any]) throws {
        guard let option = request.screenOption("format") else { self = .png; return }
        guard let name = option as? String, let format = Self(rawValue: name) else {
            throw HelixBrowserError("Use png or jpeg for the snapshot format.")
        }
        self = format
    }

    var options: CFDictionary {
        switch self {
        case .png:
            // Sub and Up predict horizontal and vertical runs in UI pixels.
            let filters = IMAGEIO_PNG_FILTER_SUB | IMAGEIO_PNG_FILTER_UP
            return [kCGImagePropertyPNGDictionary: [kCGImagePropertyPNGCompressionFilter: filters]] as CFDictionary
        case .jpeg:
            return [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary
        }
    }
}

/// Read several visible colors at the same instant. Capture just the bounding
/// box in view points, then map each point into the actual bitmap (including Retina).
struct HelixColorSample: Sendable {
    let rect: CGRect
    private let points: [CGPoint]

    init(_ request: [String: Any], bounds: CGRect) throws {
        guard let entries = request["points"] as? [[String: Any]], !entries.isEmpty,
              request.screenOption("rect") == nil, request.screenOption("compare") == nil else {
            throw HelixBrowserError("Pass points as an array of {x, y} pairs without rect or compare.")
        }
        var area = CGRect.null
        points = try entries.map { entry in
            let point = try entry.screenPoint()
            guard bounds.contains(point) else { throw HelixBrowserError("Choose points inside the view.") }
            area = area.union(CGRect(x: floor(point.x), y: floor(point.y), width: 1, height: 1))
            return point
        }
        rect = area.intersection(bounds)
    }

    @concurrent func colors(in image: CGImage) async throws -> [[Int]] {
        let bitmap = NSBitmapImageRep(cgImage: image)
        let sx = CGFloat(image.width) / rect.width, sy = CGFloat(image.height) / rect.height
        return try points.map { point in
            try Task.checkCancellation()
            // A fractional edge can round up to the bitmap size.
            let x = min(image.width - 1, Int((point.x - rect.minX) * sx))
            let y = min(image.height - 1, Int((point.y - rect.minY) * sy))
            guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else {
                throw HelixBrowserError("The captured color could not be read.")
            }
            return [color.redComponent, color.greenComponent, color.blueComponent].map {
                Int((min(1, max(0, $0)) * 255).rounded())
            }
        }
    }
}

/// Retain only the geometry and a digest. WebKit can return several pixels
/// per point on a Retina screen. Check both the point and pixel dimensions.
struct HelixSnapshotComparison<Source: Equatable & Sendable> {
    private let id = UUID().uuidString
    private let source: Source
    private let rect: CGRect
    private let format: HelixSnapshotFormat
    private let frame: Frame

    private struct Frame: Equatable {
        let width: Int
        let height: Int
        let format: CGBitmapInfo
        let space: CGColorSpace
        let pixels: SHA256.Digest

        @concurrent static func make(_ image: CGImage) async -> Self? {
            guard !Task.isCancelled, image.bitsPerPixel == 32, image.bitsPerComponent == 8,
                  image.decode == nil, let space = image.colorSpace, space.model == .rgb,
                  let bytes = image.dataProvider?.data, CFDataGetLength(bytes) >= image.height * image.bytesPerRow
                else { return nil }
            // ScreenCaptureKit pads both the rows and the end of an IOSurface.
            // Only visible pixels should affect this comparison.
            let width = image.width * 4
            let data = Data(referencing: bytes as NSData)
            var hash = SHA256()
            if width == image.bytesPerRow {
                hash.update(data: data.prefix(width * image.height))
            } else {
                for y in 0..<image.height {
                    let offset = y * image.bytesPerRow
                    hash.update(data: data[offset..<(offset + width)])
                }
            }
            return Self(width: image.width, height: image.height, format: image.bitmapInfo,
                        space: space, pixels: hash.finalize())
        }
    }

    /// Commit the new comparison only after rechecking the target on return.
    @MainActor static func capture(_ image: CGImage, rect: CGRect, source: Source, token: String?,
                                   previous: Self?, format: HelixSnapshotFormat, sample: HelixColorSample?,
                                   active: () -> Bool) async throws
        -> (result: [String: Any], comparison: Self?) {
        if let sample {
            let rgb = try await sample.colors(in: image)
            guard active() else { throw CancellationError() }
            return (["ok": true, "rgb": rgb], previous)
        }
        let frame = token == nil ? nil : await Frame.make(image)
        guard active() else { throw CancellationError() }
        if let frame, let previous, previous.id == token, previous.source == source,
           previous.rect == rect, previous.format == format, previous.frame == frame {
            return (["ok": true, "unchanged": true, "snapshot_id": previous.id], previous)
        }
        var result = try await HelixBrowserSafety.snapshot(image, rect: rect, format: format)
        guard let frame else { return (result, previous) }
        let comparison = Self(source: source, rect: rect, format: format, frame: frame)
        result["snapshot_id"] = comparison.id
        return (result, comparison)
    }
}

enum HelixBrowserSafety {
    // The broker's 16 MiB JSON frame also carries the operation ID, tab and result metadata.
    static let payloadBytes = 16 * 1024 * 1024 - 4096

    /// Only a submitted address-bar entry can start a Google search.
    static func destination(for entry: String) -> URL? {
        let input = entry.trimmingCharacters(in: .whitespacesAndNewlines)
        // A local path is never a web address or a search.
        guard !input.isEmpty, HelixDocumentAddress(typed: input) == nil else { return nil }
        if input.prefix(while: { !$0.isWhitespace }).contains("://") {
            return webURL(input)
        }
        // Keep malformed addresses and URLs with credentials out of search.
        let host = input.prefix { !"/?#".contains($0) }
        if !host.contains(where: \.isWhitespace),
           host.contains(".") || host.contains(":") || host.contains("@") ||
           host.lowercased() == "localhost" || (input.contains("/") && !input.contains(where: \.isWhitespace)) {
            // Development servers on this Mac rarely have a certificate. macOS
            // blocks plain HTTP for names such as app.localhost.
            if let local = webURL("http://" + input), let name = local.host?.lowercased(),
               name == "localhost" || name == "::1" || name.hasPrefix("127.") && IPv4Address(name) != nil {
                return local
            }
            return webURL("https://" + input)
        }
        var parts = URLComponents()
        parts.scheme = "https"
        parts.host = "www.google.com"
        parts.path = "/search"
        parts.queryItems = [URLQueryItem(name: "q", value: input)]
        // A literal plus in a query like C++ would otherwise decode as a space.
        parts.percentEncodedQuery = parts.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return parts.url
    }

    static func webURL(_ string: String) -> URL? {
        guard !string.isEmpty, string.utf8.count <= 8192,
              string.rangeOfCharacter(from: .controlCharacters) == nil,
              let url = URL(string: string),
              let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil,
              (1...65535).contains(url.port ?? 443) else { return nil }
        return url
    }

    static func origin(_ url: URL?) -> String? {
        guard let url, let url = webURL(url.absoluteString),
              let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased() else { return nil }
        let extra = url.port.flatMap { $0 == (scheme == "https" ? 443 : 80) ? nil : ":\($0)" }
        return "\(scheme)://\(host)" + (extra ?? "")
    }

    static func requireOrigin(_ request: [String: Any]) throws -> String {
        guard let value = request["origin"] as? String, origin(webURL(value)) == value
            else { throw HelixBrowserError("Specify the exact site origin, including https:// or http://.") }
        return value
    }

    static func unlocked() -> Bool {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return false }
        return (session["kCGSSessionOnConsoleKey"] as? Bool) == true &&
            (session["kCGSessionLoginDoneKey"] as? Bool) == true &&
            (session["CGSSessionScreenIsLocked"] as? Bool) != true &&
            (session["kCGSSessionUserIDKey"] as? NSNumber)?.uint32Value == geteuid()
    }

    static func crop(for request: [String: Any], bounds: CGRect) throws -> CGRect {
        guard let raw = request.screenOption("rect") else { return bounds }
        guard let rect = raw as? [String: NSNumber], let x = rect["x"], let y = rect["y"],
              let w = rect["width"], let h = rect["height"] else { throw HelixBrowserError("Specify a valid snapshot area.") }
        let result = CGRect(x: x.doubleValue, y: y.doubleValue, width: w.doubleValue, height: h.doubleValue)
        guard result.size.width >= 1, result.size.height >= 1, bounds.contains(result)
            else { throw HelixBrowserError("Choose an area inside this window.") }
        return result
    }

    @MainActor static func snapshot(_ image: CGImage, rect: CGRect, format: HelixSnapshotFormat) async throws -> [String: Any] {
        let (width, height, payload) = try await encode(image, format: format)
        return ["ok": true, "mime_type": "image/\(format.rawValue)", "image_base64": payload,
                "width": width, "height": height,
                "scale_x": CGFloat(width) / rect.width, "scale_y": CGFloat(height) / rect.height,
                "rect": ["x": rect.minX, "y": rect.minY, "width": rect.width, "height": rect.height]]
    }

    // Run ImageIO off the main actor while inheriting cancellation from the broker.
    @concurrent private static func encode(_ original: CGImage, format: HelixSnapshotFormat) async throws
        -> (Int, Int, HelixSnapshotPayload) {
        // Transport sends base64 without escaping slashes.
        let available = payloadBytes / 4 * 3
        let failure = HelixBrowserError("The snapshot couldn’t be encoded. Try a smaller area.")
        let type = "public.\(format.rawValue)" as CFString
        let options = format.options
        var image = original
        while true {
            try Task.checkCancellation()
            // Release the writer and oversized image before allocating the resize buffer.
            let (size, payload) = try autoreleasepool { () throws -> (Int, HelixSnapshotPayload?) in
                let data = NSMutableData()
                guard let writer = CGImageDestinationCreateWithData(data, type, 1, nil) else { throw failure }
                CGImageDestinationAddImage(writer, image, options)
                guard CGImageDestinationFinalize(writer) else { throw failure }
                try Task.checkCancellation()
                return (data.length, data.length <= available ? HelixSnapshotPayload(encoded: data) : nil)
            }
            if let payload { return (image.width, image.height, payload) }
            let scale = sqrt(Double(available) / Double(size)) * 0.95
            let width = max(1, Int(Double(image.width) * scale))
            let height = max(1, Int(Double(image.height) * scale))
            guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
                else { throw failure }
            context.interpolationQuality = .high
            context.draw(original, in: CGRect(x: 0, y: 0, width: width, height: height))
            guard let resized = context.makeImage() else { throw failure }
            image = resized
        }
    }
}
