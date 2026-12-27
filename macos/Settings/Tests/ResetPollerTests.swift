import Foundation

@main @MainActor
struct ResetPollerTests {
    static func main() async {
        #if HELIX_UI_TESTING
        let fixture = ResetPoller { _ in preconditionFailure() }
        fixture.start()
        fixture.refresh()
        precondition(fixture.pending == nil)
        #endif
        await caching()
        await cancellation()
        print("Reset polling, conditional refresh, failure cooldown and cancellation passed.")
    }

    static func caching() async {
        var now = ContinuousClock.now
        var requests: [URLRequest] = []
        var received: [String] = []
        var status: Int? = 200
        var body = "first"
        var headers = ["ETag": #""first""#]
        let poller = ResetPoller(fetch: { request in
            requests.append(request)
            guard let status else { throw URLError(.notConnectedToInternet) }
            let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil,
                                           headerFields: headers)!
            return (Data(body.utf8), response)
        }, now: { now }) { data in
            guard !data.isEmpty else { throw CocoaError(.fileReadCorruptFile) }
            received.append(String(decoding: data, as: UTF8.self))
        }
        defer { poller.stop() }
        func advance(_ seconds: Int, count: Int) async {
            now += .seconds(seconds)
            poller.refresh()
            await poller.pending?.value
            precondition(requests.count == count)
        }

        await advance(0, count: 0)
        poller.start()
        poller.start()
        await advance(0, count: 1)
        let request = requests[0]
        precondition(request.url?.absoluteString == "https://codex-resets.com/api/v1/status")
        precondition(request.cachePolicy == .reloadIgnoringLocalCacheData && request.timeoutInterval <= 10)
        for field in ["Cookie", "Authorization", "Referer", "If-None-Match"] {
            precondition(request.value(forHTTPHeaderField: field) == nil)
        }
        await advance(299, count: 1)
        status = 304
        await advance(1, count: 2)
        status = 200
        body = ""
        headers = ["ETag": #""invalid""#]
        await advance(300, count: 3)
        status = nil
        await advance(300, count: 4)
        await advance(299, count: 4)
        status = 429
        headers = ["Retry-After": "1200"]
        await advance(1, count: 5)
        await advance(1199, count: 5)
        precondition(received == ["first"])

        status = 200
        body = "next"
        headers = [:]
        await advance(1, count: 6)
        // Neither an undecodable response nor a server error may replace the validator.
        precondition(requests.dropFirst().allSatisfy { $0.value(forHTTPHeaderField: "If-None-Match") == #""first""# })
        status = 503
        await advance(300, count: 7)
        precondition(requests.last?.value(forHTTPHeaderField: "If-None-Match") == nil)
        precondition(received == ["first", "next"])
    }

    static func cancellation() async {
        let (stream, arrivals) = AsyncStream<CheckedContinuation<String, Never>>.makeStream()
        var iterator = stream.makeAsyncIterator()
        var received: [String] = []
        let poller = ResetPoller(fetch: { request in
            precondition(!Task.isCancelled)
            let body = await withCheckedContinuation { continuation in
                arrivals.yield(continuation)
            }
            let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: nil, headerFields: nil)!
            return (Data(body.utf8), response)
        }) { received.append(String(decoding: $0, as: UTF8.self)) }

        poller.start()
        let cancelled = poller.pending!
        poller.stop()
        await cancelled.value
        precondition(cancelled.isCancelled && received.isEmpty)
        poller.start()
        let stale = poller.pending!
        let first = await iterator.next()!
        poller.stop()
        poller.start()
        let current = poller.pending!
        let second = await iterator.next()!
        first.resume(returning: "stale")
        await stale.value
        precondition(received.isEmpty && poller.pending == current)
        second.resume(returning: "current")
        await current.value
        precondition(received == ["current"])
        poller.stop()
        poller.refresh()
        precondition(poller.pending == nil)
    }
}
