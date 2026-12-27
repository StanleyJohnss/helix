import ImageIO
import SwiftUI

extension EnvironmentValues {
    @Entry var helixImages = MarkdownImage.Context()
}

/// Keep the parsed reply independent of the checkout. Resolve local links
/// only when a preview becomes visible or the user opens the gallery.
struct MarkdownImage: Hashable {
    let url: URL
    let title: String

    struct Context {
        var roots: [String] = []
        var show: @MainActor ([MarkdownImage], Int) -> Void = { _, _ in }
    }

    struct Page: Equatable {
        let images: [MarkdownImage]
        let index: Int
        let galleryID: Int

        var image: MarkdownImage { images[index] }
    }

    static func pages(in blocks: [MarkdownBlock]) -> [Int: Page] {
        var positions: [Int] = [], images: [Self] = []
        for (i, block) in blocks.enumerated() {
            if case .image(let url) = block.kind {
                positions.append(i)
                images.append(Self(url: url, title: block.text))
            }
        }
        guard !images.isEmpty else { return [:] }
        // Earlier cells need a new gallery when the stream adds another image.
        let id = images.hashValue
        var pages: [Int: Page] = [:]
        for (index, block) in positions.enumerated() {
            pages[block] = Page(images: images, index: index, galleryID: id)
        }
        return pages
    }

    func resolved(in roots: [String]) -> Self? {
        guard let address = HelixDocumentAddress(url: url, roots: roots) else { return nil }
        return Self(url: URL(filePath: address.path, directoryHint: .notDirectory), title: title)
    }

    func thumbnail(in roots: [String]) -> CGImage? {
        guard let file = resolved(in: roots)?.url,
              (try? file.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true,
              let source = CGImageSourceCreateWithURL(file as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 1440,
            kCGImageSourceShouldCacheImmediately: true
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}

struct MarkdownImagePreview: View {
    let page: MarkdownImage.Page
    @Environment(\.helixImages) private var context
    @State private var thumbnail: CGImage?

    private struct Source: Hashable {
        let image: MarkdownImage
        let roots: [String]
    }

    var body: some View {
        let source = Source(image: page.image, roots: context.roots)
        Group {
            if let thumbnail {
                Button {
                    let resolved = page.images.map { $0.resolved(in: context.roots) }
                    let index = resolved.prefix(page.index).compactMap { $0 }.count
                    context.show(resolved.compactMap { $0 }, index)
                } label: {
                    Image(decorative: thumbnail, scale: 1)
                        .resizable().scaledToFit()
                        .frame(maxWidth: min(720, CGFloat(thumbnail.width)), maxHeight: 420, alignment: .leading)
                        .clipShape(HelixShape(8))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Preview " + page.image.title)
                .accessibilityIdentifier("helix.reply.image.\(page.index)")
                .help(page.image.title)
            } else {
                Link(destination: page.image.url) {
                    Label(page.image.title, systemImage: "photo")
                }
            }
        }
        .task(id: source) {
            thumbnail = nil
            let image = await Task.detached(priority: .userInitiated) {
                source.image.thumbnail(in: source.roots)
            }.value
            guard !Task.isCancelled else { return }
            thumbnail = image
        }
    }
}
