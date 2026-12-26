import Darwin
import Foundation

/// Attachment copies published before their Markdown or JSON file. Only
/// untouched copies may be removed if publishing that file fails.
struct HelixExportAttachments {
    private let source, destination: URL
    private let folder: stat
    private let items: [(name: String, attributes: stat)]

    init(from source: URL, to destination: URL) throws {
        let files = FileManager.default
        // Record identities on the destination volume before exposing the
        // folder. A cross-volume move changes both file and device numbers.
        let scratch = try files.url(for: .itemReplacementDirectory, in: .userDomainMask,
                                    appropriateFor: destination, create: true)
        defer { try? files.removeItem(at: scratch) }
        let staged = scratch.appendingPathComponent("Attachments", isDirectory: true)
        // Keep the service copies for an exact comparison on failure, even
        // on a volume whose timestamps can miss a same-size edit.
        try files.copyItem(at: source, to: staged)
        self.source = source
        self.destination = destination
        folder = try Self.attributes(staged)
        items = try files.contentsOfDirectory(atPath: staged.path).map { name in
            try Task.checkCancellation()
            return (name, try Self.attributes(staged.appendingPathComponent(name)))
        }
        try Task.checkCancellation()
        try files.moveItem(at: staged, to: destination)
    }

    private static func attributes(_ url: URL) throws -> stat {
        var attributes = stat()
        guard lstat(url.path, &attributes) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        return attributes
    }

    func rollback() {
        guard let current = try? Self.attributes(destination),
              current.st_dev == folder.st_dev, current.st_ino == folder.st_ino else { return }
        for (name, saved) in items {
            let file = destination.appendingPathComponent(name)
            guard FileManager.default.contentsEqual(atPath: source.appendingPathComponent(name).path, andPath: file.path),
                  let now = try? Self.attributes(file), now.st_dev == saved.st_dev, now.st_ino == saved.st_ino,
                  now.st_size == saved.st_size, now.st_mtimespec.tv_sec == saved.st_mtimespec.tv_sec,
                  now.st_mtimespec.tv_nsec == saved.st_mtimespec.tv_nsec,
                  now.st_ctimespec.tv_sec == saved.st_ctimespec.tv_sec,
                  now.st_ctimespec.tv_nsec == saved.st_ctimespec.tv_nsec else { continue }
            unlink(file.path)
        }
        // A changed file, a new file or a subfolder keeps the directory alive.
        rmdir(destination.path)
    }
}
