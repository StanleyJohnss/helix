import Foundation

/// One anonymous status check shared by the background timer and the Usage popover.
@MainActor
final class ResetPoller {
    typealias Fetch = @MainActor (URLRequest) async throws -> (Data, URLResponse)

    private let fetch: Fetch?
    private let now: () -> ContinuousClock.Instant
    private let receive: (Data) throws -> Void
    private var timer: Task<Void, Never>?
    private(set) var pending: Task<Void, Never>?
    private var nextAttempt: ContinuousClock.Instant?
    private var etag: String?

    init(fetch: Fetch? = nil, now: @escaping () -> ContinuousClock.Instant = { .now },
         receive: @escaping (Data) throws -> Void) {
        self.fetch = fetch ?? Self.liveFetch()
        self.now = now
        self.receive = receive
    }

    deinit {
        timer?.cancel()
        pending?.cancel()
    }

    private static func liveFetch() -> Fetch? {
        #if HELIX_UI_TESTING
        return nil
        #else
        let environment = ProcessInfo.processInfo.environment
        guard environment["HELIX_FIXTURE"] != "1", environment["HELIX_UI_TESTING"] == nil else { return nil }
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.timeoutIntervalForResource = 10
        let session = URLSession(configuration: configuration)
        return { try await session.data(for: $0) }
        #endif
    }

    func start() {
        guard fetch != nil, timer == nil else { return }
        timer = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(15 * 60), tolerance: .seconds(30)) } catch { return }
                guard !Task.isCancelled else { return }
                self?.refresh()
            }
        }
        refresh()
    }

    func stop() {
        timer?.cancel()
        timer = nil
        pending?.cancel()
        pending = nil
        // Re-enabling needs a full snapshot to seed the new baseline.
        nextAttempt = nil
        etag = nil
    }

    func refresh() {
        guard timer != nil, pending == nil, let fetch else { return }
        let start = now()
        if let nextAttempt, start < nextAttempt { return }
        nextAttempt = start + .seconds(5 * 60)

        let url = URL(string: "https://codex-resets.com/api/v1/status")!
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 8)
        request.setValue(etag, forHTTPHeaderField: "If-None-Match")
        pending = Task { [weak self] in
            // A cancelled request may finish after a new one has already started.
            defer { if !Task.isCancelled { self?.pending = nil } }
            guard !Task.isCancelled, let (data, response) = try? await fetch(request), !Task.isCancelled,
                  let self, let http = response as? HTTPURLResponse else { return }
            switch http.statusCode {
            case 200:
                guard (try? receive(data)) != nil, !Task.isCancelled else { return }
                etag = http.value(forHTTPHeaderField: "ETag")
            case 429, 503:
                if let retry = http.value(forHTTPHeaderField: "Retry-After").flatMap(UInt32.init) {
                    nextAttempt = now() + .seconds(max(5 * 60, retry))
                }
            default:
                break // Keep the last accepted snapshot and ETag on 304 or other errors.
            }
        }
    }
}
