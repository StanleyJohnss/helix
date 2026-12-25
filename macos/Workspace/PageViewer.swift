import SwiftUI
import UniformTypeIdentifiers
import WebKit

/// `helix-media://viewer/…` serves the app's page, `helix-media://document/…`
/// one document's media. Nothing else is reachable from the page.
final class HelixMediaScheme: NSObject, WKURLSchemeHandler {
    private let viewer: URL?
    private let media: () -> URL?
    /// An image document is served under its own name.
    private let image: URL?

    init(viewer: URL?, image: URL?, media: @escaping () -> URL?) {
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

/// The app's colors as the page's CSS.
@MainActor enum HelixViewerTheme {
    static func values(dark: Bool, contrast: Bool, reduceMotion: Bool, size: CGFloat) -> [String: Any] {
        let name: NSAppearance.Name = dark ? (contrast ? .accessibilityHighContrastDarkAqua : .darkAqua)
            : (contrast ? .accessibilityHighContrastAqua : .aqua)
        var result: [String: Any] = ["dark": dark, "contrast": contrast, "reduceMotion": reduceMotion, "size": Double(size)]
        let colors = HelixStyle.current.colors
        let table: [(String, Color)] = [
            ("canvas", colors.canvas), ("sidebar", colors.sidebar), ("surface", colors.surface), ("ink", colors.ink),
            ("output", colors.output), ("muted", colors.muted), ("faint", colors.faint), ("line", colors.line),
            ("hover", colors.hover), ("selection", colors.selection), ("tint", colors.tint), ("mint", colors.mint),
            ("azure", colors.azure), ("rose", colors.rose), ("moss", colors.moss), ("amber", colors.amber),
            ("bad", colors.bad), ("iris", colors.iris), ("accentText", colors.accentText),
            ("syntaxString", colors.syntaxString), ("syntaxLiteral", colors.syntaxLiteral),
            ("syntaxKeyword", colors.syntaxKeyword), ("syntaxName", colors.syntaxName)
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
    weak var owner: HelixPageViewer?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        MainActor.assumeIsolated {
            if let body = message.body as? [String: Any] { owner?.receive(body) }
        }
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
        let page = tab.retained { HelixPageViewer(tab) }
        page.workspace = workspace
        page.openLink = openLink
        page.comment = comment
        host.show(page.content)
        page.update(theme)
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }

    /// No request may leave the Mac. Only the two scheme hosts load.
    static let rules = """
    [{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^helix-media:"},"action":{"type":"ignore-previous-rules"}},
     {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
     {"trigger":{"url-filter":"^blob:"},"action":{"type":"ignore-previous-rules"}}]
    """
}

/// One web view per tab. It outlives the SwiftUI views so the page keeps its
/// scroll, sheet, selection and half typed edit while another tab is shown.
@MainActor final class HelixPageViewer: NSObject, WKNavigationDelegate, HelixRetainedViewer {
    /// What an evicted page showed, as the page itself describes it.
    private struct Saved {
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
    private var web: WKWebView?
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

    private unowned let tab: HelixDocumentTab

    init(_ tab: HelixDocumentTab) {
        self.tab = tab
        super.init()
        restoring = tab.kept as? Saved
        if let restoring { (scale, token) = (restoring.scale, restoring.token) }
        let web = make()
        web.frame = content.bounds
        web.autoresizingMask = [.width, .height]
        content.addSubview(web)
        self.web = web
        tab.viewer = self
    }

    private func make() -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let messages = HelixViewerMessages()
        messages.owner = self
        config.userContentController.add(messages, name: "workspace")
        let scheme = HelixMediaScheme(
            viewer: Bundle.main.resourceURL?.appendingPathComponent("Viewer", isDirectory: true),
            image: tab.kind == .image ? tab.url : nil,
            media: { [weak tab] in MainActor.assumeIsolated { tab?.mediaFolder } })
        config.setURLSchemeHandler(scheme, forURLScheme: "helix-media")
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 400, height: 500), configuration: config)
        view.navigationDelegate = self
        view.underPageBackgroundColor = NSColor(Color.helixSidebar)
        view.setValue(false, forKey: "drawsBackground")
        view.unregisterDraggedTypes()
        view.setAccessibilityLabel(tab.name)
        // Load only once the block list is in place.
        WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "helix-viewer", encodedContentRuleList: HelixPageContainer.rules) { [weak self] list, _ in
            guard let self, let web = self.web else { return }
            guard let list else {
                self.tab.notice = "Helix couldn’t prepare the viewer."
                return
            }
            web.configuration.userContentController.add(list)
            web.load(URLRequest(url: URL(string: "helix-media://viewer/index.html")!))
        }
        return view
    }

    func close() {
        web?.configuration.userContentController.removeScriptMessageHandler(forName: "workspace")
        web?.stopLoading()
        web?.removeFromSuperview()
        web = nil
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
            var options: [String: Any] = ["theme": theme, "editable": tab.editable,
                                          "comments": tab.comments.map(\.wire), "version": tab.shown,
                                          "load": tab.nextLoad(), "pictures": tab.pictures]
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
            call("workspace.show(at)", ["at": reveal.at])
        }
    }

    private var cropped: (at: String, revision: Int, png: Data?)?

    /// The picked part of an image, to travel with the question about it.
    private func picture(of at: String) -> Data? {
        guard tab.kind == .image, let area = HelixLocation(at).rect else { return nil }
        if cropped?.at != at || cropped?.revision != tab.revision {
            cropped = (at, tab.revision, Self.crop(tab.url, to: area))
        }
        return cropped?.png
    }

    /// `area` is in fractions of the picture as it is shown, turned upright.
    static func crop(_ file: URL, to area: CGRect) -> Data? {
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
        case "selection":
            if let at = message["at"] as? String, let rect = Self.rect(message["rect"]) {
                tab.selection = HelixSelection(at: at, text: message.string("text"), rect: rect, image: picture(of: at))
            } else {
                tab.selection = nil
            }
        case "menu":
            if let at = message["at"] as? String, let rect = Self.rect(message["rect"]) {
                let selection = HelixSelection(at: at, text: message.string("text"), rect: rect, image: picture(of: at))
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
        case "link":
            if let url = URL(string: message.string("url")),
               ["http", "https", "helix-doc"].contains(url.scheme?.lowercased() ?? "") { openLink(url) }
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
            workspace.ask(HelixContext(path: tab.path, title: tab.name, at: selection.at, quote: selection.text), selection.image)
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

    func clearSelection() {
        tab.selection = nil
        call("getSelection().removeAllRanges()", [:])
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url
        decisionHandler(url?.scheme == "helix-media" && url?.host == "viewer" ? .allow : .cancel)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        ready = false
        webView.reload()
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
