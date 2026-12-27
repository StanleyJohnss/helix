import AppKit
import SwiftUI

/// Screen numbers are local to a message. The archive, in contrast, indexes
/// all attachments, including folders and documents, in their original order.
private struct SentScreen: Identifiable {
    let id: Int
    let number: Int
    let file: HelixSentFile
    var title: String { "Screen \(number)" }
    var link: URL { URL(string: "helix-screen:\(id)")! }
}

/// Shared by the first message, follow-ups and the expanded run history.
struct HelixSentContent: View {
    @Environment(\.helixType) private var type
    let item: HelixObject
    let transport: Transport
    @State private var preview: SentScreen?

    var body: some View {
        let text = item.string("text")
        let data = item.object("data")
        let files = HelixSentFile.list(data.strings("files"), paths: data.strings("paths"))
        // Older messages only stored names. Never inspect a live file to
        // infer what was sent in the past.
        let indices = data["screens"] as? [Int] ?? files.indices.filter {
            HelixDraft.Attachment.imageName(files[$0].name)
        }
        let screens = indices.filter { files.indices.contains($0) }.enumerated().map {
            SentScreen(id: $1, number: $0 + 1, file: files[$1])
        }
        let tags = HelixScreenTags.matches(in: text, count: screens.count)
        VStack(alignment: .leading, spacing: 7) {
            ForEach(HelixSession.places(item)) { place in
                HelixContextChip(item: place) { HelixBrowserBroker.shared.openPlace(place) }
            }
            ForEach(files.indices, id: \.self) { index in
                if let screen = screens.first(where: { $0.id == index }) {
                    // Old messages and images with a deleted marker still open.
                    if !tags.contains(where: { $0.number == screen.number }) { chip(screen) }
                } else {
                    original(files[index], index: index)
                }
            }
            if !tags.isEmpty {
                MarkdownNativeText(text: message(text, screens: screens, tags: tags), inlineActions: true)
                    .fixedSize(horizontal: false, vertical: true)
                    .environment(\.openURL, OpenURLAction { url in
                        guard let screen = screens.first(where: { $0.link == url }) else { return .discarded }
                        preview = screen
                        return .handled
                    })
            } else if !text.isEmpty {
                Text(verbatim: text).font(type.body).lineSpacing(type.leading)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
        }
        .sheet(item: $preview) { screen in
            SentScreenPreview(screen: screen, transport: transport, run: item.string("run"), event: item.number("id"))
        }
    }

    /// Use the chat's selectable text view, but never parse user input as Markdown.
    private func message(_ text: String, screens: [SentScreen], tags: [(range: NSRange, number: Int)]) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = type.leading
        let size = type.size
        let body = NSMutableAttributedString(string: text, attributes: [
            .font: type.native(size), .foregroundColor: NSColor(Color.helixConversation),
            .paragraphStyle: style, .helixVerbatim: true
        ])
        for (range, number) in tags {
            body.addAttributes([.link: screens[number - 1].link, .font: type.native(size, strong: true),
                                .underlineStyle: NSUnderlineStyle.single.rawValue,
                                .backgroundColor: NSColor(Color.helixMint.opacity(0.18))], range: range)
        }
        return body
    }

    private func chip(_ screen: SentScreen) -> some View {
        Button { preview = screen } label: {
            HStack(spacing: 6) {
                Image(systemName: "photo").accessibilityHidden(true)
                Text(verbatim: screen.title).fontWeight(.semibold).fixedSize()
                Text(verbatim: screen.file.name).foregroundStyle(Color.helixOutput).lineLimit(1).truncationMode(.middle)
                Image(systemName: "arrow.up.left.and.arrow.down.right").imageScale(.small).accessibilityHidden(true)
            }
            .font(type.regular(12)).foregroundStyle(Color.helixConversation)
            .padding(.vertical, 5).padding(.horizontal, 8)
            .background(Color.helixTint, in: HelixShape(8, .continuous))
        }
        .buttonStyle(.plain)
        .help("Preview \(screen.file.name)")
        .accessibilityIdentifier("helix.sent.screen.\(item.number("id")).\(screen.id)")
        .accessibilityLabel("Preview " + screen.title)
        .accessibilityValue(screen.file.name)
        .accessibilityHint("Opens the saved image.")
    }

    private func original(_ file: HelixSentFile, index: Int) -> some View {
        var folder: ObjCBool = false
        let there = file.path.map { FileManager.default.fileExists(atPath: $0, isDirectory: &folder) } == true
        return Button {
            guard let path = file.path else { return }
            if folder.boolValue { NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
            else { HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path)) }
        } label: {
            Label(file.name, systemImage: folder.boolValue ? "folder" : "paperclip")
                .font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
        }
        .buttonStyle(.plain)
        .disabled(!there)
        .help(file.path ?? file.name)
        .accessibilityIdentifier("helix.sent.original.\(item.number("id")).\(index)")
        .accessibilityLabel("Open " + file.name)
    }
}

/// Read only on click: scrolling a conversation should never load full images.
private struct SentScreenPreview: View {
    @Environment(\.dismiss) private var dismiss
    let screen: SentScreen
    let transport: Transport
    let run: String
    let event: Int64
    @State private var image: NSImage?
    @State private var failed = false
    @State private var zoomed = false

    var body: some View {
        let bounds = NSScreen.main?.visibleFrame.size ?? CGSize(width: 960, height: 700)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text(verbatim: screen.title).fontWeight(.semibold).fixedSize()
                Text(verbatim: screen.file.name).foregroundStyle(Color.helixMuted).lineLimit(1).truncationMode(.middle)
                Spacer()
                if let path = screen.file.path, FileManager.default.fileExists(atPath: path) {
                    Button("Open Original") {
                        dismiss()
                        HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path))
                    }.help(path)
                        .accessibilityIdentifier("helix.image.original")
                }
                if image != nil {
                    Button(zoomed ? "Fit" : "Zoom In") { zoomed.toggle() }
                        .accessibilityIdentifier("helix.image.zoom")
                        .accessibilityValue(zoomed ? "Zoomed in" : "Fit to window")
                }
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("helix.image.done")
            }
            .padding(14)
            ZStack {
                Color.helixCanvas
                if let image {
                    GeometryReader { area in
                        let fit = min(area.size.width / image.size.width, area.size.height / image.size.height)
                        let scale = zoomed ? max(1, fit * 2) : fit
                        ScrollView([.horizontal, .vertical]) {
                            Image(nsImage: image).resizable()
                                .accessibilityLabel(screen.title + ", " + screen.file.name)
                                .accessibilityIdentifier("helix.image.preview")
                                .frame(width: image.size.width * scale, height: image.size.height * scale)
                                .frame(minWidth: area.size.width, minHeight: area.size.height)
                                .onTapGesture(count: 2) { zoomed.toggle() }
                        }
                    }
                } else if failed {
                    ContentUnavailableView("Couldn’t open the sent image", systemImage: "photo")
                } else {
                    ProgressView().helixStatus("image.loading", "Loading saved image").controlSize(.small)
                }
            }
        }
        .frame(width: min(1100, bounds.width * 0.82), height: min(850, bounds.height * 0.8))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.dialog.image")
        .accessibilityLabel("Sent image")
        .accessibilityAddTraits(.isModal)
        .task {
            do {
                let reply = try await transport.send("attachment.image", ["run": run, "event": event, "index": screen.id])
                let encoded = (reply as? HelixObject)?.string("data") ?? ""
                let bytes = await Task.detached { Data(base64Encoded: encoded) }.value
                guard !Task.isCancelled else { return }
                if let bytes, let decoded = NSImage(data: bytes), decoded.isValid { image = decoded }
                else { failed = true }
            } catch { failed = true }
        }
    }
}
