import AppKit
import UniformTypeIdentifiers

/// Save one chat as a file. The service prepares it in its own folder. Only the
/// interface may write to the place chosen in the save panel.
@MainActor enum HelixChatExport {
    enum Format: String, CaseIterable {
        case markdown, json

        var title: String { self == .markdown ? "Markdown" : "JSON" }
        var type: UTType { self == .json ? .json : UTType(filenameExtension: "md", conformingTo: .plainText) ?? .plainText }
    }

    static func choose(_ thread: HelixObject, session: HelixSession) {
        let panel = NSSavePanel()
        let options = Options(panel)
        panel.title = "Export Chat"
        panel.message = "Messages, answers and replies. Steps, command output and thinking stay in Helix."
        panel.nameFieldStringValue = thread.string("title").replacingOccurrences(of: "/", with: "-")
            .replacingOccurrences(of: ":", with: "-")
        panel.accessoryView = options.view
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let (format, attachments) = (options.format, options.attachments)
        Task {
            do { try await save(thread.recordID, as: format, attachments: attachments, to: url, transport: session.transport) }
            catch { session.failure = error.localizedDescription }
        }
    }

    static func save(_ thread: String, as format: Format, attachments: Bool, to url: URL, transport: Transport) async throws {
        let files = FileManager.default
        let parent = url.deletingLastPathComponent()
        let name = url.deletingPathExtension().lastPathComponent
        var args: HelixObject = ["thread": thread, "name": name, "format": format.rawValue]
        // The file links to this folder, so its name must be free beforehand.
        var folder = name + " attachments", number = 2
        while files.fileExists(atPath: parent.appending(path: folder).path) {
            folder = "\(name) attachments \(number)"
            number += 1
        }
        if attachments { args["attachments"] = folder }
        guard let made = try await transport.send("chat.export", args) as? HelixObject,
              !made.string("path").isEmpty else { throw CocoaError(.coderReadCorrupt) }
        let source = URL(fileURLWithPath: made.string("path"), isDirectory: true)
        let file = source.appending(path: made.string("file"))
        let copies = (made["attachments"] as? String).map { ($0, parent.appending(path: $0)) }
        try await Task.detached {
            // Another disk makes this a copy, so keep it off the main thread.
            let files = FileManager.default
            defer { try? files.removeItem(at: source) }
            if let (name, place) = copies { try files.moveItem(at: source.appending(path: name), to: place) }
            // The panel already asked before replacing a file.
            try Data(contentsOf: file).write(to: url, options: .atomic)
        }.value
    }

    @MainActor private final class Options: NSObject {
        let view = NSStackView()
        private let panel: NSSavePanel
        private let picker = NSPopUpButton()
        private let files = NSButton(checkboxWithTitle: "Include attachments in a folder", target: nil, action: nil)
        var format: Format { Format.allCases[max(0, picker.indexOfSelectedItem)] }
        var attachments: Bool { files.state == .on }

        init(_ panel: NSSavePanel) {
            self.panel = panel
            super.init()
            picker.addItems(withTitles: Format.allCases.map(\.title))
            picker.target = self
            picker.action = #selector(changed)
            let row = NSStackView(views: [NSTextField(labelWithString: "Format:"), picker])
            view.orientation = .vertical
            view.alignment = .leading
            view.edgeInsets = NSEdgeInsets(top: 12, left: 20, bottom: 12, right: 20)
            view.addArrangedSubview(row)
            view.addArrangedSubview(files)
            // The panel takes the size of the view as it is.
            view.setFrameSize(view.fittingSize)
            changed()
        }

        @objc private func changed() { panel.allowedContentTypes = [format.type] }
    }
}
