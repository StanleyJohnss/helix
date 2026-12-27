import AppKit
import ImageIO
import SwiftUI

/// Screen numbers are local to a message. The archive, in contrast, indexes
/// all attachments, including folders and documents, in their original order.
private struct SentScreen: Identifiable {
    let id: Int
    let number: Int
    let file: HelixSentFile
    let run: String
    let event: Int64
    var key: String { "\(run):\(event):\(id)" }
    var title: String { "Screen \(number)" }
    var link: URL { URL(string: "helix-screen:\(id)")! }

    @MainActor func data(_ transport: Transport) async throws -> Data {
        let reply = try await transport.send("attachment.image", ["run": run, "event": event, "index": id])
        let encoded = (reply as? HelixObject)?.string("data") ?? ""
        try Task.checkCancellation()
        guard !encoded.isEmpty, let bytes = await Task.detached(operation: { Data(base64Encoded: encoded) }).value
        else { throw CocoaError(.fileReadCorruptFile) }
        return bytes
    }

    @MainActor func galleryImage(_ transport: Transport) -> HelixGalleryImage {
        var open: (@MainActor () -> Void)?
        if let path = file.path, FileManager.default.fileExists(atPath: path) {
            open = { HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path)) }
        }
        return HelixGalleryImage(title: title + " · " + file.name, openOriginal: open) {
            try await data(transport)
        }
    }
}

/// Shared by the first message, follow-ups and the expanded run history.
struct HelixSentContent: View {
    @Environment(\.helixType) private var type
    let item: HelixObject
    let transport: Transport
    let joined: Bool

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
            SentScreen(id: $1, number: $0 + 1, file: files[$1], run: item.string("run"), event: item.number("id"))
        }
        let tags = HelixScreenTags.matches(in: text, count: screens.count)
        let documents = files.indices.filter { !indices.contains($0) }
        let places = HelixSession.places(item)
        VStack(alignment: .trailing, spacing: 7) {
            if !screens.isEmpty {
                ScrollView(.horizontal) {
                    LazyHStack(spacing: 6) {
                        ForEach(screens) { screen in
                            SentThumbnail(screen: screen, transport: transport) { show(screen, in: screens) }
                        }
                    }
                }
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                .frame(maxWidth: CGFloat(screens.count) * (SentThumbnail.width + 6) - 6)
                .frame(height: SentThumbnail.height)
            }
            if !places.isEmpty || !documents.isEmpty || !text.isEmpty {
                VStack(alignment: .leading, spacing: 7) {
                    ForEach(places) { place in
                        HelixContextChip(item: place) { HelixBrowserBroker.shared.openPlace(place) }
                    }
                    ForEach(documents, id: \.self) { index in original(files[index], index: index) }
                    if !tags.isEmpty {
                        MarkdownNativeText(text: message(text, screens: screens, tags: tags), inlineActions: true)
                            .fixedSize(horizontal: false, vertical: true)
                            .environment(\.openURL, OpenURLAction { url in
                                guard let screen = screens.first(where: { $0.link == url }) else { return .discarded }
                                show(screen, in: screens)
                                return .handled
                            })
                    } else if !text.isEmpty {
                        Text(verbatim: text).font(type.body).lineSpacing(type.leading)
                            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                }
                .padding(.vertical, joined ? 7 : 9).padding(.horizontal, joined ? 12 : 14)
                .background(Color.helixBubble, in: HelixShape(joined ? 14 : 18, .continuous))
            }
        }
    }

    private func show(_ screen: SentScreen, in screens: [SentScreen]) {
        HelixImageGallery.show(screens.map { $0.galleryImage(transport) }, at: screen.number - 1)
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

/// Keep only downsampled pixels across transcript cell reuse. A changed or
/// deleted original must not affect either the thumbnail or the gallery.
private struct SentThumbnail: View {
    static let width: CGFloat = 148
    static let height: CGFloat = 104
    private static let cache: NSCache<NSString, CGImage> = {
        let cache = NSCache<NSString, CGImage>()
        cache.totalCostLimit = 16 * 1024 * 1024
        return cache
    }()
    let screen: SentScreen
    let transport: Transport
    let show: () -> Void
    @State private var thumbnail: CGImage?
    @State private var failed = false

    var body: some View {
        let shape = HelixShape(12, .continuous)
        Button(action: show) {
            ZStack {
                Color.helixTint
                if let thumbnail {
                    Image(decorative: thumbnail, scale: 1).resizable().scaledToFill()
                } else if failed {
                    Label(screen.title, systemImage: "photo.badge.exclamationmark").font(.callout)
                } else {
                    Image(systemName: "photo").foregroundStyle(Color.helixMuted)
                }
            }
            .frame(width: Self.width, height: Self.height)
            .clipShape(shape)
            .overlay(shape.strokeBorder(Color.helixLine))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .help(screen.title + " · " + screen.file.name)
        .accessibilityIdentifier("helix.sent.screen.\(screen.event).\(screen.id)")
        .accessibilityLabel("Preview " + screen.title)
        .accessibilityValue(screen.file.name)
        .accessibilityHint("Opens the saved image.")
        .task(id: screen.key) {
            let key = screen.key as NSString
            failed = false
            thumbnail = Self.cache.object(forKey: key)
            guard thumbnail == nil else { return }
            do {
                let bytes = try await screen.data(transport)
                let result = await Task.detached(priority: .utility) {
                    HelixAttachmentThumbnail.make(CGImageSourceCreateWithData(bytes as CFData, nil), pixels: 384)
                }.value
                try Task.checkCancellation()
                if let result {
                    Self.cache.setObject(result, forKey: key, cost: result.bytesPerRow * result.height)
                    thumbnail = result
                } else { failed = true }
            } catch { if !Task.isCancelled { failed = true } }
        }
    }
}
