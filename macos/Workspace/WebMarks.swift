import Combine
import SwiftUI
import WebKit

/// Selection, comment places and quotes on a web page. Its script runs in an
/// isolated world, only reads the page and draws nothing into it.
@MainActor final class HelixWebMarks: ObservableObject {
    struct Mark: Equatable {
        let id: String
        let rect: CGRect
    }

    @Published var selection: HelixSelection?
    @Published private(set) var marks: [Mark] = []
    var selected: (HelixSelection?) -> Void = { _ in }
    private(set) var edited = false
    private weak var web: WKWebView?
    private var shown: [[String: Any]] = []

    static let world = WKContentWorld.world(name: "org.helix.desktop.page")
    private static let handler = "helixMarks"

    /// Popups share their opener's controller, so one router serves every page.
    private final class Router: NSObject, WKScriptMessageHandler {
        let pages = NSMapTable<WKWebView, HelixWebMarks>.weakToWeakObjects()
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            MainActor.assumeIsolated {
                guard let web = message.webView,
                      let body = message.body as? [String: Any] else { return }
                if body["type"] as? String == "edited" {
                    pages.object(forKey: web)?.edited = true
                } else if message.frameInfo.isMainFrame {
                    pages.object(forKey: web)?.receive(body)
                }
            }
        }
    }
    private static let router = Router()

    /// WebKit keeps a controller alive through its message handlers, so the last
    /// page that uses one removes them.
    private final class Hold {
        private let controller: WKUserContentController
        init(_ controller: WKUserContentController) { self.controller = controller }
        deinit {
            let controller = controller
            DispatchQueue.main.async { controller.removeAllScriptMessageHandlers() }
        }
    }
    private static let holds = NSMapTable<WKUserContentController, Hold>.weakToWeakObjects()
    private var hold: Hold?

    static func install(on controller: WKUserContentController) {
        controller.add(router, contentWorld: world, name: handler)
        // Any frame can hold a draft. Record only the fact of a change.
        let edits = """
        (() => {
            let edited = false;
            function changed() {
                if (edited) return;
                edited = true;
                window.webkit.messageHandlers.helixMarks.postMessage({type:'edited'});
            }
            for (const name of ['input', 'change', 'drop']) {
                addEventListener(name, changed, {once:true,capture:true});
            }
            addEventListener('pointerdown', event => {
                if (event.target instanceof HTMLCanvasElement) changed();
            }, true);
        })();
        """
        controller.addUserScript(WKUserScript(source: edits, injectionTime: .atDocumentStart,
                                              forMainFrameOnly: false, in: world))
        controller.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentEnd,
                                              forMainFrameOnly: true, in: world))
    }

    func attach(_ web: WKWebView) {
        self.web = web
        let controller = web.configuration.userContentController
        hold = Self.holds.object(forKey: controller) ?? Hold(controller)
        Self.holds.setObject(hold, forKey: controller)
        Self.router.pages.setObject(self, forKey: web)
    }

    func detach() {
        if let web { Self.router.pages.removeObject(forKey: web) }
        web = nil
        hold = nil
    }

    /// A new page has nothing selected.
    func reset() {
        set(nil)
        if !marks.isEmpty { marks = [] }
    }

    private func set(_ value: HelixSelection?) {
        if selection != value { selection = value }
        selected(value)
    }

    private static func rect(_ value: Any?) -> CGRect? {
        guard let value = value as? [String: Any] else { return nil }
        func number(_ key: String) -> CGFloat { CGFloat((value[key] as? NSNumber)?.doubleValue ?? 0) }
        return CGRect(x: number("x"), y: number("y"), width: number("w"), height: number("h"))
    }

    private func receive(_ message: [String: Any]) {
        let zoom = web?.pageZoom ?? 1
        func scaled(_ rect: CGRect) -> CGRect { rect.applying(CGAffineTransform(scaleX: zoom, y: zoom)) }
        switch message.string("type") {
        case "selection":
            let text = message.string("text")
            if !text.isEmpty, let rect = Self.rect(message["rect"]) {
                set(HelixSelection(at: "text=" + String(text.prefix(400)), text: text, rect: scaled(rect)))
            } else {
                set(nil)
            }
        case "marks":
            let next = message.rows("marks").compactMap { row in
                Self.rect(row["rect"]).map { Mark(id: row.string("id"), rect: scaled($0)) }
            }
            if next != marks { marks = next }
        case "ready":
            apply()
        default:
            break
        }
    }

    private func call(_ source: String, _ arguments: [String: Any] = [:]) {
        web?.callAsyncJavaScript(source, arguments: arguments, in: nil, in: Self.world, completionHandler: nil)
    }

    /// Places comments by their quoted words.
    func show(_ comments: [HelixComment]) {
        shown = comments.filter { !$0.resolved }.map {
            ["id": $0.id, "quote": $0.quote.isEmpty ? HelixLocation($0.place).text ?? "" : $0.quote]
        }
        apply()
    }

    /// Places the comments again, for a page that stayed after `reset`.
    func apply() { call("globalThis.helixMarks?.set(list)", ["list": shown]) }

    func reveal(_ quote: String) { call("globalThis.helixMarks?.reveal(quote)", ["quote": quote]) }

    func clearSelection() {
        set(nil)
        call("getSelection().removeAllRanges()")
    }

    private static let script = """
    (() => {
    if (globalThis.helixMarks) return;
    const post = message => webkit.messageHandlers.helixMarks.postMessage(message);
    const box = range => { const r = range.getBoundingClientRect(); return {x: r.x, y: r.y, w: r.width, h: r.height}; };
    const fold = text => text.replace(/\\s+/g, ' ').toLowerCase();
    let wanted = [], flash = null, pending = 0, settle = 0;
    // The page's text with whitespace folded, and where each character came from.
    function index() {
        let text = '';
        const at = [];
        if (!document.body) return {text, at};
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
            acceptNode: node => /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA)$/.test(node.parentNode.nodeName)
                ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT});
        for (let node = walker.nextNode(); node && text.length < 1000000; node = walker.nextNode()) {
            const value = node.nodeValue;
            for (let i = 0; i < value.length; i++) {
                const space = /\\s/.test(value[i]);
                if (space && (text.length === 0 || text[text.length - 1] === ' ')) continue;
                text += space ? ' ' : value[i].toLowerCase().charAt(0);
                at.push([node, i]);
            }
        }
        return {text, at};
    }
    function find(page, quote) {
        const needle = fold(quote || '').trim().slice(0, 400);
        const start = needle ? page.text.indexOf(needle) : -1;
        if (start < 0) return null;
        const range = document.createRange(), first = page.at[start], last = page.at[start + needle.length - 1];
        range.setStart(first[0], first[1]);
        range.setEnd(last[0], last[1] + 1);
        return range;
    }
    let ranges = [];
    function locate() {
        const page = wanted.length ? index() : null;
        ranges = wanted.map(item => ({id: item.id, range: find(page, item.quote)})).filter(item => item.range);
        draw();
    }
    function draw() {
        const list = ranges.map(item => ({id: item.id, rect: box(item.range)}));
        if (flash) list.push({id: '', rect: box(flash)});
        post({type: 'marks', marks: list});
    }
    function selection() {
        const chosen = getSelection();
        const text = chosen && !chosen.isCollapsed ? chosen.toString().trim().slice(0, 4000) : '';
        if (!text) return post({type: 'selection', text: ''});
        post({type: 'selection', text, rect: box(chosen.getRangeAt(0))});
    }
    document.addEventListener('selectionchange', () => { clearTimeout(settle); settle = setTimeout(selection, 180); });
    const moved = () => {
        if (pending) return;
        pending = requestAnimationFrame(() => {
            pending = 0;
            if (ranges.length || flash) draw();
            if (getSelection() && !getSelection().isCollapsed) selection();
        });
    };
    addEventListener('scroll', moved, {capture: true, passive: true});
    addEventListener('resize', moved, {passive: true});
    addEventListener('load', () => { if (wanted.length) locate(); });
    globalThis.helixMarks = {
        set(list) { wanted = list; locate(); },
        reveal(quote) {
            flash = find(index(), quote);
            if (flash) flash.startContainer.parentElement?.scrollIntoView({block: 'center'});
            draw();
            setTimeout(() => { flash = null; draw(); }, 4000);
        }
    };
    post({type: 'ready'});
    })();
    """
}
