import Foundation

@main struct ExportCheck {
    static func main() throws {
        let files = FileManager.default
        let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        let source = root.appendingPathComponent("staging")
        let destination = root.appendingPathComponent("Report attachments")
        try files.createDirectory(at: source, withIntermediateDirectories: false)
        for name in ["original", "unchanged"] {
            try Data("draft".utf8).write(to: source.appendingPathComponent(name))
        }
        try files.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_000_000_000)],
                                ofItemAtPath: source.appendingPathComponent("original").path)
        let copies = try HelixExportAttachments(from: source, to: destination)
        // A watcher updates one copy in place after publication. Directory
        // metadata alone would not detect that the contents changed.
        let edited = destination.appendingPathComponent("original")
        let writer = try FileHandle(forWritingTo: edited)
        try writer.write(contentsOf: Data("final".utf8))
        try writer.close()
        let added = destination.appendingPathComponent("new")
        try Data("created".utf8).write(to: added)
        copies.rollback()
        let kept = try Data(contentsOf: edited)
        let extra = try Data(contentsOf: added)
        precondition(kept == Data("final".utf8) && extra == Data("created".utf8))
        precondition(!files.fileExists(atPath: destination.appendingPathComponent("unchanged").path))
        print("Export rollback kept edited and newly added files.")
    }
}
