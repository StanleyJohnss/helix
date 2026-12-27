import Foundation

/// A short-lived index of names, built off the main thread for a single search
/// session. File contents never need to be read to populate the picker.
struct HelixProjectFiles: Sendable {
    struct File: Identifiable, Sendable {
        let path: String
        let relative: String
        fileprivate let folded: String
        var id: String { path }
        var name: String { (relative as NSString).lastPathComponent }
        var parent: String { (relative as NSString).deletingLastPathComponent }
    }

    private var files: [File] = []

    @concurrent static func read(_ roots: [String]) async throws -> Self {
        let ignored: Set<String> = [".git", "node_modules", "target"]
        var result = Self()
        var known = Set<String>()
        for path in roots {
            let root = URL(fileURLWithPath: path, isDirectory: true).standardizedFileURL
            guard let iterator = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [.isDirectoryKey],
                                                                options: [.producesRelativePathURLs],
                                                                errorHandler: { _, _ in true }) else { continue }
            while let file = iterator.nextObject() as? URL {
                try Task.checkCancellation()
                // A Git worktree has a .git file in place of a .git directory.
                if ignored.contains(file.lastPathComponent), file.hasDirectoryPath || file.lastPathComponent == ".git" {
                    if file.hasDirectoryPath { iterator.skipDescendants() }
                    continue
                }
                guard !file.hasDirectoryPath else { continue }
                let path = file.path
                guard roots.count == 1 || known.insert(path).inserted else { continue }
                var relative = file.relativePath
                if roots.count > 1 { relative = root.lastPathComponent + "/" + relative }
                result.files.append(File(path: path, relative: relative, folded: fold(relative)))
            }
        }
        return result
    }

    private static func fold(_ text: String) -> String {
        text.lowercased().precomposedStringWithCanonicalMapping
    }

    /// Prefer a whole filename, then a prefix, then consecutive characters and
    /// word starts. An abbreviated path such as "src/mrs" can still find src/main.rs.
    private static func score(_ path: String, _ query: String) -> Int? {
        if path == query { return 10_000 }
        let name = path.suffix(from: path.lastIndex(of: "/").map { path.index(after: $0) } ?? path.startIndex)
        if name == query { return 9_000 }
        if name.hasPrefix(query) { return 8_000 }
        if name.contains(query) { return 7_000 }
        if path.contains(query) { return 6_000 }
        let scalars = query.unicodeScalars
        var target = scalars.startIndex
        var start = true, previous = false
        var score = 0
        for character in path.unicodeScalars {
            let hit = character == scalars[target]
            if hit {
                score += (previous ? 8 : 0) + (start ? 5 : 0)
                target = scalars.index(after: target)
                if target == scalars.endIndex { return score }
            }
            start = character == "/" || character == "." || character == "-" || character == "_"
            previous = hit
        }
        return nil
    }

    @concurrent func matches(_ text: String) async throws -> [File] {
        let query = Self.fold(text)
        guard !query.isEmpty else { return [] }
        var ranked: [(file: File, score: Int)] = []
        for file in files {
            try Task.checkCancellation()
            if let score = Self.score(file.folded, query) { ranked.append((file, score)) }
        }
        try ranked.sort { lhs, rhs in
            try Task.checkCancellation()
            if lhs.score != rhs.score { return lhs.score > rhs.score }
            let a = lhs.file.folded, b = rhs.file.folded
            if a.utf8.count != b.utf8.count { return a.utf8.count < b.utf8.count }
            return a == b ? lhs.file.path < rhs.file.path : a < b
        }
        return ranked.map(\.file)
    }
}
