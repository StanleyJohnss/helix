import AppKit
import Combine
import WebKit

/// WebKit requires an unused path. Write beside the target so a completed
/// download can replace an existing file with one atomic rename.
struct BrowserDownloadFile: Sendable {
    let staging: URL
    let destination: URL
    private let replacing: Bool

    init(confirmedURL: URL) {
        destination = confirmedURL
        replacing = FileManager.default.fileExists(atPath: confirmedURL.path)
        staging = confirmedURL.deletingLastPathComponent()
            .appendingPathComponent(".helix-\(UUID().uuidString).part")
    }

    func discard() { _ = unlink(staging.path) }

    func finish() throws {
        if replacing {
            guard rename(staging.path, destination.path) == 0 else {
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
        } else {
            // Keep a file that appeared after the user chose a new name.
            try FileManager.default.moveItem(at: staging, to: destination)
        }
    }
}

@MainActor
final class HelixWebTab: NSObject, ObservableObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, Identifiable {
    let id = UUID().uuidString.lowercased()
    let owner: String?
    private let store: WKWebsiteDataStore
    private let script: String?
    private var live: WKWebView?
    private var observers: Set<AnyCancellable> = []
    private var savedPage: (state: Any, url: URL)?
    private var staysLive = false
    private var showing = true
    private(set) var lastUse = ContinuousClock.now
    var loaded: () -> Void = {}
    var resident: Bool { live != nil }
    /// Personal tabs start with the native project picker. A script-created
    /// popup may have no URL yet but must keep its actual WebKit view.
    var isStartPage: Bool {
        owner == nil && !staysLive && shown.isEmpty && !loading && failure == nil && transfer.isEmpty
    }

    var web: WKWebView {
        if let live { return live }
        return makePage()
    }
    weak var pointer: HelixAgentPointer?
    let marks = HelixWebMarks()
    private let hasAdapter: Bool
    private let world = WKContentWorld.world(name: "org.helix.desktop.page")
    #if HELIX_UI_TESTING
    var openContact: (URL) async -> Bool = { _ in false }
    #else
    private func openContact(_ url: URL) async -> Bool {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = owner == nil || web.window?.isKeyWindow == true
        return (try? await NSWorkspace.shared.open(url, configuration: configuration)) != nil
    }
    #endif
    private var navigation = UUID()
    private var loadingPage: WKNavigation?
    private var pageReady: ((Bool) -> Void)?
    private var bindings = UUID()
    private var pendingScript: String?
    private struct Viewport: Equatable {
        let page: UUID
        let lease: String
        let bounds: CGRect
        let zoom: CGFloat
    }
    private var captured: Viewport?
    private var comparison: HelixSnapshotComparison<Viewport>?
    // Revoking authorization queues an abort. Keep WebKit active until
    // every outstanding call has actually returned.
    private var inFlightScripts = 0
    private var picker: NSSavePanel?
    private var activeDownload: (task: WKDownload, file: BrowserDownloadFile)?
    @Published var devToolsVisible = false
    @Published private(set) var preview = HelixWebViewport.responsive
    let diagnosticsChanged = PassthroughSubject<Void, Never>()
    @Published private(set) var transfer = ""
    /// The download that just finished, when Helix can show it.
    @Published private(set) var saved: URL?
    /// Whether the page itself is a PDF.
    @Published private(set) var pdf = false
    private var shownPDF = false
    private var opening: WKDownload?
    var openFile: ((URL) -> Void)?
    weak var addressArea: NSView?
    var isSelected: () -> Bool = { false }
    var newPage: ((WKWebViewConfiguration) -> WKWebView?)?
    var closePopup: (() -> Void)?
    @Published private(set) var title = "New Tab"
    @Published private(set) var address = ""
    @Published private(set) var loading = false
    @Published private(set) var failure: String?
    /// The address that did not load. WebKit forgets it.
    @Published private(set) var failed: URL?
    /// The last navigation continued as a download, so the page stays.
    @Published private(set) var downloaded = false
    @Published private(set) var back = false
    @Published private(set) var forward = false

    var origin: String? { HelixBrowserSafety.origin(live?.url ?? savedPage?.url) }

    // WebKit resends unhandled keys to NSApp. Swallow only our own exact
    // events so a page shortcut cannot edit the draft or operate a Helix menu.
    private static let pageKeys = NSHashTable<NSEvent>(options: [.weakMemory, .objectPointerPersonality])
    private static let keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) {
        isPageKey($0) ? nil : $0
    }

    static func isPageKey(_ event: NSEvent) -> Bool { pageKeys.contains(event) }

    init(store: WKWebsiteDataStore, owner: String?, script: String?, popup: WKWebViewConfiguration? = nil) {
        self.owner = owner
        hasAdapter = script != nil && owner != nil
        self.script = script
        self.store = store
        staysLive = popup != nil
        super.init()
        if owner != nil || popup != nil { _ = makePage(popup) }
    }

    private func makePage(_ popup: WKWebViewConfiguration? = nil) -> WKWebView {
        let config = popup ?? WKWebViewConfiguration()
        if popup == nil {
            config.websiteDataStore = store
            config.preferences.javaScriptCanOpenWindowsAutomatically = false
            // Install once per document in the isolated world. Popups inherit
            // this controller and manual tabs don't need the automation code.
            if hasAdapter, let script {
                config.userContentController.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentStart,
                                                                         forMainFrameOnly: true, in: world))
                config.userContentController.addUserScript(WKUserScript(source: HelixWebFrames.script,
                    injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .page))
                config.userContentController.addUserScript(WKUserScript(source: HelixWebFrames.css,
                    injectionTime: .atDocumentStart, forMainFrameOnly: true, in: world))
                config.userContentController.addUserScript(WKUserScript(source: HelixWebGesture.contextMenus,
                    injectionTime: .atDocumentStart, forMainFrameOnly: false, in: world))
                // The page may replace a button with an autofocused input on
                // click. Bind the original mouse target in the isolated world.
                let pressed = """
                window.addEventListener("pointerdown", event => {
                    globalThis.__helixPressed = event.isTrusted ? new WeakRef(event.target) : null;
                }, true);
                """
                config.userContentController.addUserScript(WKUserScript(source: pressed, injectionTime: .atDocumentStart,
                    forMainFrameOnly: true, in: world))
            }
            HelixWebMarks.install(on: config.userContentController)
            HelixWebDiagnostics.install(on: config.userContentController)
            config.userContentController.addUserScript(WKUserScript(source: HelixWebInspection.script,
                injectionTime: .atDocumentStart, forMainFrameOnly: true, in: world))
            // The delegate cannot distinguish a page-generated click from a
            // real click. Bind each navigation to its event in an isolated world.
            let gestures = """
            window.addEventListener("click", event => {
                const link = event.composedPath().find(node => node instanceof HTMLAnchorElement);
                const explicit = event.isTrusted || link === globalThis.__helixSelectedContact;
                globalThis.__helixSelectedContact = null;
                globalThis.__helixContact = explicit && link && /^(mailto|tel):$/.test(link.protocol)
                    ? {href: link.href, event} : null;
            }, true);
            """
            config.userContentController.addUserScript(WKUserScript(source: gestures, injectionTime: .atDocumentStart,
                                                                     forMainFrameOnly: true, in: world))
        }
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 900, height: 620), configuration: config)
        live = web
        web.isInspectable = true
        // A new background tab may have been hidden before its first navigation.
        if !showing { web.setAllMediaPlaybackSuspended(true, completionHandler: nil) }
        web.configuration.preferences.inactiveSchedulingPolicy = owner == nil ? .suspend : .none
        marks.attach(web)
        web.navigationDelegate = self
        web.uiDelegate = self
        web.allowsBackForwardNavigationGestures = true
        web.publisher(for: \.title).map { value in
            value?.isEmpty == false ? String(value!.prefix(150)) : "New Tab"
        }.removeDuplicates().sink { [weak self] in self?.title = $0 }.store(in: &observers)
        web.publisher(for: \.url).map { $0?.absoluteString ?? "" }
            .removeDuplicates().sink { [weak self] in self?.address = $0 }.store(in: &observers)
        web.publisher(for: \.isLoading).removeDuplicates().sink { [weak self] in self?.loading = $0 }.store(in: &observers)
        web.publisher(for: \.canGoBack).removeDuplicates().sink { [weak self] in self?.back = $0 }.store(in: &observers)
        web.publisher(for: \.canGoForward).removeDuplicates().sink { [weak self] in self?.forward = $0 }.store(in: &observers)
        if let page = savedPage {
            savedPage = nil
            web.interactionState = page.state
            if let item = web.backForwardList.currentItem, !web.isLoading {
                web.go(to: item)
            } else if !web.isLoading {
                web.load(URLRequest(url: page.url))
            }
        }
        return web
    }

    func display(_ visible: Bool) {
        guard showing != visible else { return }
        showing = visible
        if visible {
            lastUse = ContinuousClock.now
            if isStartPage && live == nil { return }
            web.configuration.preferences.inactiveSchedulingPolicy = owner == nil ? .suspend : .none
            web.setAllMediaPlaybackSuspended(false, completionHandler: nil)
        } else if let live {
            live.pauseAllMediaPlayback(completionHandler: nil)
            live.setAllMediaPlaybackSuspended(true, completionHandler: nil)
            // A script can open a popup and lose selection. Its response
            // and cancellation signal must still be able to reach WebKit.
            if inFlightScripts == 0 { live.configuration.preferences.inactiveSchedulingPolicy = .suspend }
        }
    }

    /// WebKit can restore history and scroll position, but cannot reconstruct
    /// a running script, login popup or a user's unsaved editor.
    func park() -> Bool {
        guard owner == nil, !showing, !staysLive, let live, live.window == nil, !live.isLoading,
              picker == nil, activeDownload == nil, inFlightScripts == 0, transfer.isEmpty,
              marks.selection == nil, !marks.edited, failure == nil, !downloaded,
              !pdf else { return false }
        if let url = live.url {
            guard HelixBrowserSafety.origin(url) != nil, let state = live.interactionState else { return false }
            savedPage = (state, url)
        } else if !address.isEmpty {
            return false
        }
        loadingPage = nil
        resumeReveal(false)
        observers.removeAll()
        live.navigationDelegate = nil
        live.uiDelegate = nil
        marks.detach()
        self.live = nil
        return true
    }

    /// Keep only the most recent place requested while this page loads.
    func whenPageReady(_ continuation: @escaping (Bool) -> Void) {
        resumeReveal(false)
        guard loading else { continuation(failure == nil); return }
        // A slow subresource can hold didFinish after the document is usable.
        // Keep the existing ten-second fallback without waking in between.
        let deadline = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(10)) } catch { return }
            if !Task.isCancelled { self?.resumeReveal(true) }
        }
        pageReady = { ready in
            deadline.cancel()
            continuation(ready)
        }
    }

    private func resumeReveal(_ ready: Bool) {
        let continuation = pageReady
        pageReady = nil
        continuation?(ready)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if loadingPage === navigation {
            loadingPage = nil
            resumeReveal(true)
        }
        if !showing { loaded() }
    }

    /// The address to show and to reload.
    var shown: String { failed?.absoluteString ?? address }

    func load(_ url: URL) {
        if failure != nil { failure = nil }
        if failed != nil { failed = nil }
        if downloaded { downloaded = false }
        resumeReveal(false)
        loadingPage = web.load(URLRequest(url: url, timeoutInterval: 30))
    }

    func reload() {
        if let failed { load(failed); return }
        resumeReveal(false)
        loadingPage = web.reload()
    }

    func dismissPicker() { picker?.cancel(nil) }

    func stop() {
        resumeReveal(false)
        pointer?.dismiss()
        comparison = nil
        dismissPicker()
        cancelJavaScript()
        if let (download, file) = activeDownload {
            activeDownload = nil
            transfer = "Download cancelled"
            download.cancel { _ in file.discard() }
        }
        live?.stopLoading()
    }

    private func mayNavigate(_ url: URL?) -> Bool {
        url?.absoluteString == "about:blank" || HelixBrowserSafety.origin(url) != nil
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url else { decisionHandler(.cancel); return }
        let scheme = url.scheme?.lowercased() ?? ""
        if scheme == "mailto" || scheme == "tel" {
            decisionHandler(.cancel)
            guard action.sourceFrame.isMainFrame, action.navigationType == .linkActivated, isSelected() else { return }
            let page = navigation
            Task { [weak self] in
                guard let self, self.navigation == page else { return }
                let check = """
                const click = globalThis.__helixContact;
                globalThis.__helixContact = null;
                return !!click && click.href === address && !click.event.defaultPrevented;
                """
                let matched = try? await webView.callAsyncJavaScript(check, arguments: ["address": url.absoluteString],
                                                                    in: nil, contentWorld: self.world)
                guard matched as? Bool == true, self.navigation == page, self.isSelected() else { return }
                if await !self.openContact(url), self.navigation == page { self.transfer = "No app could open this link." }
            }
            return
        }
        if scheme == "javascript", action.navigationType == .linkActivated {
            decisionHandler(.allow)
            return
        }
        if action.targetFrame?.isMainFrame == false {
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
        if action.targetFrame?.isMainFrame == true, action.request.httpMethod != "GET" { staysLive = true }
        decisionHandler(.allow)
    }

    // A login popup must keep WebKit's original opener and storage configuration.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        guard navigationAction.targetFrame == nil, mayNavigate(navigationAction.request.url),
              configuration.websiteDataStore === webView.configuration.websiteDataStore,
              isSelected() else { return nil }
        let popup = newPage?(configuration)
        if popup != nil { staysLive = true }
        return popup
    }

    func webViewDidClose(_ webView: WKWebView) { closePopup?() }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        if response.isForMainFrame && !mayNavigate(response.response.url) { decisionHandler(.cancel); return }
        let disposition = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")
        if !response.canShowMIMEType || disposition?.lowercased().hasPrefix("attachment") == true {
            if response.isForMainFrame { downloaded = true }
            decisionHandler(response.isForMainFrame ? .download : .cancel)
        } else {
            if response.isForMainFrame { pdf = response.response.mimeType == "application/pdf" }
            decisionHandler(.allow)
        }
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) { shownPDF = pdf }

    /// A download or a stopped load leaves the open page in place.
    private func stayed() {
        pdf = shownPDF
        marks.apply()
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        download.delegate = self
    }

    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) {
        download.delegate = self
    }

    func download(_ download: WKDownload, willPerformHTTPRedirection response: HTTPURLResponse,
                  newRequest request: URLRequest, decisionHandler: @escaping (WKDownload.RedirectPolicy) -> Void) {
        decisionHandler(HelixBrowserSafety.origin(request.url) != nil ? .allow : .cancel)
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
                  completionHandler: @escaping (URL?) -> Void) {
        guard isSelected(), let window = web.window, HelixBrowserSafety.unlocked(),
              let site = HelixBrowserSafety.origin(response.url), activeDownload == nil, picker == nil
            else { completionHandler(nil); return }
        guard window.isVisible, !window.isMiniaturized, owner == nil || (window.isOnActiveSpace && !NSApp.isHidden) else {
            if owner != nil { transfer = "Open Watch Browser and start the download again." }
            completionHandler(nil)
            return
        }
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
                  window.isVisible, HelixBrowserSafety.unlocked(), let url = panel.url else {
                self?.transfer = "Download cancelled"
                completionHandler(nil)
                return
            }
            let file = BrowserDownloadFile(confirmedURL: url)
            self.activeDownload = (download, file)
            self.transfer = "Downloading"
            completionHandler(file.staging)
        }
    }

    /// Saves the PDF on screen through the usual save panel, then opens the file.
    func openAsDocument() {
        guard pdf, activeDownload == nil, picker == nil, let url = web.url, HelixBrowserSafety.origin(url) != nil else { return }
        saved = nil
        staysLive = true
        web.startDownload(using: URLRequest(url: url)) { [weak self] download in
            guard let self else { return }
            self.opening = download
            download.delegate = self
        }
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let activeDownload, activeDownload.task === download else { return }
        self.activeDownload = nil
        do {
            try activeDownload.file.finish()
            transfer = "Saved"
            let file = activeDownload.file.destination
            if opening === download { openFile?(file) }
            else if HelixDocumentKind(path: file.path) != .other { saved = file }
        } catch {
            activeDownload.file.discard()
            transfer = "Couldn’t save the download. " + error.localizedDescription
        }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        guard let activeDownload, activeDownload.task === download else { return }
        activeDownload.file.discard()
        self.activeDownload = nil
        transfer = "Download failed"
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        if let loadingPage, loadingPage !== navigation { resumeReveal(false) }
        loadingPage = navigation
        self.navigation = UUID()
        pointer?.dismiss()
        marks.reset()
        if failure != nil { failure = nil }
        if failed != nil { failed = nil }
        if downloaded { downloaded = false }
        if activeDownload == nil && !transfer.isEmpty { transfer = "" }
        saved = nil
        pdf = false
        picker?.cancel(nil)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        webViewDidFail(navigation, error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        webViewDidFail(navigation, error)
    }

    private func webViewDidFail(_ navigation: WKNavigation?, _ error: Error) {
        if loadingPage === navigation {
            loadingPage = nil
            resumeReveal(false)
        }
        let error = error as NSError
        guard error.code != NSURLErrorCancelled else {
            if !web.isLoading { stayed() }
            return
        }
        // WebKit ends the navigation with "Frame load interrupted" when it
        // hands the response over to a download.
        if downloaded && error.domain == "WebKitErrorDomain" && error.code == 102 { return stayed() }
        failure = "Couldn’t load this page. Check the address or your connection."
        failed = (error.userInfo[NSURLErrorFailingURLErrorKey] as? URL).flatMap { HelixBrowserSafety.webURL($0.absoluteString) }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        loadingPage = nil
        resumeReveal(false)
        navigation = UUID()
        pointer?.dismiss()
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
              owner == nil || (window.isOnActiveSpace && !NSApp.isHidden),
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

    private typealias KeyPair = (down: NSEvent, up: NSEvent)
    private struct Keystroke {
        let events: [KeyPair]
        let duration: Duration
    }

    private func keys(_ request: [String: Any]) throws -> Keystroke {
        let duration = try HelixWebFrames.duration(request)
        guard let list = request.screenOption("keys") else {
            return Keystroke(events: [try keyPair(request)], duration: duration)
        }
        guard request.screenOption("key") == nil, let names = list as? [String], !names.isEmpty else {
            throw HelixBrowserError("Pass one key or a nonempty keys array, not both.")
        }
        var codes = Set<UInt16>()
        let events = try names.map { name in
            var single = request
            single["key"] = name
            let pair = try keyPair(single)
            guard codes.insert(pair.down.keyCode).inserted else {
                throw HelixBrowserError("Choose distinct keys to press together.")
            }
            return pair
        }
        return Keystroke(events: events, duration: duration)
    }

    private func keyPair(_ request: [String: Any]) throws -> KeyPair {
        let key = try HelixMacEvents.key(request)
        let failure = HelixBrowserError("The browser couldn’t create that keystroke.")
        guard let window = web.window, Self.keyMonitor != nil,
              let event = CGEvent(keyboardEventSource: nil, virtualKey: key.code, keyDown: true) else { throw failure }
        event.flags = key.flags
        // Keep a named letter stable when another keyboard layout is active.
        if key.name.count == 1 && key.name.first?.isLetter == true {
            let text = key.flags.contains(.maskShift) ? key.name.uppercased() : key.name
            event.keyboardSetUnicodeString(stringLength: text.utf16.count, unicodeString: Array(text.utf16))
        }
        guard let native = NSEvent(cgEvent: event), let text = native.characters,
              let base = native.charactersIgnoringModifiers else { throw failure }
        func make(_ type: NSEvent.EventType) throws -> NSEvent {
            guard let result = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: native.modifierFlags,
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                characters: text, charactersIgnoringModifiers: base, isARepeat: false, keyCode: key.code) else { throw failure }
            return result
        }
        return try (make(.keyDown), make(.keyUp))
    }

    func cancelJavaScript() {
        guard let pendingScript else { return }
        self.pendingScript = nil
        web.callAsyncJavaScript("window.dispatchEvent(new Event(cancelEvent))",
                                arguments: ["cancelEvent": pendingScript], in: nil, in: .page,
                                completionHandler: nil)
    }

    private func javaScript(_ request: [String: Any], site: String, current: () -> Bool) async throws -> [String: Any] {
        guard let body = request["script"] as? String, !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw HelixBrowserError("Supply a JavaScript function body in script. Use return for the result.")
        }
        // Page scripts can change any control. Invalidate the isolated DOM
        // adapter's handles without giving page code access to the adapter.
        bindings = UUID()
        let id = UUID().uuidString
        pendingScript = id
        inFlightScripts += 1
        defer {
            inFlightScripts -= 1
            if pendingScript == id { pendingScript = nil }
            if !showing, inFlightScripts == 0 { live?.configuration.preferences.inactiveSchedulingPolicy = .suspend }
        }
        let source = """
        if (location.origin !== expectedOrigin) throw new Error("The selected page changed.");
        // JSON.stringify escapes half of a character, and Foundation refuses that escape.
        const encoded = reply => JSON.stringify(reply).replace(/\\\\(?:u(d[89a-f]..)|.)/g,
            (escape, half) => half ? "\\uFFFD" : escape);
        const controller = new AbortController();
        const cancel = () => controller.abort();
        window.addEventListener(cancelEvent, cancel, {once: true});
        try {
            const cancelled = new Promise((_, reject) => controller.signal.addEventListener(
                'abort', () => reject(new Error('Control ended.')), {once: true}));
            const operation = (async (args, signal) => {
                \(body)
            })(args, controller.signal);
            const value = await Promise.race([operation, cancelled]);
            return encoded({ok: true, value: value ?? null});
        } catch (error) {
            return encoded({ok: false, error: String(error)});
        } finally {
            window.removeEventListener(cancelEvent, cancel);
        }
        """
        func uncertain(_ error: String) -> [String: Any] {
            ["ok": false, "outcome_unknown": true, "error": error]
        }
        let arguments: [String: Any] = ["args": request["args"] ?? NSNull(), "expectedOrigin": site, "cancelEvent": id]
        do {
            let result = try await web.callAsyncJavaScript(source, arguments: arguments, in: nil, contentWorld: .page)
            guard current(), pendingScript == id else { return uncertain("The page changed. Check the result before retrying.") }
            guard let json = result as? String, json.utf8.count <= HelixBrowserSafety.payloadBytes,
                  let object = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else {
                return uncertain("Return a smaller JSON value from the script.")
            }
            guard object["ok"] as? Bool == true else { return uncertain(object["error"] as? String ?? "JavaScript failed.") }
            return ["ok": true, "result": object["value"] ?? NSNull()]
        } catch {
            let message = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
            return uncertain(message ?? error.localizedDescription)
        }
    }

    func pickElement() async throws -> [String: Any]? {
        try await HelixWebInspection.pick(in: web, world: world)
    }

    func stopPicking() {
        if let live { HelixWebInspection.cancel(in: live, world: world) }
    }

    func setPreview(_ value: HelixWebViewport) {
        guard value != preview else { return }
        bindings = UUID()
        comparison = nil
        pointer?.dismiss()
        preview = value
    }

    func interact(_ request: [String: Any], lease: String, active: () -> Bool) async throws -> [String: Any] {
        guard let site = origin, active(), !loading, failure == nil else {
            throw HelixBrowserError("Wait for the intended page to finish loading.")
        }
        let page = navigation
        func viewport() -> Viewport {
            Viewport(page: navigation, lease: lease, bounds: web.bounds, zoom: web.pageZoom)
        }
        func current() -> Bool { active() && page == navigation && site == origin && !loading }
        var elementLease: String { lease + page.uuidString + bindings.uuidString }
        let action = request["action"] as? String
        if action == "js" { return try await javaScript(request, site: site, current: current) }
        if action == "console" || action == "network" {
            let result = try await HelixWebDiagnostics.read(web, request: request)
            guard current() else { throw HelixBrowserError("The page changed.") }
            return result
        }
        if action == "viewport" {
            let target = try HelixWebViewport(request)
            setPreview(target)
            // In a hidden task window SwiftUI can defer layout until the next
            // display. Commit the new bounds before any dependent snapshot.
            await Task.yield()
            web.window?.contentView?.layoutSubtreeIfNeeded()
            let size = web.bounds.size
            guard current(), preview == target, target.size == nil || target.size == size,
                  try await HelixWebViewport.rendered(size, in: web),
                  current(), web.bounds.size == size, preview == target else {
                return ["ok": false, "outcome_unknown": true, "error": "Check the selected page and its viewport size."]
            }
            return ["ok": true, "width": size.width, "height": size.height, "preset": target.name]
        }
        if action == "read" || action == "snapshot" || action == "sample" {
            let delay = try HelixWebFrames.duration(request, field: "settle_ms")
            if delay > .zero {
                let source = viewport()
                try await HelixWebFrames.advance(web, for: delay) { current() && viewport() == source }
            }
        }
        let pointGesture = action == "move" || action == "drag" || (action == "click" && request.screenOption("element") == nil)
        let pointScroll = action == "scroll" && (request.screenOption("x") != nil || request.screenOption("y") != nil)
        if pointGesture || pointScroll, let captured, captured != viewport() {
            throw HelixBrowserError("The page or its size changed. Read or capture it again before using coordinates.")
        }
        if pointGesture {
            let gesture = try HelixWebGesture(request, in: web)
            bindings = UUID()
            return try await gesture.post(pointer: pointer, world: world, lease: elementLease, origin: site, current: current)
        }
        if action == "snapshot" || action == "sample" {
            // Capture the page as rendered, including WebKit's password masking.
            let source = viewport()
            let config = WKSnapshotConfiguration()
            let sample = action == "sample" ? try HelixColorSample(request, bounds: source.bounds) : nil
            let format = try HelixSnapshotFormat(request)
            config.rect = try sample?.rect ?? HelixBrowserSafety.crop(for: request, bounds: source.bounds)
            if let resolution = request.screenOption("resolution") {
                guard sample == nil, let name = resolution as? String, ["points", "native"].contains(name) else {
                    throw HelixBrowserError("Use resolution 'points' or 'native' for browser snapshots.")
                }
                if name == "points", let scale = web.window?.backingScaleFactor, scale > 1 {
                    // WebKit takes a width in view points and applies the display
                    // scale when rasterizing. Keep the crop in original points.
                    config.snapshotWidth = NSNumber(value: max(1, config.rect.width / scale))
                }
            }
            // AppKit can keep the visible occlusion bit after orderOut.
            // The document's visibility is the clock WebKit actually uses.
            var fields: [[String: Any]]?
            if hasAdapter {
                if sample == nil, request["empty_fields"] as? Bool == true, request.screenOption("rect") == nil,
                   request.screenOption("compare") == nil {
                    let query: [String: Any] = ["kind": "webkit", "action": "read", "empty_fields": true,
                                                "origin": site, "lease": elementLease]
                    let view = try? await web.callAsyncJavaScript(HelixWebFrames.advance + "return helixPage(request);",
                        arguments: ["request": query], in: nil, contentWorld: world) as? [String: Any]
                    fields = view?["elements"] as? [[String: Any]]
                } else {
                    _ = try? await web.evaluateJavaScript(HelixWebFrames.advance, in: nil, contentWorld: world)
                }
                guard current(), viewport() == source else { throw HelixBrowserError("The page changed.") }
            }
            let image = try await web.takeSnapshot(configuration: config)
            guard current(), viewport() == source,
                  let bitmap = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
                throw HelixBrowserError("The page changed. Check the selected tab.")
            }
            let shot = try await HelixSnapshotComparison.capture(bitmap, rect: config.rect, source: source,
                token: request["compare"] as? String, previous: comparison, format: format, sample: sample, active: active)
            guard current(), viewport() == source else { throw HelixBrowserError("The page changed.") }
            captured = source
            comparison = shot.comparison
            var result = shot.result
            // Optional controls must never crowd the image out of the IPC frame.
            if let fields, !fields.isEmpty, let image = result["image_base64"] as? HelixSnapshotPayload,
               let data = try? JSONSerialization.data(withJSONObject: fields),
               image.base64.count + data.count <= HelixBrowserSafety.payloadBytes {
                result["elements"] = fields
            }
            return result
        }
        guard hasAdapter else { throw HelixBrowserError("The browser interaction resource is missing. Rebuild Helix.") }
        let key = action == "key" ? try keys(request) : nil
        // No element to validate or focus. Expire the old handles locally
        // instead of asking the document to clear them over a second IPC hop.
        if let key, request.screenOption("element") == nil {
            bindings = UUID()
            return try await post(key, current: current)
        }
        var arguments: [String: Any] = ["kind": "webkit", "lease": elementLease, "origin": site]
        for key in ["action", "element", "text", "value", "label"] { arguments[key] = request[key] }
        if action == "inspect" {
            arguments["selector"] = request["selector"]
            arguments["limit"] = request["limit"]
        }
        if action == "scroll" {
            for key in ["x", "y", "dx", "dy"] { arguments[key] = request[key] }
        }
        let source = viewport()
        if action == "read" || pointScroll {
            arguments["viewport"] = ["width": source.bounds.width, "height": source.bounds.height, "zoom": source.zoom]
        }
        let frame = action == "read" ? HelixWebFrames.advance : ""
        guard var result = try await web.callAsyncJavaScript(frame + "return helixPage(request);", arguments: ["request": arguments],
            in: nil, contentWorld: world) as? [String: Any], result["ok"] is Bool
        else { throw HelixBrowserError("The page did not confirm this action.") }
        if action == "inspect", !current() || viewport() != source {
            throw HelixBrowserError("The page changed. Inspect it again.")
        }
        // A successful click can start a navigation. Reads must describe the same document.
        if action == "read" {
            guard current() else { throw HelixBrowserError("The page changed.") }
            if result["ok"] as? Bool == true {
                if result["regions"] != nil && source != viewport() {
                    throw HelixBrowserError("The page size changed. Read this tab again.")
                }
                captured = result["regions"] == nil ? nil : source
            }
        }
        if let hit = result.removeValue(forKey: "_pointer") as? [String: NSNumber],
           let x = hit["x"], let y = hit["y"], current() {
            pointer?.show(at: CGPoint(x: x.doubleValue * web.pageZoom, y: y.doubleValue * web.pageZoom),
                          click: action == "click" || action == "upload")
        } else if action == "scroll" {
            pointer?.dismiss()
        }
        if let key, result["ok"] as? Bool == true {
            return try await post(key, current: current)
        }
        return result
    }

    private func post(_ key: Keystroke, current: () -> Bool) async throws -> [String: Any] {
        guard current(), key.events.first?.down.window === web.window else {
            throw HelixBrowserError("The page changed.")
        }
        // Prepare the complete chord before posting any input. Release only
        // to this view, including on cancellation or a manual handoff.
        for event in key.events {
            Self.pageKeys.add(event.down)
            web.keyDown(with: event.down)
        }
        var interrupted = false
        if key.duration > .zero {
            do {
                try await HelixWebFrames.advance(web, for: key.duration, current: current)
            } catch { interrupted = true }
        }
        for event in key.events.reversed() {
            // The timestamp of a release must reflect the actual hold.
            let up = event.up
            let release = key.duration == .zero ? nil : NSEvent.keyEvent(with: .keyUp, location: .zero,
                modifierFlags: up.modifierFlags, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: up.windowNumber, context: nil, characters: up.characters ?? "",
                charactersIgnoringModifiers: up.charactersIgnoringModifiers ?? "", isARepeat: false, keyCode: up.keyCode)
            web.keyUp(with: release ?? up)
        }
        // WebKit queues successive key events behind the previous event's
        // acknowledgement. A dependent read can otherwise see a partial chord.
        if key.events.count > 1 && !interrupted {
            for _ in key.events.dropFirst() where current() {
                _ = try? await web.evaluateJavaScript("0", in: nil, contentWorld: .defaultClient)
            }
        }
        if interrupted {
            return ["ok": false, "outcome_unknown": true, "error": "Key hold interrupted. Check the page before retrying."]
        }
        return ["ok": true, "posted": true]
    }
}
