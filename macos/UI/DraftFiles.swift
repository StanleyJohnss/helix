import AppKit
import ImageIO
import SwiftUI

/// The files of an unsent message, in one row.
struct HelixDraftFiles: View {
    @ObservedObject var draft: HelixDraft
    let remove: (String) -> Void

    var body: some View {
        let screens = draft.screens
        ScrollView(.horizontal, showsIndicators: false) {
            LazyHStack(spacing: 7) {
                ForEach(draft.attachments) { item in
                    if let path = item.path {
                        let number = screens.firstIndex { $0.id == item.id }.map { $0 + 1 }
                        HelixDraftAttachment(id: item.id, path: path, number: number, preview: {
                            preview(item.id, in: screens)
                        }, remove: { remove(path) })
                    }
                }
                if draft.pendingPaste > 0 {
                    ProgressView().controlSize(.small).accessibilityLabel("Attaching image")
                        .accessibilityIdentifier("helix.attachment.progress")
                }
            }
            .padding(.horizontal, 4)
        }
        .frame(height: screens.isEmpty ? 28 : 40)
    }

    private func preview(_ id: UUID, in screens: [HelixDraft.Attachment]) {
        // An unfinished paste reserves a screen number but has no page yet.
        var images: [HelixGalleryImage] = []
        var index: Int?
        for (offset, screen) in screens.enumerated() {
            guard let path = screen.path else { continue }
            if screen.id == id { index = images.count }
            let url = URL(filePath: path, directoryHint: .notDirectory)
            images.append(HelixGalleryImage(url: url, title: "Screen \(offset + 1) · " + url.lastPathComponent))
        }
        if let index { HelixImageGallery.show(images, at: index) }
    }
}

private struct HelixDraftAttachment: View {
    let id: UUID
    let path: String
    let number: Int?
    let preview: () -> Void
    let remove: () -> Void
    @State private var thumbnail: CGImage?
    @State private var folder = false

    private var name: String { (path as NSString).lastPathComponent }

    var body: some View {
        Group {
            if let number, !folder {
                let label = "Screen \(number)"
                HStack(spacing: 3) {
                    Button(action: preview) {
                        HStack(spacing: 7) {
                            Group {
                                if let thumbnail {
                                    Image(decorative: thumbnail, scale: 1).resizable().scaledToFill()
                                } else {
                                    Image(systemName: "photo").foregroundStyle(Color.helixControl).accessibilityHidden(true)
                                }
                            }
                            .frame(width: 42, height: 32)
                            .clipShape(HelixShape(6))
                            Text(verbatim: label).font(.callout.weight(.medium)).foregroundStyle(Color.helixConversation)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(path)
                    .accessibilityLabel("Preview " + label)
                    .accessibilityIdentifier("helix.attachment.preview.\(id)")
                    .accessibilityHint("Opens the image in the Helix gallery.")
                    .contextMenu {
                        Button("Open in Helix") { HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path)) }
                    }
                    HelixIconButton("xmark", "Remove " + label, id: "attachment.remove.\(id)",
                                    hint: "Removes the attachment from this draft.", size: 24, action: remove)
                }
                .padding(4)
                .background(Color.helixTint, in: HelixShape(10))
            } else {
                HStack(spacing: 6) {
                    Button {
                        if folder { NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
                        else { HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path)) }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: folder ? "folder" : "doc").accessibilityHidden(true)
                            Text(verbatim: name)
                                .lineLimit(1).truncationMode(.middle).frame(maxWidth: 180)
                        }
                    }
                    .buttonStyle(.plain)
                    .help(path)
                    .accessibilityLabel("Open " + name)
                    .accessibilityIdentifier("helix.attachment.open.\(id)")
                    .accessibilityHint(folder ? "Opens the folder in Finder." : "Opens the file beside the chat.")
                    HelixIconButton("xmark", "Remove " + name, id: "attachment.remove.\(id)",
                                    hint: "Removes the attachment from this draft.", size: 24, action: remove)
                }
                .font(.callout)
                .padding(.leading, 9).padding(.trailing, 2).frame(height: 28)
                .background(Color.helixTint, in: HelixShape(8))
            }
        }
        .task(id: path) {
            let path = path
            let image = number != nil
            let result = await Task.detached(priority: .utility) { Self.preview(path, image: image) }.value
            guard !Task.isCancelled else { return }
            folder = result.folder
            thumbnail = result.thumbnail
        }
    }

    // Query metadata and downsample outside the main actor. A large image
    // never needs a full-size decoded bitmap just to draw a draft thumbnail.
    private nonisolated static func preview(_ path: String, image: Bool) -> (folder: Bool, thumbnail: CGImage?) {
        let url = URL(filePath: path, directoryHint: .inferFromPath)
        let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey])
        if values?.isDirectory == true { return (true, nil) }
        guard values?.isRegularFile == true, image,
              let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return (false, nil) }
        return (false, HelixAttachmentThumbnail.make(source, pixels: 224))
    }
}

enum HelixAttachmentThumbnail {
    static func make(_ source: CGImageSource?, pixels: Int) -> CGImage? {
        guard let source else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceShouldCacheImmediately: true
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}
