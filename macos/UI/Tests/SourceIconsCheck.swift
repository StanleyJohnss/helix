import Foundation
import ImageIO

// A second search hit on the same site must share the anonymous icon request.
private final class IconProtocol: URLProtocol {
    static var requests: [URLRequest] = []
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        Self.requests.append(request)
        let url = request.url!
        let png = url.pathExtension == "png"
        if url.host == "slow.invalid", !png { return } // Never complete this ICO request.
        let response = HTTPURLResponse(url: url, statusCode: png ? 200 : 404, httpVersion: nil,
            headerFields: ["Set-Cookie": "sample=1; Path=/"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        client?.urlProtocol(self, didLoad: png ? Data(base64Encoded: pixel)! : Data("Missing".utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@main struct SourceIconsCheck {
    static func main() async {
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [IconProtocol.self]
        let icons = HelixSourceIcons(configuration: config)
        let page = URL(string: "https://www.example.invalid/private/report?q=sample#details")!
        async let first = icons.image(for: page)
        async let second = icons.image(for: URL(string: "https://www.example.invalid/other")!)
        let results = await [first, second, icons.image(for: page)]
        precondition(icons.cachedImage(for: page) === results[0])
        precondition(results.allSatisfy { $0?.width == 1 })
        precondition(IconProtocol.requests.compactMap { $0.url?.absoluteString } == [
            "https://www.example.invalid/favicon.ico", "https://www.example.invalid/favicon.png"
        ])
        for request in IconProtocol.requests {
            for field in ["Cookie", "Referer", "Authorization"] {
                precondition(request.value(forHTTPHeaderField: field) == nil)
            }
        }
        // A stalled ICO must not block the PNG or delay its display until timeout.
        let slow = URL(string: "https://slow.invalid/article")!
        let image = await icons.image(for: slow)
        precondition(image?.width == 1)
        print("Search source icon checks passed")
    }
}
