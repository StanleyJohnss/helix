import CoreGraphics
import Foundation

/// A document and, optionally, a place in it. Only chat markup can hold an
/// unresolved path. The chat supplies the current checkout when the user clicks.
struct HelixDocumentAddress: Equatable {
    var path: String
    var location = ""

    init(path: String, location: String = "") {
        self.path = path
        self.location = location
    }

    init?(url: URL, roots: [String] = []) {
        guard let link = Self(link: url), let address = link.resolved(in: roots) else { return nil }
        self = address
    }

    private func resolved(in roots: [String]) -> Self? {
        if path.hasPrefix("/") { return self }
        // Linked folders come after the primary folder. A missing file still
        // opens in the primary folder, where the viewer offers Try Again.
        let paths = roots.filter { $0.hasPrefix("/") }.map { ($0 as NSString).appendingPathComponent(path) }
        guard let absolute = paths.first(where: FileManager.default.fileExists(atPath:)) ?? paths.first else { return nil }
        return Self(path: absolute, location: location)
    }

    /// Keep relative links independent of the project in the Markdown cache.
    static func markdown(_ url: URL) -> URL? { Self(link: url)?.url }

    private init?(link url: URL) {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.user == nil, parts.password == nil, parts.port == nil else { return nil }
        var path = parts.path
        switch parts.scheme?.lowercased() {
        case "helix-doc" where parts.host == nil:
            break // helix-doc:src/main.swift#line=2
        case "helix-doc", "file":
            guard parts.host == nil || parts.host == "" || parts.host?.lowercased() == "localhost",
                  path.hasPrefix("/") else { return nil }
        case nil:
            guard parts.host == nil, parts.query == nil else { return nil }
        default:
            // Foundation reads the name in `main.swift:12` as a URL scheme.
            guard let name = parts.scheme, parts.host == nil, parts.query == nil,
                  Self.knownName(name), path.range(of: #"^[0-9]+(-[0-9]+)?$"#, options: .regularExpression) != nil
            else { return nil }
            path = name + ":" + path
        }
        var location = parts.fragment ?? ""
        // Words that hold something like `%20` themselves are not decoded twice.
        if location.range(of: "%[0-9A-Fa-f]{2}", options: .regularExpression) != nil {
            location = location.replacingOccurrences(of: "%", with: "%25")
        }
        self.init(reference: path, location: location)
    }

    private init?(reference: String, location: String) {
        var path = reference, at = location
        guard !path.isEmpty, !path.hasPrefix("//"), !path.contains("\0"), !path.contains(where: \.isNewline) else { return nil }
        if path.hasPrefix("~/") { path = NSHomeDirectory() + path.dropFirst() }
        if let lines = path.range(of: #":[0-9]+(-[0-9]+)?$"#, options: .regularExpression) {
            at = "line=" + path[lines].dropFirst()
            path.removeSubrange(lines)
        } else if at.range(of: #"^L[0-9]+(-L?[0-9]+)?$"#, options: .regularExpression) != nil {
            at = "line=" + at.replacingOccurrences(of: "L", with: "")
        }
        guard !path.isEmpty, path != "/" else { return nil }
        self.init(path: path, location: at)
    }

    /// An address bar entry. A relative file must exist so a web search
    /// containing a slash is still a search.
    init?(typed entry: String, roots: [String] = []) {
        var raw = entry.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.count > 1, let quote = raw.first, "\"'".contains(quote), raw.last == quote { raw = String(raw.dropFirst().dropLast()) }
        if raw.lowercased().hasPrefix("file:") || raw.hasPrefix("helix-doc:") {
            guard let url = URL(string: raw) else { return nil }
            self.init(url: url, roots: roots)
            return
        }
        if raw.hasPrefix("~/") { raw = NSHomeDirectory() + raw.dropFirst() }
        guard !raw.isEmpty, !raw.hasPrefix("//"), raw != "/", !raw.contains("\0") else { return nil }
        let absolute = raw.hasPrefix("/")
        guard absolute || !roots.isEmpty && !raw.contains("://") else { return nil }
        // A terminal writes a dragged path with escaped spaces. A real file
        // containing a literal backslash, hash or colon wins over a location.
        let paths = absolute ? [raw] : roots.filter { $0.hasPrefix("/") }.map { ($0 as NSString).appendingPathComponent(raw) }
        for path in paths {
            var folder: ObjCBool = false
            if FileManager.default.fileExists(atPath: path, isDirectory: &folder) {
                if folder.boolValue && !absolute { continue }
                self.init(path: path)
                return
            }
            guard let address = Self(text: path.replacingOccurrences(of: "\\ ", with: " ")) else { continue }
            if absolute || FileManager.default.fileExists(atPath: address.path, isDirectory: &folder) && !folder.boolValue {
                self = address
                return
            }
        }
        return nil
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
        guard raw.hasPrefix("/") else { return nil }
        var location = ""
        // `#` may be part of a name: the longest path that is there wins.
        if let first = raw.firstIndex(of: "#") {
            let marks = [raw.endIndex] + raw.indices.filter { raw[$0] == "#" }.reversed()
            let mark = marks.first { end in
                guard let address = Self(reference: String(raw[..<end]), location: "") else { return false }
                return FileManager.default.fileExists(atPath: address.path)
            } ?? first
            if mark != raw.endIndex {
                location = String(raw[raw.index(after: mark)...])
                raw = String(raw[..<mark])
            }
        }
        self.init(reference: raw, location: location)
    }

    private static func knownName(_ name: String) -> Bool {
        HelixDocumentKind(path: "/" + name) != .other
    }

    /// Link code spans and prose only where the path is unambiguous. Plain
    /// file names in prose need a line number, unlike explicit Markdown links.
    static func reference(_ text: String, code: Bool) -> URL? {
        if text.hasPrefix("file:") || text.hasPrefix("helix-doc:") {
            return URL(string: text).flatMap(markdown)
        }
        guard !text.contains("://"), !text.hasPrefix("//"), !text.contains("\n"),
              !text.prefix(while: { $0 != "/" }).contains(where: \.isWhitespace) else { return nil }
        // A path copied from Finder may contain a literal # or percent sequence.
        // Inline code preserves the name as written, unlike a URL destination.
        let literal = code && (text.hasPrefix("/") || text.hasPrefix("~/"))
        guard let address = literal ? Self(text: text) : URL(string: text).flatMap(Self.init(link:)) else { return nil }
        let file = (address.path as NSString).lastPathComponent
        if address.path.contains("/") {
            guard !address.path.hasSuffix("/"), !address.path.hasPrefix(" "),
                  file.range(of: #"[^ .]\.[A-Za-z0-9]+$"#, options: .regularExpression) != nil || knownName(file)
            else { return nil }
        } else {
            guard code || !address.location.isEmpty, knownName(file) else { return nil }
        }
        return address.url
    }

    static func escape(_ part: String) -> String {
        part.addingPercentEncoding(withAllowedCharacters: .urlFragmentAllowed.subtracting(CharacterSet(charactersIn: "&=+()"))) ?? part
    }

    var url: URL {
        var parts = URLComponents()
        parts.scheme = "helix-doc"
        parts.host = path.hasPrefix("/") ? "" : nil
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
    case pdf, page, image, html, solid, other, embedded

    /// The grid reads windows of these files. Only the text formats have a document editor.
    static let dataEditorTypes: Set<String> = ["csv", "tsv", "jsonl", "ndjson", "log"]
    static let dataTypes = dataEditorTypes.union(["parquet", "sqlite", "sqlite3", "db"])
    static let pageTypes: Set<String> = [
        "docx", "xlsx", "xlsm", "pptx", "md", "markdown", "txt", "text", "json",
        "yaml", "yml", "toml", "xml", "ini", "cfg", "conf", "plist", "swift", "rs", "py", "js", "mjs", "cjs", "ts",
        "tsx", "jsx", "c", "h", "cpp", "hpp", "cc", "m", "mm", "java", "kt", "go", "rb", "php", "pl", "lua", "sh",
        "zsh", "bash", "sql", "css", "scss", "less", "r", "scala", "cs", "dart", "ex", "exs", "clj", "hs", "tex",
        "diff", "patch", "env", "gitignore", "lock", "vue", "svelte", "mdx", "pyw", "mts", "xhtml",
        "sass", "fish", "command", "cxx", "hh", "kts"
    ]
    static let solidTypes: Set<String> = ["hcad", "stl", "3mf", "obj", "glb", "gltf", "step", "stp"]
    static let imageTypes: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp", "svg"]

    init(path: String) {
        let file = path as NSString
        let type = file.pathExtension.lowercased()
        if type == "pdf" { self = .pdf }
        else if type == "html" || type == "htm" { self = .html }
        else if Self.imageTypes.contains(type) { self = .image }
        else if Self.solidTypes.contains(type) { self = .solid }
        else if Self.pageTypes.contains(type) || Self.dataTypes.contains(type)
                    || ["Makefile", "Dockerfile", "LICENSE", "README", ".gitignore", ".env"].contains(file.lastPathComponent) {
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
