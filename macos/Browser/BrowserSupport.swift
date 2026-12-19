import AppKit
import CoreGraphics
import Foundation

struct HelixBrowserError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

enum HelixBrowserSafety {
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
        guard let raw = request["rect"] else { return bounds }
        guard let rect = raw as? [String: NSNumber], let x = rect["x"], let y = rect["y"],
              let w = rect["width"], let h = rect["height"] else { throw HelixBrowserError("Specify a valid snapshot area.") }
        let result = CGRect(x: x.doubleValue, y: y.doubleValue, width: w.doubleValue, height: h.doubleValue)
        guard result.size.width >= 1, result.size.height >= 1, bounds.contains(result)
            else { throw HelixBrowserError("Choose an area inside this window.") }
        return result
    }

    @MainActor
    static func png(_ image: CGImage) throws -> [String: Any] {
        let bitmap = NSBitmapImageRep(cgImage: image)
        guard let data = bitmap.representation(using: .png, properties: [:]),
              data.count <= 3_000_000 else { throw HelixBrowserError("Take a snapshot of a smaller area.") }
        return ["ok": true, "mime_type": "image/png", "image_base64": data.base64EncodedString(),
                "width": image.width, "height": image.height]
    }
}
