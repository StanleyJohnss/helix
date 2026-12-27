import SwiftUI
import UniformTypeIdentifiers
import WebKit

/// `helix-media://viewer/…` serves the app's page, `helix-media://document/…`
/// one document's media. Nothing else is reachable from the page.
final class HelixMediaScheme: NSObject, WKURLSchemeHandler {
    private let viewer: URL?
    private let media: () -> URL?
    /// An image document is served under its own name.
    var image: URL?

    init(viewer: URL?, image: URL? = nil, media: @escaping () -> URL?) {
        self.viewer = viewer
        self.image = image
        self.media = media
    }

    static func file(_ url: URL, viewer: URL?, media: URL?, image: URL?) -> URL? {
        let name = String(url.path.dropFirst())
        guard !name.isEmpty else { return nil }
        let root: URL?
        switch url.host {
        case "viewer":
            guard ["html", "css", "js"].contains(url.pathExtension.lowercased()) else { return nil }
            root = viewer
        case "document":
            if let image, name == image.lastPathComponent { return image }
            guard !name.contains("/") else { return nil }
            root = media
        default:
            return nil
        }
        guard let root else { return nil }
        let base = root.resolvingSymlinksInPath().standardizedFileURL
        let file = base.appendingPathComponent(name).resolvingSymlinksInPath().standardizedFileURL
        return file.path.hasPrefix(base.path + "/") ? file : nil
    }

    static func type(_ file: URL) -> String {
        switch file.pathExtension.lowercased() {
        case "html": return "text/html"
        case "css": return "text/css"
        case "js", "mjs": return "text/javascript"
        case let other: return UTType(filenameExtension: other)?.preferredMIMEType ?? "application/octet-stream"
        }
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard let url = task.request.url,
              let file = Self.file(url, viewer: viewer, media: media(), image: image),
              let data = try? Data(contentsOf: file, options: .mappedIfSafe) else {
            task.didFailWithError(CocoaError(.fileNoSuchFile))
            return
        }
        var headers = ["Content-Type": Self.type(file), "Content-Length": String(data.count)]
        if ["text/html", "text/css", "text/javascript"].contains(headers["Content-Type"]) {
            headers["Content-Type"]! += "; charset=utf-8"
        }
        task.didReceive(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

/// Colors and font families for the viewer's CSS.
@MainActor enum HelixViewerTheme {
    static func values(dark: Bool, contrast: Bool, reduceMotion: Bool, size: CGFloat,
                       style: HelixStyle = .current) -> [String: Any] {
        let name: NSAppearance.Name = dark ? (contrast ? .accessibilityHighContrastDarkAqua : .darkAqua)
            : (contrast ? .accessibilityHighContrastAqua : .aqua)
        var result: [String: Any] = ["dark": dark, "contrast": contrast, "reduceMotion": reduceMotion, "size": Double(size)]
        // Setting the empty string clears an old family on a reused web view.
        func family(_ face: String?) -> String {
            guard let face else { return "" }
            let escaped = face.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
            return "\"\(escaped)\""
        }
        result["textFace"] = family(style.textFace)
        result["monoFace"] = family(style.monoFace)
        let colors = style.colors
        let table: [(String, Color)] = [
            ("canvas", colors.canvas), ("sidebar", colors.sidebar), ("surface", colors.surface), ("ink", colors.ink),
            ("well", colors.well), ("frame", colors.frame),
            ("output", colors.output), ("muted", colors.muted), ("faint", colors.faint), ("line", colors.line),
            ("hover", colors.hover), ("selection", colors.selection), ("tint", colors.tint), ("mint", colors.mint),
            ("azure", colors.azure), ("rose", colors.rose), ("moss", colors.moss), ("amber", colors.amber),
            ("bad", colors.bad), ("iris", colors.iris), ("accentText", colors.accentText),
            ("syntaxString", colors.syntaxString), ("syntaxLiteral", colors.syntaxLiteral),
            ("syntaxKeyword", colors.syntaxKeyword), ("syntaxName", colors.syntaxName), ("syntaxRemoved", colors.syntaxRemoved)
        ]
        NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
            for (key, color) in table {
                guard let tone = NSColor(color).usingColorSpace(.sRGB) else { continue }
                result[key] = String(format: "rgba(%d,%d,%d,%.3f)", Int((tone.redComponent * 255).rounded()),
                                     Int((tone.greenComponent * 255).rounded()),
                                     Int((tone.blueComponent * 255).rounded()), tone.alphaComponent)
            }
        }
        return result
    }
}

private final class HelixViewerMessages: NSObject, WKScriptMessageHandler {
    weak var owner: HelixViewerPage?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        MainActor.assumeIsolated {
            if let body = message.body as? [String: Any] { owner?.receive(body) }
        }
    }
}

/// A web view with the viewer in it. It shows one tab at a time, and can be
/// emptied to show another without starting a new WebContent process.
@MainActor final class HelixViewerPage: NSObject, WKNavigationDelegate {
    let web: WKWebView
    private let scheme: HelixMediaScheme
    private static var cached: (rules: String, list: WKContentRuleList)?
    private static var compiling: [String: [(WKContentRuleList?) -> Void]] = [:]

    /// Share a compilation across simultaneous opens. Failed compilations
    /// must still fail closed, and a later open must be able to retry.
    private static func rules(_ done: @escaping (WKContentRuleList?) -> Void) {
        let rules = HelixPageContainer.rules
        if let cached, cached.rules == rules { return done(cached.list) }
        compiling[rules, default: []].append(done)
        guard compiling[rules]?.count == 1 else { return }
        WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "helix-viewer", encodedContentRuleList: rules) { list, _ in
            if let list { cached = (rules, list) }
            let waiting = compiling.removeValue(forKey: rules) ?? []
            waiting.forEach { $0(list) }
        }
    }

    private weak var owner: HelixPageViewer?
    /// The script has said it is there since the page was last loaded.
    private(set) var ready = false
    /// It could not be prepared and will stay empty.
    private(set) var failed = false

    override init() {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let messages = HelixViewerMessages()
        config.userContentController.add(messages, name: "workspace")
        weak var page: HelixViewerPage?
        scheme = HelixMediaScheme(
            viewer: Bundle.main.resourceURL?.appendingPathComponent("Viewer", isDirectory: true),
            media: { MainActor.assumeIsolated { page?.owner?.mediaFolder } })
        config.setURLSchemeHandler(scheme, forURLScheme: "helix-media")
        web = WKWebView(frame: CGRect(x: 0, y: 0, width: 400, height: 500), configuration: config)
        super.init()
        page = self
        messages.owner = self
        web.navigationDelegate = self
        web.setValue(false, forKey: "drawsBackground")
        web.unregisterDraggedTypes()
        // Load only once the block list is in place.
        Self.rules { [weak self] list in
            guard let self else { return }
            guard let list else {
                self.failed = true
                self.owner?.failed()
                return
            }
            self.web.configuration.userContentController.add(list)
            self.web.load(URLRequest(url: URL(string: "helix-media://viewer/index.html")!))
        }
    }

    func serve(_ owner: HelixPageViewer, label: String, image: URL?) {
        self.owner = owner
        scheme.image = image
        web.underPageBackgroundColor = NSColor(Color.helixSidebar)
        web.setAccessibilityLabel(label)
    }

    /// Takes the last tab's document out. Nothing the old page still says is heard.
    func empty() {
        owner = nil
        scheme.image = nil
        ready = false
        web.removeFromSuperview()
        web.setAccessibilityLabel(nil)
        web.reload()
    }

    func close() {
        owner = nil
        web.configuration.userContentController.removeScriptMessageHandler(forName: "workspace")
        web.stopLoading()
        web.removeFromSuperview()
    }

    func receive(_ message: [String: Any]) {
        if message.string("type") == "ready" { ready = true }
        if ready { owner?.receive(message) }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url
        decisionHandler(url?.scheme == "helix-media" && url?.host == "viewer" ? .allow : .cancel)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        ready = false
        owner?.lost()
        webView.reload()
    }
}

/// The page tabs' web views that are not in use, loaded and waiting, so that a
/// tab opens by sending only its document. One is made ahead; a second stays
/// when it comes free, because dropping another kind of tab brings none back.
@MainActor final class HelixViewerPages {
    private(set) var spares: [HelixViewerPage] = []
    private var warming: Task<Void, Never>?
    /// Off while the Mac is short of memory.
    var keeps = true { didSet { if !keeps { drop() } } }
    /// The size the last viewer had, so a page is laid out before it is shown.
    var size = NSSize(width: 400, height: 500)
    static let limit = 2

    /// One that failed makes way for a new try, whose owner hears how it goes.
    private func sweep() {
        for page in spares where page.failed { page.close() }
        spares.removeAll(where: \.failed)
    }

    func take() -> HelixViewerPage {
        sweep()
        guard let index = spares.firstIndex(where: \.ready) ?? spares.indices.last else { return HelixViewerPage() }
        return spares.remove(at: index)
    }

    func give(_ page: HelixViewerPage) {
        guard keeps, page.ready else { return page.close() }
        // One that has not loaded yet makes way.
        if spares.count == Self.limit, let index = spares.firstIndex(where: { !$0.ready }) { spares.remove(at: index).close() }
        guard spares.count < Self.limit else { return page.close() }
        page.empty()
        spares.append(page)
    }

    func prepare() {
        sweep()
        guard keeps, spares.isEmpty else { return }
        guard warming == nil else { return }
        // Let the requested viewer load first. A rapid switch or close should
        // not start a speculative WebContent process for each short visit.
        warming = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(350)) } catch { return }
            guard !Task.isCancelled, let self else { return }
            warming = nil
            sweep()
            guard keeps, spares.isEmpty else { return }
            let page = HelixViewerPage()
            page.web.setFrameSize(size)
            spares.append(page)
        }
    }

    func drop() {
        warming?.cancel()
        warming = nil
        spares.forEach { $0.close() }
        spares = []
    }
}

struct HelixPageContainer: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab
    let workspace: HelixWorkspace
    let openLink: (URL) -> Void
    let comment: (HelixSelection) -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.helixType) private var type

    private var theme: [String: Any] {
        HelixViewerTheme.values(dark: scheme == .dark, contrast: contrast == .increased,
                                reduceMotion: reduceMotion, size: type.size)
    }

    func makeNSView(context: Context) -> HelixViewerHost { HelixViewerHost() }

    func updateNSView(_ host: HelixViewerHost, context: Context) {
        let page = tab.retained { HelixPageViewer(tab, pages: workspace.pages) }
        page.workspace = workspace
        page.openLink = openLink
        page.comment = comment
        host.show(page.content)
        page.update(theme)
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }

    /// No request may leave the Mac. Only the two scheme hosts load.
    static var rules = """
    [{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^helix-media:"},"action":{"type":"ignore-previous-rules"}},
     {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
     {"trigger":{"url-filter":"^blob:"},"action":{"type":"ignore-previous-rules"}}]
    """
}

/// One viewer per tab. It outlives the SwiftUI views so the page keeps its
/// scroll, sheet, selection and half typed edit while another tab is shown.
@MainActor final class HelixPageViewer: NSObject, HelixRetainedViewer {
    /// What an evicted page showed, as the page itself describes it.
    struct Saved {
        var page: [String: Any]
        var scale: Double
        var token: Int
    }

    let content: NSView = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 500))
    /// What an earlier page of this tab showed, until this one has it.
    private var restoring: Saved?
    var workspace: HelixWorkspace?
    var openLink: (URL) -> Void = { _ in }
    var comment: (HelixSelection) -> Void = { _ in }
    private var page: HelixViewerPage?
    private var web: WKWebView? { page?.web }
    private let pages: HelixViewerPages
    var mediaFolder: URL? { tab.mediaFolder }
    private var loaded = false
    private var ready = false
    private var revision = -1
    private var comments: [HelixComment] = []
    private var changes: [String]?
    private var token = 0
    /// The failed saves the page has been redrawn after.
    private var redrawn = 0
    private var sent: NSDictionary?
    private var theme: [String: Any] = [:]
    private var scale = 1.0
    private var data: HelixDataRequests?
    private var dataLoad = 0

    private unowned let tab: HelixDocumentTab

    init(_ tab: HelixDocumentTab, pages: HelixViewerPages) {
        self.tab = tab
        self.pages = pages
        super.init()
        restoring = tab.kept as? Saved
        if let restoring { (scale, token) = (restoring.scale, restoring.token) }
        let page = pages.take()
        self.page = page
        page.serve(self, label: tab.name, image: tab.kind == .image ? tab.url : nil)
        content.setFrameSize(pages.size)
        page.web.frame = content.bounds
        page.web.autoresizingMask = [.width, .height]
        content.addSubview(page.web)
        tab.viewer = self
        // The failure may have come before there was anyone to tell.
        if page.failed { DispatchQueue.main.async { [weak self] in self?.failed() } }
        // A page that was waiting has already said so. Hear it once the views are in place.
        if page.ready {
            DispatchQueue.main.async { [weak self] in
                // Not if its process has died meanwhile.
                if self?.page?.ready == true { self?.page?.receive(["type": "ready"]) }
            }
        }
    }

    func close() {
        data?.cancelAll()
        page?.close()
        page = nil
    }

    /// Leaves the web view for the next tab.
    func recycle() {
        guard let page else { return }
        data?.cancelAll()
        pages.size = content.frame.size
        self.page = nil
        ready = false
        pages.give(page)
    }

    func failed() { tab.notice = "Helix couldn’t prepare the viewer." }
    func lost() {
        data?.cancelAll()
        ready = false
    }

    /// Applies a pending edit and returns once it has arrived. A page that is
    /// stuck must not hold up closing a tab or quitting.
    func commit() async {
        guard ready else { return }
        _ = await ask("workspace.commit()")
    }

    /// The script's answer, or nil when the page gives none in time.
    private func ask(_ source: String) async -> Any? {
        guard let web else { return nil }
        return await withCheckedContinuation { (done: CheckedContinuation<Any?, Never>) in
            var waiting: CheckedContinuation<Any?, Never>? = done
            let finish: @MainActor (Any?) -> Void = { answer in
                waiting?.resume(returning: answer)
                waiting = nil
            }
            web.callAsyncJavaScript(source, arguments: [:], in: nil, in: .page) { result in
                MainActor.assumeIsolated { finish(try? result.get()) }
            }
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(2))
                finish(nil)
            }
        }
    }

    func save() async -> Any? {
        // A page that has shown nothing yet has nothing to lose.
        guard loaded else { return restoring ?? Saved(page: [:], scale: scale, token: token) }
        guard let page = await ask("return workspace.snapshot()") as? [String: Any] else { return nil }
        return Saved(page: page, scale: scale, token: token)
    }

    private func call(_ source: String, _ arguments: [String: Any]) {
        web?.callAsyncJavaScript(source, arguments: arguments, in: nil, in: .page, completionHandler: nil)
    }

    func update(_ theme: [String: Any]) {
        self.theme = theme
        guard ready, let model = tab.model else { return }
        let places = tab.review?.places
        if revision != tab.revision {
            revision = tab.revision
            data?.cancelAll()
            let load = tab.nextLoad()
            data = tab.dataStudio ? HelixDataRequests() : nil
            dataLoad = load
            var options: [String: Any] = ["theme": theme, "editable": tab.editable,
                                          "comments": tab.comments.map(\.wire), "version": tab.shown,
                                          "load": load, "pictures": tab.pictures]
            if redrawn != tab.failures {
                redrawn = tab.failures
                options["reset"] = true
            }
            if let restoring, !restoring.page.isEmpty {
                options["saved"] = restoring.page
                options["scale"] = restoring.scale
            }
            if let reveal = tab.reveal, reveal.token != token {
                options["at"] = reveal.at
                if reveal.source { options["source"] = true }
            } else if !loaded && options["saved"] == nil && !tab.location.isEmpty {
                // A restored position is where the reader was, not a request for the source.
                options["at"] = tab.location
                options["source"] = false
            }
            call("workspace.load(model, options)", ["model": model, "options": options])
            let restored = options["saved"] != nil
            restoring = nil
            loaded = true
            sent = theme as NSDictionary
            comments = tab.comments
            changes = nil
            token = tab.reveal?.token ?? 0
            if let review = tab.review {
                changes = review.places
                call("workspace.changes(list)", ["list": review.differences])
            }
            if scale != 1 && !restored { call("workspace.zoom(scale)", ["scale": scale]) }
            return
        }
        if sent != theme as NSDictionary {
            sent = theme as NSDictionary
            call("workspace.theme(theme)", ["theme": theme])
        }
        if comments != tab.comments {
            comments = tab.comments
            call("workspace.comments(list)", ["list": comments.map(\.wire)])
        }
        if changes != places {
            changes = places
            call("workspace.changes(list)", ["list": tab.review?.differences ?? []])
        }
        if let reveal = tab.reveal, reveal.token != token {
            token = reveal.token
            call("workspace.show(at, source)", ["at": reveal.at, "source": reveal.source])
        }
    }

    private func makeSelection(_ at: String, _ text: String, _ rect: CGRect) -> HelixSelection {
        var selection = HelixSelection(at: at, text: text, rect: rect)
        if tab.kind == .image, let area = HelixLocation(at).rect {
            selection.area = .image(area)
            selection.revision = tab.revision
        }
        return selection
    }

    /// `area` is in fractions of the picture as it is shown, turned upright.
    nonisolated static func crop(_ file: URL, to area: CGRect) -> Data? {
        let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                        kCGImageSourceCreateThumbnailWithTransform: true,
                                        kCGImageSourceThumbnailMaxPixelSize: 4096]
        guard let source = CGImageSourceCreateWithURL(file as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let part = CGRect(x: area.minX * CGFloat(image.width), y: area.minY * CGFloat(image.height),
                          width: area.width * CGFloat(image.width), height: area.height * CGFloat(image.height)).integral
        return image.cropping(to: part).flatMap { NSBitmapImageRep(cgImage: $0).representation(using: .png, properties: [:]) }
    }

    static func rect(_ value: Any?) -> CGRect? {
        guard let value = value as? [String: Any] else { return nil }
        func number(_ key: String) -> CGFloat { CGFloat((value[key] as? NSNumber)?.doubleValue ?? 0) }
        return CGRect(x: number("x"), y: number("y"), width: number("w"), height: number("h"))
    }

    func receive(_ message: [String: Any]) {
        switch message.string("type") {
        case "ready":
            ready = true
            loaded = false
            revision = -1
            tab.typing = false
            update(theme)
        case "data", "dataCancel":
            guard ready, tab.dataStudio, tab.revision == revision, message.number("load") == dataLoad else { return }
            data?.receive(message, tab: tab, workspace: workspace) { [weak self] response in
                self?.call("workspace.data(response)", ["response": response])
            }
        case "selection":
            if let at = message["at"] as? String, let rect = Self.rect(message["rect"]) {
                tab.selection = makeSelection(at, message.string("text"), rect)
            } else {
                tab.selection = nil
            }
        case "menu":
            if let at = message["at"] as? String, let rect = Self.rect(message["rect"]) {
                let selection = makeSelection(at, message.string("text"), rect)
                tab.selection = selection
                menu(selection)
            }
        case "edit":
            let changes = message.rows("changes")
            if changes.isEmpty && message.flag("undo") { Task { await tab.undo() } }
            else { tab.edit(changes, from: message["version"] as? String, load: (message["load"] as? NSNumber)?.intValue) }
        case "notice":
            tab.notice = String(message.string("text").prefix(300))
        case "editing":
            tab.typing = message.flag("on")
        case "copy":
            if let load = (message["load"] as? NSNumber)?.intValue {
                guard tab.dataStudio, load == dataLoad, workspace?.selected === tab, revision == tab.revision else { return }
            }
            HelixFormat.copy(message.string("text"))
        case "comment":
            tab.openComment = message.string("id")
        case "cells":
            let sheet = message.string("sheet")
            let from = Int(message.number("from")), to = Int(message.number("to"))
            Task {
                var payload = await tab.cells(sheet: sheet, from: from, to: to) ?? ["failed": from]
                payload["load"] = message["load"]
                call("workspace.cells(sheet, payload)", ["sheet": sheet, "payload": payload])
            }
        case "found":
            tab.setFound(count: Int(message.number("count")), index: Int(message.number("index")))
        case "position":
            tab.location = message.string("at")
            tab.position = message.string("label")
            tab.canEditSource = message.flag("canEditSource")
        case "link":
            guard let url = URL(string: message.string("url")) else { return }
            if tab.model?.flag("markdown") == true,
               let address = HelixDocumentAddress(url: url, roots: [tab.url.deletingLastPathComponent().path]) {
                openLink(address.url)
            } else if ["http", "https", "helix-doc"].contains(url.scheme?.lowercased() ?? "") {
                openLink(url)
            }
        case "change":
            tab.changeSeen(Int(message.number("index")))
        default:
            break
        }
    }

    private func menu(_ selection: HelixSelection) {
        guard let web, let workspace else { return }
        let menu = NSMenu()
        let tab = self.tab, comment = self.comment
        menu.addItem(HelixMenuItem("Ask Astra") {
            workspace.ask(HelixContext(path: tab.path, title: tab.name, at: selection.at, quote: selection.text), tab.picture(for: selection))
        })
        menu.addItem(HelixMenuItem("Comment") { comment(selection) })
        menu.addItem(HelixMenuItem("Copy") { HelixFormat.copy(selection.text) })
        let y = web.isFlipped ? selection.rect.maxY : web.bounds.height - selection.rect.maxY
        menu.popUp(positioning: nil, at: NSPoint(x: selection.rect.minX, y: y), in: web)
    }

    func find(_ query: String, step: Int) async -> (count: Int, index: Int) {
        guard ready, let value = try? await web?.callAsyncJavaScript(
            "return workspace.find(query, step)", arguments: ["query": query, "step": step], contentWorld: .page),
              let result = value as? [String: Any] else { return (0, 0) }
        return (Int(result.number("count")), Int(result.number("index")))
    }

    func zoom(_ step: Int) {
        scale = step == 0 ? 1 : min(3, max(0.5, ((scale + Double(step) * 0.1) * 10).rounded() / 10))
        call("workspace.zoom(scale)", ["scale": scale])
    }

    func focusSource() {
        guard ready, let web else { return }
        web.window?.makeFirstResponder(web)
        call("workspace.focusSource()", [:])
    }

    func focusDataFilter() {
        call("workspace.focusDataFilter()", [:])
    }

    func clearSelection() {
        tab.selection = nil
        call("getSelection().removeAllRanges()", [:])
    }
}

/// A menu item that carries its own action.
final class HelixMenuItem: NSMenuItem {
    private var run: (() -> Void)?

    init(_ title: String, _ run: @escaping () -> Void) {
        self.run = run
        super.init(title: title, action: #selector(choose), keyEquivalent: "")
        target = self
    }

    required init(coder: NSCoder) { fatalError("init(coder:) is not used") }

    @objc private func choose() { run?() }
}
