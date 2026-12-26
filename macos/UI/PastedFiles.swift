import Foundation

/// The service snapshots uploads at send time. Retain clipboard files while
/// the UI can still put them back in a draft, including after an update.
@MainActor final class HelixPastedFiles {
    private let root = Transport.root.appending(path: "draft-images", directoryHint: .isDirectory)
    private let restored = Transport.root.appending(path: "draft-attachments", directoryHint: .isDirectory)
    private var owned = Set<String>()

    func restore() {
        let manager = FileManager.default
        for folder in (try? manager.contentsOfDirectory(at: restored, includingPropertiesForKeys: nil)) ?? [] {
            guard UUID(uuidString: folder.lastPathComponent) != nil,
                  folder.resolvingSymlinksInPath().path == folder.path,
                  let files = try? manager.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil),
                  files.count == 1 else { continue }
            trackRestored(files[0])
        }
        guard let entries = try? manager.contentsOfDirectory(at: root, includingPropertiesForKeys: nil) else { return }
        for directory in entries where UUID(uuidString: directory.lastPathComponent) != nil {
            let file = directory.appending(path: "Pasted image.png")
            guard directory.resolvingSymlinksInPath().path == directory.path, manager.fileExists(atPath: file.path)
            else { continue }
            owned.insert(file.path)
        }
    }

    func trackRestored(_ url: URL) {
        let folder = url.deletingLastPathComponent()
        if folder.deletingLastPathComponent().path == restored.path, UUID(uuidString: folder.lastPathComponent) != nil {
            owned.insert(url.path)
        }
    }

    func save(_ data: Data) async throws -> URL {
        let directory = root.appending(path: UUID().uuidString.lowercased(), directoryHint: .isDirectory)
        let url = directory.appending(path: "Pasted image.png")
        try await Task.detached(priority: .userInitiated) {
            let png = try HelixPasteImage.png(data)
            guard png.count <= 12 * 1024 * 1024 else { throw CocoaError(.fileReadTooLarge) }
            let manager = FileManager.default
            try manager.createDirectory(at: directory, withIntermediateDirectories: true,
                                        attributes: [.posixPermissions: 0o700])
            do {
                try png.write(to: url, options: .withoutOverwriting)
                try manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
            } catch {
                try? manager.removeItem(at: url)
                _ = rmdir(directory.path)
                throw error
            }
        }.value
        owned.insert(url.path)
        return url
    }

    func collect(keeping paths: Set<String>) {
        for path in owned.subtracting(paths) {
            let url = URL(fileURLWithPath: path)
            // Remove only our exact temporary file. Never recursively delete
            // a directory or touch a file chosen in the open panel.
            guard url.resolvingSymlinksInPath().path == path else { continue }
            if unlink(path) == 0 || errno == ENOENT {
                _ = rmdir(url.deletingLastPathComponent().path)
                owned.remove(path)
            }
        }
    }
}
