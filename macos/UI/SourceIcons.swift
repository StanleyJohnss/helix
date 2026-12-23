import Foundation
import ImageIO

/// Display-only thumbnails for visible web search results. Never pass a page
/// path, search string or fragment to the network or the cache.
actor HelixSourceIcons {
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

    func image(for page: URL) async -> CGImage? {
        guard var site = URLComponents(url: page, resolvingAgainstBaseURL: false),
              ["https", "http"].contains(site.scheme?.lowercased()),
              site.host?.isEmpty == false, site.user == nil, site.password == nil else { return nil }
        site.path = "/"
        site.query = nil
        site.fragment = nil
        guard let url = site.url else { return nil }
        if let entry = cache.object(forKey: url as NSURL), entry.expires > .now { return entry.image }
        if let task = pending[url] { return await task.value }

        // Multiple chips often belong to the same site, even across queries.
        let task = Task(priority: .utility) { [session] in
            try? await Self.thumbnail(url, session: session)
        }
        pending[url] = task
        let image = await task.value
        pending[url] = nil
        cache.setObject(Entry(image), forKey: url as NSURL)
        return image
    }

    private static func thumbnail(_ site: URL, session: URLSession) async throws -> CGImage? {
        for name in ["favicon.ico", "favicon.png"] {
            let (file, response) = try await session.download(from: site.appendingPathComponent(name))
            defer { try? FileManager.default.removeItem(at: file) }
            guard (response as? HTTPURLResponse)?.statusCode == 200 else { continue }
            if let image = decode(file) { return image }
        }
        return nil
    }

    private static func decode(_ file: URL) -> CGImage? {
        guard let source = CGImageSourceCreateWithURL(file as CFURL, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: 36,
            kCGImageSourceShouldCacheImmediately: true
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}
