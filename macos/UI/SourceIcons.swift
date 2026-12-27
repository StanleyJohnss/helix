import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Display-only thumbnails for visible web search results. Never pass a page
/// path, search string or fragment to the network or the cache.
@MainActor final class HelixSourceIcons {
    static let shared = HelixSourceIcons()

    private final class Entry {
        let image: CGImage?
        let expires: ContinuousClock.Instant

        init(_ image: CGImage?) {
            self.image = image
            expires = .now + .seconds(image == nil ? 60 : 86400)
        }
    }

    private let cache = NSCache<NSURL, Entry>()
    private var pending: [URL: Task<CGImage?, Never>] = [:]
    private let session: URLSession

    init(configuration: URLSessionConfiguration = .ephemeral) {
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.timeoutIntervalForResource = 10
        session = URLSession(configuration: configuration)
        cache.countLimit = 512
    }

    private func site(for page: URL) -> URL? {
        guard var site = URLComponents(url: page, resolvingAgainstBaseURL: false),
              ["https", "http"].contains(site.scheme?.lowercased()),
              site.host?.isEmpty == false, site.user == nil, site.password == nil else { return nil }
        site.path = "/"
        site.query = nil
        site.fragment = nil
        return site.url
    }

    private func entry(for site: URL) -> Entry? {
        guard let entry = cache.object(forKey: site as NSURL), entry.expires > .now else { return nil }
        return entry
    }

    func cachedImage(for page: URL) -> CGImage? {
        guard let url = site(for: page) else { return nil }
        return entry(for: url)?.image
    }

    func image(for page: URL) async -> CGImage? {
        guard !Task.isCancelled, let url = site(for: page) else { return nil }
        if let entry = entry(for: url) { return entry.image }
        if let task = pending[url] { return await task.value }

        // Multiple chips often belong to the same site, even across queries.
        let task = Task(priority: .userInitiated) { [session] in
            await Self.thumbnail(url, session: session)
        }
        pending[url] = task
        let image = await task.value
        pending[url] = nil
        cache.setObject(Entry(image), forKey: url as NSURL)
        return image
    }

    private nonisolated static func thumbnail(_ site: URL, session: URLSession) async -> CGImage? {
        await withTaskGroup(of: CGImage?.self) { group in
            defer { group.cancelAll() }
            group.addTask { await fetch(site.appendingPathComponent("favicon.ico"), session: session) }
            // Start the PNG on failure or a slow ICO, not on every site.
            group.addTask {
                try? await Task.sleep(for: .milliseconds(400))
                return nil
            }
            if let first = await group.next(), let image = first { return image }
            group.addTask { await fetch(site.appendingPathComponent("favicon.png"), session: session) }
            for await image in group {
                if let image { return image }
            }
            return nil
        }
    }

    private nonisolated static func fetch(_ url: URL, session: URLSession) async -> CGImage? {
        guard let (file, response) = try? await session.download(from: url) else { return nil }
        defer { try? FileManager.default.removeItem(at: file) }
        guard !Task.isCancelled, (response as? HTTPURLResponse)?.statusCode == 200,
              let source = CGImageSourceCreateWithURL(file as CFURL, nil) else { return nil }
        let pixels = 36 // 18 pt at 2×
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceShouldCacheImmediately: true
        ]
        let index = iconIndex(source, pixels: pixels)
        return CGImageSourceCreateThumbnailAtIndex(source, index, options as CFDictionary)
    }

    private nonisolated static func iconIndex(_ source: CGImageSource, pixels: Int) -> Int {
        guard CGImageSourceGetType(source) as String? == UTType.ico.identifier else { return 0 }
        // Prefer the smallest drawing that fits at 2×, or the largest if all are smaller.
        var best = 0, size = 0
        for index in 0..<CGImageSourceGetCount(source) {
            let properties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
            guard let width = properties?[kCGImagePropertyPixelWidth] as? Int else { continue }
            if width == pixels { return index }
            if (size < pixels && width > size) || (width >= pixels && width < size) {
                best = index
                size = width
            }
        }
        return best
    }
}
