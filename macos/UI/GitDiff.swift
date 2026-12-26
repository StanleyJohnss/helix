import Foundation

/// A display index over an immutable service patch. Neither the visual row
/// number nor the line number in the file is a Git editing address.
struct HelixPatch: Sendable {
    struct Path: Sendable, Equatable {
        let name: String
        var from = ""

        var language: String {
            let file = (name as NSString).lastPathComponent.lowercased()
            let ext = (file as NSString).pathExtension
            switch ext {
            case "m", "mm", "hpp", "cc", "cxx": return "cpp"
            case "cs": return "csharp"
            case "mjs", "cjs": return "js"
            case "": return file
            default: return ext
            }
        }
    }

    enum Kind: Sendable { case meta, hunk, unchanged, removed, added }

    struct Line: Sendable {
        /// Zero-based LF offset in the complete patch, including all metadata.
        let offset: Int
        let text: String
        let kind: Kind
        let old: Int?
        let new: Int?
        let hunk: Int?
        var noNewline = false
        var emphasis: NSRange?

        var changed: Bool { kind == .removed || kind == .added }
        var prefix: String {
            switch kind {
            case .added: "+"
            case .removed: "-"
            case .unchanged: " "
            default: ""
            }
        }
    }

    /// Indices within File.lines. A hunk or a metadata line spans both columns.
    struct Row: Identifiable, Sendable {
        let left: Int?
        let right: Int?
        var id: Int { left ?? right! }
    }

    struct Hunk: Sendable {
        let header: Int
        let old: Range<Int>
        let new: Range<Int>

        init?(_ line: String, header: Int) {
            let parts = line.split(separator: " ", maxSplits: 4)
            guard parts.count >= 4, parts[0] == "@@", parts[3] == "@@",
                  let old = Self.range(parts[1], sign: "-"),
                  let new = Self.range(parts[2], sign: "+") else { return nil }
            self.header = header
            self.old = old
            self.new = new
        }

        private static func range(_ part: Substring, sign: Character) -> Range<Int>? {
            guard part.first == sign else { return nil }
            let fields = part.dropFirst().split(separator: ",", omittingEmptySubsequences: false)
            guard fields.count == 1 || fields.count == 2, let start = Int(fields[0]), start >= 0,
                  let count = fields.count == 2 ? Int(fields[1]) : 1, count >= 0, count <= Int.max - start
            else { return nil }
            return start..<(start + count)
        }
    }

    struct File: Sendable {
        let path: Path
        var lines: [Line] = []
        var hunks: [Hunk] = []
        var unified: [Row] = []
        var columns: [Row] = []
        var additions = 0
        var removals = 0
        var digits = 2

        func rows(split: Bool, folded: Bool, headers: Bool = true) -> ArraySlice<Row> {
            let rows = split ? columns : unified
            let start = headers ? 0 : hunks.first?.header ?? 0
            let visible = rows.dropFirst(start)
            guard folded else { return visible }
            return visible.filter { lines[$0.id].kind != .unchanged }[...]
        }

        /// Called once, off the main thread. Retain raw patch offsets even
        /// when two changed lines appear next to each other in the same row.
        fileprivate mutating func layout() {
            var index = 0, highest = 0
            while index < lines.count {
                let start = index
                if lines[start].changed {
                    while index < lines.count, lines[index].kind == .removed { index += 1 }
                    let middle = index
                    while index < lines.count, lines[index].kind == .added { index += 1 }
                    let before = middle - start, after = index - middle
                    removals += before
                    additions += after
                    for offset in 0..<max(before, after) {
                        let left = offset < before ? start + offset : nil
                        let right = offset < after ? middle + offset : nil
                        columns.append(Row(left: left, right: right))
                        if let left, let right {
                            let ranges = Self.changed(lines[left].text, lines[right].text)
                            lines[left].emphasis = ranges.0
                            lines[right].emphasis = ranges.1
                        }
                    }
                } else {
                    columns.append(Row(left: index, right: index))
                    index += 1
                }
                for i in start..<index {
                    highest = max(highest, lines[i].old ?? 0, lines[i].new ?? 0)
                    unified.append(Row(left: i, right: nil))
                }
            }
            digits = max(2, String(highest).count)
        }

        /// A linear common-prefix/suffix comparison also handles minified
        /// lines. Advance by whole graphemes, including compound emoji.
        private static func changed(_ a: String, _ b: String) -> (NSRange?, NSRange?) {
            var i = a.startIndex, j = b.startIndex
            while i < a.endIndex, j < b.endIndex, a[i] == b[j] {
                a.formIndex(after: &i)
                b.formIndex(after: &j)
            }
            var x = a.endIndex, y = b.endIndex
            while x > i, y > j {
                let left = a.index(before: x), right = b.index(before: y)
                if a[left] != b[right] { break }
                x = left
                y = right
            }
            return (i < x ? NSRange(i..<x, in: a) : nil, j < y ? NSRange(j..<y, in: b) : nil)
        }
    }

    let files: [File]

    /// Git's quoted file headers can contain spaces, escaped octal bytes and
    /// tabs. Use the service's ordered path list, never infer a path by splitting
    /// on whitespace. A working-copy patch has no initial 'diff --git' line.
    init(_ patch: String, paths: [Path]) throws {
        guard !patch.isEmpty else { files = []; return }
        guard let first = paths.first else { throw MismatchedFiles() }
        var result: [File] = [], file = File(path: first)
        var old = 0, new = 0
        var index = 0, start = patch.utf8.startIndex
        let bytes = patch.utf8
        while start < bytes.endIndex {
            if index.isMultiple(of: 256) { try Task.checkCancellation() }
            let end = bytes[start...].firstIndex(of: 10) ?? bytes.endIndex
            let row = bytes[start..<end]
            let value = String(decoding: row.last == 13 ? row.dropLast() : row, as: UTF8.self)
            start = end == bytes.endIndex ? end : bytes.index(after: end)
            defer { index += 1 }
            if index > 0 && value.hasPrefix("diff --git ") {
                file.layout()
                result.append(file)
                guard result.count < paths.count else { throw MismatchedFiles() }
                file = File(path: paths[result.count])
            }
            if value.hasPrefix("\\ No newline at end of file"), let last = file.lines.last, last.hunk != nil {
                file.lines[file.lines.count - 1].noNewline = true
                continue
            }
            let kind: Kind, text: String
            var before: Int?, after: Int?
            if value.hasPrefix("@@ "), let hunk = Hunk(value, header: file.lines.count) {
                kind = .hunk
                text = value
                old = hunk.old.lowerBound
                new = hunk.new.lowerBound
                file.hunks.append(hunk)
            } else if let hunk = file.hunks.last,
                      (old < hunk.old.upperBound || new < hunk.new.upperBound),
                      let mark = row.first, mark == 32 || mark == 43 || mark == 45 {
                kind = mark == 43 ? .added : mark == 45 ? .removed : .unchanged
                // A combining character may follow the ASCII prefix. Dropping
                // one Swift Character there would also lose source text.
                text = String(value.unicodeScalars.dropFirst())
                if kind != .added, old < hunk.old.upperBound { before = old; old += 1 }
                if kind != .removed, new < hunk.new.upperBound { after = new; new += 1 }
            } else {
                kind = .meta
                text = value
            }
            let hunk = kind == .meta ? nil : file.hunks.indices.last
            file.lines.append(Line(offset: index, text: text, kind: kind, old: before, new: after, hunk: hunk))
        }
        file.layout()
        result.append(file)
        guard result.count == paths.count else { throw MismatchedFiles() }
        files = result
    }

    private struct MismatchedFiles: LocalizedError {
        var errorDescription: String? { "The file list and patch don’t match. Refresh to read the changes again." }
    }
}

extension HelixPatch {
    static func read(_ patch: String, paths: [Path]) async throws -> Self {
        let task = Task.detached(priority: .userInitiated) { try Self(patch, paths: paths) }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }
}

/// Only the service constructs and applies patches. A line selection has an
/// immutable revision and contains literal LF offsets from that same patch.
enum HelixPatchEdit: Equatable {
    case hunk(Int)
    case discard(Int)
    case lines(Set<Int>)

    /// A copy leaves its source in place. Unstaging that source as well
    /// could lose a separate version kept only in the index.
    static func filePaths(_ files: [HelixObject]) -> [String] {
        files.flatMap { file in
            let path = file.string("path"), from = file.string("from")
            return file.string("status") == "renamed" && !from.isEmpty ? [path, from] : [path]
        }
    }

    func request(path: String, revision: String, staged: Bool) -> (String, [String: Any])? {
        guard !path.isEmpty, !revision.isEmpty else { return nil }
        var args: [String: Any] = ["path": path, "revision": revision]
        switch self {
        case .hunk(let number):
            args["hunk"] = number
            return (staged ? "unstage_hunk" : "stage_hunk", args)
        case .discard(let number):
            guard !staged else { return nil }
            args["hunk"] = number
            return ("discard_hunk", args)
        case .lines(let offsets):
            guard !offsets.isEmpty else { return nil }
            args["lines"] = offsets.sorted()
            return (staged ? "unstage_lines" : "stage_lines", args)
        }
    }
}
