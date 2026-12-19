import AppKit
import Combine
import WebKit

@MainActor
final class HelixWebTab: NSObject, ObservableObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, Identifiable {
    let id = UUID().uuidString.lowercased()
    let owner: String?
    let web: WKWebView
    private let script: String?
    private let world = WKContentWorld.world(name: "org.helix.desktop.page")
    private var observations: Set<AnyCancellable> = []
    private var navigation = UUID()
    var authorizedOrigin: String?
    @Published private(set) var blockedOrigin: String?
    private var picker: NSSavePanel?
    private var activeDownload: WKDownload?
    @Published private(set) var transfer = ""
    var isSelected: () -> Bool = { false }
    var newPage: ((WKWebViewConfiguration) -> WKWebView?)?
    var closePopup: (() -> Void)?
    @Published private(set) var title = "New Tab"
    @Published private(set) var address = ""
    @Published private(set) var loading = false
    @Published private(set) var failure: String?
    @Published private(set) var back = false
    @Published private(set) var forward = false

    var origin: String? { HelixBrowserSafety.origin(web.url) }

    init(store: WKWebsiteDataStore, owner: String?, script: String?, popup: WKWebViewConfiguration? = nil) {
        self.owner = owner
        self.script = script
        let config = popup ?? WKWebViewConfiguration()
        if popup == nil {
            config.websiteDataStore = store
            config.preferences.javaScriptCanOpenWindowsAutomatically = false
        }
        web = WKWebView(frame: CGRect(x: 0, y: 0, width: 900, height: 620), configuration: config)
        super.init()
        web.navigationDelegate = self
        web.uiDelegate = self
        web.allowsBackForwardNavigationGestures = true
        web.publisher(for: \.title).sink { [weak self] value in
            self?.title = value?.isEmpty == false ? String(value!.prefix(150)) : "New Tab"
        }.store(in: &observations)
        web.publisher(for: \.url).sink { [weak self] in self?.address = $0?.absoluteString ?? "" }.store(in: &observations)
        web.publisher(for: \.isLoading).sink { [weak self] in self?.loading = $0 }.store(in: &observations)
        web.publisher(for: \.canGoBack).sink { [weak self] in self?.back = $0 }.store(in: &observations)
        web.publisher(for: \.canGoForward).sink { [weak self] in self?.forward = $0 }.store(in: &observations)
    }

    func load(_ url: URL) {
        failure = nil
        blockedOrigin = nil
        web.load(URLRequest(url: url, timeoutInterval: 30))
    }

    func dismissPicker() { picker?.cancel(nil) }

    func stop() {
        dismissPicker()
        if let download = activeDownload {
            activeDownload = nil
            transfer = "Download cancelled"
            download.cancel { _ in }
        }
        web.stopLoading()
    }

    private func mayNavigate(_ url: URL?) -> Bool {
        if url?.absoluteString == "about:blank" { return authorizedOrigin == nil }
        guard let target = HelixBrowserSafety.origin(url) else { return false }
        if let authorizedOrigin, target != authorizedOrigin {
            blockedOrigin = target
            return false
        }
        return true
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url else { decisionHandler(.cancel); return }
        if action.targetFrame?.isMainFrame == false {
            let scheme = url.scheme?.lowercased() ?? ""
            guard ["https", "http", "about", "data", "blob"].contains(scheme) else { decisionHandler(.cancel); return }
        }
        if (action.targetFrame?.isMainFrame != false || action.shouldPerformDownload) && !mayNavigate(url) {
            decisionHandler(.cancel)
            return
        }
        if action.shouldPerformDownload {
            decisionHandler(action.sourceFrame.isMainFrame ? .download : .cancel)
            return
        }
        decisionHandler(.allow)
    }

    // A login popup must keep WebKit's original opener and storage configuration.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        guard navigationAction.targetFrame == nil, mayNavigate(navigationAction.request.url),
              configuration.websiteDataStore === webView.configuration.websiteDataStore,
              webView.window?.isVisible == true else { return nil }
        return newPage?(configuration)
    }

    func webViewDidClose(_ webView: WKWebView) { closePopup?() }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        if response.isForMainFrame && !mayNavigate(response.response.url) { decisionHandler(.cancel); return }
        let disposition = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")
        if !response.canShowMIMEType || disposition?.lowercased().hasPrefix("attachment") == true {
            decisionHandler(response.isForMainFrame ? .download : .cancel)
        } else { decisionHandler(.allow) }
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        download.delegate = self
    }

    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) {
        download.delegate = self
    }

    func download(_ download: WKDownload, willPerformHTTPRedirection response: HTTPURLResponse,
                  newRequest request: URLRequest, decisionHandler: @escaping (WKDownload.RedirectPolicy) -> Void) {
        let site = HelixBrowserSafety.origin(response.url)
        decisionHandler(site != nil && site == HelixBrowserSafety.origin(request.url) ? .allow : .cancel)
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
                  completionHandler: @escaping (URL?) -> Void) {
        guard isSelected(), let window = web.window, window.isVisible, !window.isMiniaturized, HelixBrowserSafety.unlocked(),
              let site = HelixBrowserSafety.origin(response.url), activeDownload == nil, picker == nil
            else { completionHandler(nil); return }
        let panel = NSSavePanel()
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: " .-_"))
        let name = String(String.UnicodeScalarView(suggestedFilename.unicodeScalars.filter { allowed.contains($0) }))
            .trimmingCharacters(in: CharacterSet(charactersIn: ". "))
        panel.nameFieldStringValue = name.isEmpty ? "Download" : String(name.prefix(150))
        panel.message = "Save a file from \(site)"
        panel.isExtensionHidden = false
        let before = navigation
        picker = panel
        transfer = "Choose where to save"
        panel.beginSheetModal(for: window) { [weak self] result in
            defer { self?.picker = nil }
            guard let self, result == .OK, self.isSelected(), self.navigation == before, self.web.window === window,
                  window.isVisible, HelixBrowserSafety.unlocked(), let url = panel.url,
                  !FileManager.default.fileExists(atPath: url.path) else {
                self?.transfer = result == .OK ? "Choose a new filename" : "Download cancelled"
                completionHandler(nil)
                return
            }
            self.activeDownload = download
            self.transfer = "Downloading"
            completionHandler(url)
        }
    }

    func downloadDidFinish(_ download: WKDownload) {
        if activeDownload === download { activeDownload = nil; transfer = "Saved" }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        if activeDownload === download { activeDownload = nil; transfer = "Download failed" }
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        self.navigation = UUID()
        failure = nil
        if activeDownload == nil { transfer = "" }
        picker?.cancel(nil)
    }

    func webView(_ webView: WKWebView, didReceiveServerRedirectForProvisionalNavigation navigation: WKNavigation!) {
        if !mayNavigate(webView.url) { webView.stopLoading() }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        webViewDidFail(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        webViewDidFail(error)
    }

    private func webViewDidFail(_ error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { failure = "Couldn’t load this page. Check the address or your connection." }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        navigation = UUID()
        failure = "The page stopped responding. Reload to continue."
    }

    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) {
        decisionHandler(.deny)
    }

    // The page never gets a service-provided path. WebKit receives the user's
    // choice only if the same page remains visible at the end of the sheet.
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
        guard isSelected(), frame.isMainFrame, let site = origin, let window = webView.window, window.isVisible, !window.isMiniaturized,
              picker == nil, HelixBrowserSafety.unlocked() else { completionHandler(nil); return }
        let panel = NSOpenPanel()
        picker = panel
        let before = navigation
        panel.message = "Choose a file to share with \(site)"
        panel.prompt = "Share"
        transfer = "Choose a file"
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = parameters.allowsMultipleSelection
        panel.beginSheetModal(for: window) { [weak self] response in
            defer { self?.picker = nil }
            guard let self, response == .OK, self.isSelected(), self.navigation == before, self.origin == site,
                  self.web.window === window, window.isVisible, HelixBrowserSafety.unlocked()
            else { self?.transfer = "Selection cancelled"; completionHandler(nil); return }
            self.transfer = "File selected"
            completionHandler(panel.urls)
        }
    }

    func interact(_ request: [String: Any], lease: String, active: () -> Bool) async throws -> [String: Any] {
        guard let script else { throw HelixBrowserError("The browser interaction resource is missing. Rebuild Helix.") }
        let site = try HelixBrowserSafety.requireOrigin(request)
        guard origin == site, active(), !loading, failure == nil else { throw HelixBrowserError("Wait for the intended page to finish loading.") }
        authorizedOrigin = site
        let page = navigation
        let snapshot = request["action"] as? String == "snapshot"
        var arguments: [String: Any] = ["lease": lease + page.uuidString, "origin": site]
        for key in ["dy", "action", "element", "text"] { arguments[key] = request[key] }
        if snapshot { arguments["action"] = "safeToCapture" }
        let source = script + "\nreturn helixPage(request);"
        func evaluate() async throws -> [String: Any] {
            guard let result = try await web.callAsyncJavaScript(source, arguments: ["request": arguments],
                in: nil, contentWorld: world) as? [String: Any], result["ok"] is Bool
            else { throw HelixBrowserError("The page did not confirm this action.") }
            return result
        }
        let result = try await evaluate()
        guard snapshot, result["ok"] as? Bool == true else { return result }
        guard active(), page == navigation, site == origin, !loading else { throw HelixBrowserError("The page changed.") }
        let config = WKSnapshotConfiguration()
        config.rect = try HelixBrowserSafety.crop(for: request, bounds: web.bounds)
        config.snapshotWidth = NSNumber(value: min(config.rect.width, 1200.0 / (web.window?.backingScaleFactor ?? 2)))
        let image = try await web.takeSnapshot(configuration: config)
        guard active(), page == navigation, site == origin, !loading,
              try await evaluate()["ok"] as? Bool == true, active(), page == navigation, site == origin,
              let bitmap = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else { throw HelixBrowserError("The page changed. Check the visible tab.") }
        return try HelixBrowserSafety.png(bitmap)
    }
}
