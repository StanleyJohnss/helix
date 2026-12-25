import Quartz
import SwiftUI
import WebKit

/// Office-free formats Helix doesn't draw itself.
struct HelixQuickLook: NSViewRepresentable {
    let url: URL
    let revision: Int

    @MainActor final class Coordinator { var revision = -1 }
    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSView {
        let container = NSView()
        guard let preview = QLPreviewView(frame: .zero, style: .normal) else { return container }
        preview.autoresizingMask = [.width, .height]
        preview.shouldCloseWithWindow = false
        preview.unregisterDraggedTypes()
        container.addSubview(preview)
        return container
    }

    func updateNSView(_ view: NSView, context: Context) {
        guard let preview = view.subviews.first as? QLPreviewView else { return }
        if context.coordinator.revision != revision {
            context.coordinator.revision = revision
            preview.previewItem = url as NSURL
            preview.refreshPreviewItem()
        }
    }

    static func dismantleNSView(_ view: NSView, coordinator: Coordinator) {
        (view.subviews.first as? QLPreviewView)?.close()
    }
}

/// A live HTML file: its own nonpersistent page with read access to its folder.
struct HelixLiveHTML: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab
    let openLink: (URL) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        HelixWebMarks.install(on: config.userContentController)
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 400, height: 500), configuration: config)
        web.navigationDelegate = context.coordinator
        web.unregisterDraggedTypes()
        web.setAccessibilityLabel(tab.name)
        context.coordinator.attach(web)
        return web
    }

    func updateNSView(_ web: WKWebView, context: Context) {
        context.coordinator.parent = self
        context.coordinator.update()
    }

    static func dismantleNSView(_ web: WKWebView, coordinator: Coordinator) { coordinator.close() }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, HelixDocumentViewer {
        var parent: HelixLiveHTML
        private weak var web: WKWebView?
        private var revision = -1
        private var token = 0
        private var comments: [HelixComment] = []
        private let marks = HelixWebMarks()

        init(_ parent: HelixLiveHTML) { self.parent = parent }

        func attach(_ web: WKWebView) {
            self.web = web
            marks.attach(web)
            parent.tab.viewer = self
            marks.selected = { [weak self] selection in self?.parent.tab.selection = selection }
        }

        func close() {
            if parent.tab.viewer === self { parent.tab.viewer = nil }
        }

        func update() {
            guard let web else { return }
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
            update()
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
            guard !query.isEmpty, let web else { return (0, 0) }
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
            guard let web else { return }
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

    func makeCoordinator() -> Coordinator { Coordinator(tab) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.drawsBackground = false
        guard let text = scroll.documentView as? NSTextView else { return scroll }
        text.isEditable = false
        text.isRichText = false
        text.drawsBackground = false
        text.textContainerInset = NSSize(width: 8, height: 8)
        text.delegate = context.coordinator
        text.unregisterDraggedTypes()
        text.setAccessibilityLabel("Source of " + tab.name)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let text = scroll.documentView as? NSTextView else { return }
        text.font = .monospacedSystemFont(ofSize: type.size - 2, weight: .regular)
        text.textColor = NSColor(Color.helixConversation)
        if context.coordinator.revision != tab.revision {
            context.coordinator.revision = tab.revision
            let handle = try? FileHandle(forReadingFrom: tab.url)
            let data = (try? handle?.read(upToCount: 2 * 1024 * 1024)) ?? Data()
            text.string = String(decoding: data, as: UTF8.self)
        }
    }

    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        let tab: HelixDocumentTab
        var revision = -1
        init(_ tab: HelixDocumentTab) { self.tab = tab }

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
