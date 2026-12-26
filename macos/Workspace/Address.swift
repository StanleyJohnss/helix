import CoreGraphics
import Foundation

/// `helix-doc:///absolute/path#location`, a `file://` URL or an absolute path.
struct HelixDocumentAddress: Equatable {
    var path: String
    var location = ""

    init(path: String, location: String = "") {
        self.path = path
        self.location = location
    }

    init?(url: URL) {
        switch url.scheme?.lowercased() {
        case "helix-doc", "file":
            guard url.host == nil || url.host == "" || url.host == "localhost", url.path.hasPrefix("/") else { return nil }
            var location = url.fragment(percentEncoded: false) ?? ""
            // Words that hold something like `%20` themselves are not decoded twice.
            if location.range(of: "%[0-9A-Fa-f]{2}", options: .regularExpression) != nil {
                location = location.replacingOccurrences(of: "%", with: "%25")
            }
            self.init(path: url.path, location: location)
        case nil:
            let raw = url.absoluteString.removingPercentEncoding ?? url.absoluteString
            guard raw.hasPrefix("/"), !raw.hasPrefix("//") else { return nil }
            self.init(text: raw)
        default:
            return nil
        }
    }

    /// What was submitted in the address bar, when it names a local file.
    /// Never used for anything a page or a link supplies.
    init?(typed entry: String) {
        var raw = entry.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.count > 1, let quote = raw.first, "\"'".contains(quote), raw.last == quote { raw = String(raw.dropFirst().dropLast()) }
        if raw.lowercased().hasPrefix("file:") {
            var rest = raw.dropFirst(5)
            if rest.hasPrefix("//") {
                rest = rest.dropFirst(2)
                if rest.lowercased().hasPrefix("localhost/") { rest = rest.dropFirst(9) }
            }
            guard rest.hasPrefix("/") else { return nil }
            let mark = rest.firstIndex(of: "#")
            let path = String(rest[..<(mark ?? rest.endIndex)])
            let place = mark.map { String(rest[rest.index(after: $0)...]) } ?? ""
            self.init(path: path.removingPercentEncoding ?? path, location: place.removingPercentEncoding ?? place)
            return
        }
        if raw.hasPrefix("~/") { raw = NSHomeDirectory() + raw.dropFirst() }
        guard raw.hasPrefix("/"), !raw.hasPrefix("//"), raw.count > 1 else { return nil }
        let exists = FileManager.default.fileExists(atPath:)
        // A terminal writes a dragged path with escaped spaces.
        if !exists(raw) { raw = raw.replacingOccurrences(of: "\\ ", with: " ") }
        // `#` may be part of the name, so a file that is there wins over a place.
        if exists(raw) { self.init(path: raw); return }
        if let mark = raw.lastIndex(of: "#"), exists(String(raw[..<mark])) {
            self.init(path: String(raw[..<mark]), location: String(raw[raw.index(after: mark)...]))
            return
        }
        self.init(text: raw)
    }

    /// A path as answers write it: `/a/b.swift:12`, `/a/b.pdf#page=3`.
    init?(text: String) {
        var raw = text
        if raw.hasPrefix("helix-doc:") || raw.hasPrefix("file:") {
            guard let url = URL(string: raw) else { return nil }
            self.init(url: url)
            return
        }
        if raw.hasPrefix("~/") { raw = NSHomeDirectory() + raw.dropFirst() }
        guard raw.hasPrefix("/"), !raw.contains("\n") else { return nil }
        var location = ""
        // `#` may be part of a name: the longest path that is there wins.
        let marks = [raw.endIndex] + raw.indices.filter { raw[$0] == "#" }.reversed()
        let plain = { (end: String.Index) in
            raw[..<end].replacingOccurrences(of: #":\d+(-\d+)?$"#, with: "", options: .regularExpression)
        }
        if let mark = marks.first(where: { FileManager.default.fileExists(atPath: plain($0)) }) ?? raw.firstIndex(of: "#"),
           mark != raw.endIndex {
            location = String(raw[raw.index(after: mark)...])
            raw = String(raw[..<mark])
        }
        if let lines = raw.range(of: #":\d+(-\d+)?$"#, options: .regularExpression) {
            location = "line=" + raw[lines].dropFirst()
            raw = String(raw[..<lines.lowerBound])
        }
        guard raw.count > 1 else { return nil }
        self.init(path: raw, location: location)
    }

    /// Inline code is linked only when it names a file unambiguously.
    static func inCode(_ text: String) -> HelixDocumentAddress? {
        guard text.range(of: #"^(~|/[^/\n]+)/([^\n]*/)?[^/\n]*[^/\n .]\.[A-Za-z0-9]{1,8}(:\d+(-\d+)?)?$"#,
                         options: .regularExpression) != nil else { return nil }
        return HelixDocumentAddress(text: text)
    }

    static func escape(_ part: String) -> String {
        part.addingPercentEncoding(withAllowedCharacters: .urlFragmentAllowed.subtracting(CharacterSet(charactersIn: "&=+()"))) ?? part
    }

    var url: URL {
        var parts = URLComponents()
        parts.scheme = "helix-doc"
        parts.host = ""
        parts.path = path
        if !location.isEmpty { parts.percentEncodedFragment = HelixLocation(location).encoded ?? Self.escape(location) }
        return parts.url ?? URL(fileURLWithPath: path)
    }
}

/// The parts of a location string, plain or percent-encoded as the service
/// writes them. Quoted text comes last and may hold anything.
struct HelixLocation: Equatable {
    var values: [String: String] = [:]

    private static let keys = ["page", "rect", "header", "footer", "note", "p", "cell", "cells", "slide", "shape", "line", "text",
                               "part", "face", "param", "view"]

    init(_ string: String) {
        var rest = Substring(string)
        if rest.hasPrefix("text=") {
            values["text"] = Self.decode(rest.dropFirst(5))
            return
        }
        if let quote = rest.range(of: "&text=") {
            values["text"] = Self.decode(rest[quote.upperBound...])
            rest = rest[..<quote.lowerBound]
        }
        var last: String?
        for part in rest.split(separator: "&", omittingEmptySubsequences: false) {
            if let equals = part.firstIndex(of: "="), Self.keys.contains(String(part[..<equals])) {
                let key = String(part[..<equals])
                values[key] = String(part[part.index(after: equals)...])
                last = key
            } else if let last {
                // A sheet name may hold an ampersand.
                values[last, default: ""] += "&" + part
            }
        }
        for (key, value) in values where key != "text" { values[key] = Self.decode(value[...]) }
    }

    /// A lone percent sign means the text was not encoded.
    private static func decode(_ value: Substring) -> String { value.removingPercentEncoding ?? String(value) }

    /// For a link, where the service splits the parts at `&`.
    var encoded: String? {
        let parts = Self.keys.compactMap { key in values[key].map { key + "=" + HelixDocumentAddress.escape($0) } }
        return parts.isEmpty ? nil : parts.joined(separator: "&")
    }

    var text: String? { values["text"].flatMap { $0.isEmpty ? nil : $0 } }
    var page: Int? { values["page"].flatMap(Int.init).flatMap { $0 > 0 ? $0 : nil } }
    var slide: Int? { values["slide"].flatMap(Int.init) }
    var rect: CGRect? {
        guard let parts = values["rect"]?.split(separator: ",").map({ Double($0) }), parts.count == 4,
              let x = parts[0], let y = parts[1], let w = parts[2], let h = parts[3],
              x >= 0, y >= 0, w > 0, h > 0, x < 1, y < 1 else { return nil }
        return CGRect(x: x, y: y, width: min(w, 1 - x), height: min(h, 1 - y))
    }
    var lines: ClosedRange<Int>? {
        guard let parts = values["line"]?.split(separator: "-").compactMap({ Int($0) }),
              let first = parts.first, first > 0, parts.count <= 2 else { return nil }
        return first...max(first, parts.last ?? first)
    }

    static func rect(_ rect: CGRect) -> String {
        "rect=" + [rect.minX, rect.minY, rect.width, rect.height]
            .map { String(format: "%g", ($0 * 10000).rounded() / 10000) }.joined(separator: ",")
    }

    /// A short name of the place for chips and toolbars.
    var label: String {
        if let page { return "Page \(page)" }
        if let slide { return "Slide \(slide)" }
        if let cells = values["cells"] { return cells.replacingOccurrences(of: "!", with: " · ") }
        if values["header"] != nil { return "Header" }
        if values["footer"] != nil { return "Footer" }
        if let note = values["note"] { return "Note \(note)" }
        if let p = values["p"] { return "¶ \(p)" }
        if let line = values["line"] { return line.contains("-") ? "Lines \(line)" : "Line \(line)" }
        if let part = values["part"] { return values["face"].map { part + " · " + $0 } ?? part }
        if let param = values["param"] { return param }
        if let view = values["view"] { return view.contains(",") ? "View" : view.capitalized + " view" }
        if values["rect"] != nil { return "Area" }
        return ""
    }
}

/// PDF pages measure from the bottom left of the unrotated box. Locations are
/// fractions of the page as displayed, from the top left.
enum HelixPageMath {
    static func fractions(_ rect: CGRect, box: CGRect, rotation: Int) -> CGRect {
        guard box.width > 0, box.height > 0 else { return .zero }
        let u = (rect.minX - box.minX) / box.width, v = (rect.minY - box.minY) / box.height
        let w = rect.width / box.width, h = rect.height / box.height
        let result: CGRect
        switch ((rotation % 360) + 360) % 360 {
        case 90: result = CGRect(x: v, y: u, width: h, height: w)
        case 180: result = CGRect(x: 1 - u - w, y: v, width: w, height: h)
        case 270: result = CGRect(x: 1 - v - h, y: 1 - u - w, width: h, height: w)
        default: result = CGRect(x: u, y: 1 - v - h, width: w, height: h)
        }
        return result.intersection(CGRect(x: 0, y: 0, width: 1, height: 1))
    }

    static func page(_ fractions: CGRect, box: CGRect, rotation: Int) -> CGRect {
        let x = fractions.minX, y = fractions.minY, w = fractions.width, h = fractions.height
        let unit: CGRect
        switch ((rotation % 360) + 360) % 360 {
        case 90: unit = CGRect(x: y, y: x, width: h, height: w)
        case 180: unit = CGRect(x: 1 - x - w, y: y, width: w, height: h)
        case 270: unit = CGRect(x: 1 - y - h, y: 1 - x - w, width: h, height: w)
        default: unit = CGRect(x: x, y: 1 - y - h, width: w, height: h)
        }
        return CGRect(x: box.minX + unit.minX * box.width, y: box.minY + unit.minY * box.height,
                      width: unit.width * box.width, height: unit.height * box.height)
    }
}

/// Which viewer draws a file.
enum HelixDocumentKind: String {
    case pdf, page, image, html, solid, other, artifact

    /// The grid reads windows of these files. Only the text formats have a document editor.
    static let dataEditorTypes: Set<String> = ["csv", "tsv", "jsonl", "ndjson", "log"]
    static let dataTypes = dataEditorTypes.union(["parquet", "sqlite", "sqlite3", "db"])
    static let pageTypes: Set<String> = [
        "docx", "xlsx", "xlsm", "pptx", "md", "markdown", "txt", "text", "json",
        "yaml", "yml", "toml", "xml", "ini", "cfg", "conf", "plist", "swift", "rs", "py", "js", "mjs", "cjs", "ts",
        "tsx", "jsx", "c", "h", "cpp", "hpp", "cc", "m", "mm", "java", "kt", "go", "rb", "php", "pl", "lua", "sh",
        "zsh", "bash", "sql", "css", "scss", "less", "r", "scala", "cs", "dart", "ex", "exs", "clj", "hs", "tex",
        "diff", "patch", "env", "gitignore", "lock", "vue", "svelte"
    ]
    static let solidTypes: Set<String> = ["hcad", "stl", "3mf", "obj", "glb", "gltf", "step", "stp"]
    static let imageTypes: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp", "svg"]

    init(path: String) {
        let url = URL(fileURLWithPath: path)
        let type = url.pathExtension.lowercased()
        if type == "pdf" { self = .pdf }
        else if type == "html" || type == "htm" { self = .html }
        else if Self.imageTypes.contains(type) { self = .image }
        else if Self.solidTypes.contains(type) { self = .solid }
        else if Self.pageTypes.contains(type) || Self.dataTypes.contains(type)
                    || ["Makefile", "Dockerfile", "LICENSE", "README", ".gitignore", ".env"].contains(url.lastPathComponent) {
            self = .page
        } else { self = .other }
    }

    static func icon(_ path: String) -> String {
        switch URL(fileURLWithPath: path).pathExtension.lowercased() {
        case "pdf": return "doc.richtext"
        case "xlsx", "xlsm": return "tablecells"
        case let type where dataTypes.contains(type): return "tablecells"
        case "pptx": return "play.rectangle"
        case "docx": return "doc.text"
        case "html", "htm": return "globe"
        case "md", "markdown", "txt": return "text.alignleft"
        case let type where imageTypes.contains(type): return "photo"
        case let type where solidTypes.contains(type): return "cube"
        case let type where pageTypes.contains(type): return "chevron.left.forwardslash.chevron.right"
        default: return "doc"
        }
    }
}
