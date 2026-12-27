import Quartz
import SwiftUI
import UniformTypeIdentifiers
import WebKit

/// A live page out of sight is not heard.
private final class HelixLiveWebView: WKWebView {
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        // What played stays paused, and nothing starts until the page is back.
        if window == nil { pauseAllMediaPlayback(completionHandler: nil) }
        setAllMediaPlaybackSuspended(window == nil, completionHandler: nil)
    }
}

/// Tells when its window changes.
private final class HelixPreviewContent: NSView {
    var moved: () -> Void = {}
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        moved()
    }
}

/// Office-free formats Helix doesn't draw itself.
struct HelixQuickLook: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab

    @MainActor final class Viewer: NSObject, HelixRetainedViewer {
        private let holder = HelixPreviewContent(frame: NSRect(x: 0, y: 0, width: 400, height: 500))
        var content: NSView { holder }
        private var preview: QLPreviewView?
        private var revision = -1
        private var url: URL?

        override init() {
            super.init()
            holder.moved = { [weak self] in self?.moved() }
            guard let preview = QLPreviewView(frame: content.bounds, style: .normal) else { return }
            preview.autoresizingMask = [.width, .height]
            preview.shouldCloseWithWindow = false
            preview.unregisterDraggedTypes()
            content.addSubview(preview)
            self.preview = preview
        }

        func update(_ url: URL, _ latest: Int) {
            self.url = url
            guard revision != latest else { return }
            revision = latest
            preview?.previewItem = url as NSURL
            preview?.refreshPreviewItem()
        }

        /// Quick Look can't be paused, so a film or a recording is let go while
        /// its tab is away.
        private func moved() {
            guard let url, UTType(filenameExtension: url.pathExtension)?.conforms(to: .audiovisualContent) == true else { return }
            if content.window == nil { preview?.previewItem = nil }
            else if preview?.previewItem == nil { preview?.previewItem = url as NSURL }
        }

        // Where the reader is inside a preview is not available.
        func save() async -> Any? { true }
        func find(_ query: String, step: Int) async -> (count: Int, index: Int) { (0, 0) }
        func zoom(_ step: Int) {}
        func clearSelection() {}
        func commit() async {}

        func close() {
            preview?.close()
            preview = nil
            content.removeFromSuperview()
        }
    }

    func makeNSView(context: Context) -> HelixViewerHost { HelixViewerHost() }

    func updateNSView(_ host: HelixViewerHost, context: Context) {
        let viewer = tab.retained { Viewer() }
        host.show(viewer.content)
        viewer.update(tab.url, tab.revision)
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }
}

/// A live HTML file: its own nonpersistent page with read access to its folder.
struct HelixLiveHTML: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab
    let openLink: (URL) -> Void

    func makeNSView(context: Context) -> HelixViewerHost { HelixViewerHost() }

    func updateNSView(_ host: HelixViewerHost, context: Context) {
        let viewer = tab.retained { Viewer(self) }
        viewer.parent = self
        host.show(viewer.content)
        viewer.update()
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }

    @MainActor final class Viewer: NSObject, WKNavigationDelegate, HelixRetainedViewer {
        /// What an evicted page showed.
        private struct Saved {
            var scroll: [Double]
            var zoom: CGFloat
            var token: Int
        }

        var parent: HelixLiveHTML
        let content: NSView
        private let web: WKWebView
        private var restoring: Saved?
        private var revision = -1
        private var token = 0
        private var comments: [HelixComment] = []
        private let marks = HelixWebMarks()

        /// Typed words live in the page alone, so such a page is never evicted.
        private static let typing = WKUserScript(
            source: "addEventListener('input', () => { window.helixTyped = true }, true)",
            injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient)

        init(_ parent: HelixLiveHTML) {
            self.parent = parent
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            config.userContentController.addUserScript(Self.typing)
            HelixWebMarks.install(on: config.userContentController)
            web = HelixLiveWebView(frame: CGRect(x: 0, y: 0, width: 400, height: 500), configuration: config)
            content = web
            super.init()
            web.navigationDelegate = self
            web.unregisterDraggedTypes()
            web.setAccessibilityLabel(parent.tab.name)
            restoring = parent.tab.kept as? Saved
            if let restoring { (token, web.pageZoom) = (restoring.token, restoring.zoom) }
            marks.attach(web)
            parent.tab.viewer = self
            marks.selected = { [weak self] selection in self?.parent.tab.selection = selection }
        }

        func close() {
            if parent.tab.viewer === self { parent.tab.viewer = nil }
            web.stopLoading()
            // WebKit keeps the controller alive through its message handlers.
            web.configuration.userContentController.removeAllScriptMessageHandlers()
            web.removeFromSuperview()
        }

        func commit() async {}

        func save() async -> Any? {
            if let restoring { return restoring }
            guard !web.isLoading else { return nil }
            let value = try? await web.callAsyncJavaScript(
                "return window.helixTyped ? null : [scrollX, scrollY]", contentWorld: .defaultClient)
            guard let scroll = value as? [Double] else { return nil }
            return Saved(scroll: scroll, zoom: web.pageZoom, token: token)
        }

        func update() {
            let tab = parent.tab
            if revision != tab.revision {
                revision = tab.revision
                comments = []
                web.loadFileURL(tab.url, allowingReadAccessTo: tab.url.deletingLastPathComponent())
            }
            if comments != tab.comments {
                comments = tab.comments
                marks.show(comments)
            }
            if let reveal = tab.reveal, reveal.token != token, !web.isLoading {
                token = reveal.token
                if let text = HelixLocation(reveal.at).text { marks.reveal(text) }
            }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            marks.show(comments)
            if let saved = restoring {
                restoring = nil
                web.callAsyncJavaScript("scrollTo(x, y)", arguments: ["x": saved.scroll[0], "y": saved.scroll[1]],
                                        in: nil, in: .defaultClient, completionHandler: nil)
            }
            update()
            parent.tab.refreshFind(in: self)
        }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            guard let url = action.request.url else { decisionHandler(.cancel); return }
            if action.targetFrame?.isMainFrame == false { decisionHandler(.allow); return }
            if url.isFileURL, url.path == parent.tab.url.path { decisionHandler(.allow); return }
            decisionHandler(.cancel)
            // Only a click leaves the page. A script cannot open tabs.
            if action.navigationType == .linkActivated { parent.openLink(url) }
        }

        func find(_ query: String, step: Int) async -> (count: Int, index: Int) {
            guard !query.isEmpty else { return (0, 0) }
            let configuration = WKFindConfiguration()
            configuration.backwards = step < 0
            guard (try? await web.find(query, configuration: configuration))?.matchFound == true else { return (0, 0) }
            // WebKit only says whether there is a match, so they are counted apart from the page's scripts.
            let value = try? await web.callAsyncJavaScript(Self.tally, arguments: ["query": query], contentWorld: .defaultClient)
            guard let numbers = value as? [Int], numbers.count == 2, numbers[0] > 0 else { return (-1, 0) }
            return (numbers[0], numbers[1])
        }

        /// How many matches the visible text holds, and which one is selected.
        private static let tally = """
            const parts = []
            let text = '', block = null
            const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
            for (let node; (node = walker.nextNode());) {
                const element = node.parentElement
                if (element.closest('script, style, noscript, template') || !element.checkVisibility({ checkVisibilityCSS: true })) continue
                let box = element
                while (box.parentElement && getComputedStyle(box).display === 'inline') box = box.parentElement
                if (block && box !== block) text += '\\u0000'
                block = box
                parts.push([node, text.length])
                text += node.data
            }
            const words = query.replace(/[.*+?^${}()|[\\]\\\\]/g, '\\\\$&').replace(/\\s+/g, '\\\\s+')
            const found = [...text.matchAll(new RegExp(words, 'giu'))].map(match => match.index)
            const selection = getSelection()
            const range = selection.rangeCount ? selection.getRangeAt(0) : null
            const part = range && parts.find(entry => entry[0] === range.startContainer)
            return [found.length, part ? found.indexOf(part[1] + range.startOffset) + 1 : 0]
            """

        func zoom(_ step: Int) {
            web.pageZoom = step == 0 ? 1 : min(3, max(0.5, web.pageZoom + CGFloat(step) * 0.1))
        }

        func clearSelection() {
            parent.tab.selection = nil
            marks.clearSelection()
        }
    }
}

/// The source of a live HTML file, read only. Selections address lines.
struct HelixSourceView: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab
    @Environment(\.helixType) private var type

    /// 1-based lines that a character range touches.
    static func lines(of range: NSRange, in text: String) -> ClosedRange<Int> {
        let string = text as NSString
        func line(_ index: Int) -> Int {
            string.substring(to: min(index, string.length)).utf16.reduce(1) { $0 + ($1 == 10 ? 1 : 0) }
        }
        let first = line(range.location)
        return first...max(first, line(max(range.location, NSMaxRange(range) - 1)))
    }

    func makeNSView(context: Context) -> HelixViewerHost { HelixViewerHost() }

    func updateNSView(_ host: HelixViewerHost, context: Context) {
        let viewer = tab.retained { Viewer(tab) }
        host.show(viewer.content) { [weak viewer] in viewer?.restore() }
        viewer.update(size: type.size - 2)
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }

    @MainActor final class Viewer: NSObject, NSTextViewDelegate, HelixRetainedViewer {
        /// Where an evicted view was.
        private struct Saved {
            var origin: CGPoint
            var selection: NSRange
            var zoom: CGFloat
        }

        let tab: HelixDocumentTab
        let content: NSView
        private let scroll = NSTextView.scrollableTextView()
        private var restoring: Saved?
        private var revision = -1
        private var baseSize: CGFloat = 12
        private var scale: CGFloat = 1
        private var query = ""
        private var index = -1
        private var search: Task<[NSRange], Never>?

        init(_ tab: HelixDocumentTab) {
            self.tab = tab
            scroll.frame = NSRect(x: 0, y: 0, width: 400, height: 500)
            content = scroll
            super.init()
            restoring = tab.kept as? Saved
            if let restoring { scale = restoring.zoom }
            tab.viewer = self
            scroll.drawsBackground = false
            guard let text = scroll.documentView as? NSTextView else { return }
            text.isEditable = false
            text.isRichText = false
            text.drawsBackground = false
            text.textContainerInset = NSSize(width: 8, height: 8)
            text.delegate = self
            text.unregisterDraggedTypes()
            text.setAccessibilityLabel("Source of " + tab.name)
            text.setAccessibilityIdentifier("helix.document.sourceText")
        }

        func update(size: CGFloat) {
            guard let text = scroll.documentView as? NSTextView else { return }
            baseSize = size
            text.font = .monospacedSystemFont(ofSize: size * scale, weight: .regular)
            text.textColor = NSColor(Color.helixConversation)
            if revision != tab.revision {
                revision = tab.revision
                search?.cancel()
                search = nil
                let handle = try? FileHandle(forReadingFrom: tab.url)
                let data = (try? handle?.read(upToCount: 2 * 1024 * 1024)) ?? Data()
                text.string = String(decoding: data, as: UTF8.self)
                tab.refreshFind(in: self)
            }
        }

        func save() async -> Any? {
            if let restoring { return restoring }
            guard let text = scroll.documentView as? NSTextView else { return true }
            return Saved(origin: scroll.contentView.bounds.origin, selection: text.selectedRange(), zoom: scale)
        }

        func restore() {
            guard let saved = restoring, let text = scroll.documentView as? NSTextView,
                  let manager = text.layoutManager, let container = text.textContainer else { return }
            restoring = nil
            manager.ensureLayout(for: container)
            if NSMaxRange(saved.selection) <= (text.string as NSString).length { text.setSelectedRange(saved.selection) }
            scroll.contentView.scroll(to: saved.origin)
            scroll.reflectScrolledClipView(scroll.contentView)
        }

        func find(_ query: String, step: Int) async -> (count: Int, index: Int) {
            guard let text = scroll.documentView as? NSTextView else { return (0, 0) }
            if self.query != query || search == nil {
                search?.cancel()
                search = nil
                self.query = query
                index = -1
                guard !query.isEmpty else { return (0, 0) }
                // Match the displayed UTF-16 ranges off the main thread. Stepping through
                // a result must not repeatedly rescan a large source file.
                search = Task.detached(priority: .userInitiated) { [source = text.string] in
                    let string = source as NSString
                    var hits: [NSRange] = []
                    var start = 0
                    while start < string.length && !Task.isCancelled {
                        let rest = NSRange(location: start, length: string.length - start)
                        let hit = string.range(of: query, options: .caseInsensitive, range: rest)
                        guard hit.location != NSNotFound, hit.length > 0 else { break }
                        hits.append(hit)
                        start = NSMaxRange(hit)
                    }
                    return hits
                }
            }
            guard let search else { return (0, 0) }
            let hits = await search.value
            guard !search.isCancelled, !hits.isEmpty else { return (0, 0) }
            if index < 0 { index = step < 0 ? hits.count - 1 : 0 }
            else { index = (index + (step < 0 ? -1 : 1) + hits.count) % hits.count }
            text.scrollRangeToVisible(hits[index])
            text.showFindIndicator(for: hits[index])
            return (hits.count, index + 1)
        }

        func zoom(_ step: Int) {
            scale = step == 0 ? 1 : min(3, max(0.5, scale + CGFloat(step) * 0.1))
            update(size: baseSize)
        }

        func clearSelection() {
            if let text = scroll.documentView as? NSTextView {
                text.setSelectedRange(NSRange(location: text.selectedRange().location, length: 0))
            }
        }

        func close() {
            search?.cancel()
            if tab.viewer === self { tab.viewer = nil }
            content.removeFromSuperview()
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let text = notification.object as? NSTextView, let manager = text.layoutManager,
                  let container = text.textContainer, let scroll = text.enclosingScrollView else { return }
            let range = text.selectedRange()
            guard range.length > 0 else { tab.selection = nil; return }
            let glyphs = manager.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
            var rect = manager.boundingRect(forGlyphRange: glyphs, in: container)
            rect = rect.offsetBy(dx: text.textContainerOrigin.x, dy: text.textContainerOrigin.y)
            let local = scroll.convert(rect, from: text)
            let top = scroll.isFlipped ? local.minY : scroll.bounds.height - local.maxY
            let lines = HelixSourceView.lines(of: range, in: text.string)
            let at = lines.count == 1 ? "line=\(lines.lowerBound)" : "line=\(lines.lowerBound)-\(lines.upperBound)"
            tab.selection = HelixSelection(at: at, text: (text.string as NSString).substring(with: range),
                                           rect: CGRect(x: local.minX, y: top, width: local.width, height: local.height))
        }
    }
}
