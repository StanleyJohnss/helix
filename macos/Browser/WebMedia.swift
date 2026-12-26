import WebKit

/// WebKit pauses media elements and running Web Audio graphs, but an
/// AudioContext created or resumed afterwards can still start output.
@MainActor
final class HelixWebMedia: NSObject, WKScriptMessageHandler {
    private static let event = "helix-web-audio-" + UUID().uuidString

    // Install only in task tabs that the user pauses. WebKit can create the
    // first context during page load, before a native callback could stop it.
    private static let hold = """
    (() => {
        const name = "\(event)";
        const Audio = window.AudioContext;
        if (!Audio || window[name]) return;
        const resume = Audio.prototype.resume;
        const contexts = new Set();
        let allowed, release;
        function pause(context) {
            if (context.state !== "closed") context.suspend().catch(() => {});
        }
        function wait() {
            if (!allowed) return resume.call(this);
            pause(this);
            return allowed.then(() => this.resume());
        }
        const tracked = new Proxy(Audio, {
            construct(target, args, ctor) {
                const context = Reflect.construct(target, args, ctor);
                const ref = new WeakRef(context);
                contexts.add(ref);
                context.addEventListener("statechange", () => {
                    if (context.state === "closed") contexts.delete(ref);
                    else if (allowed && context.state === "running") pause(context);
                });
                if (allowed) pause(context);
                return context;
            }
        });
        window.AudioContext = tracked;
        if (window.webkitAudioContext === Audio) window.webkitAudioContext = tracked;
        function setPaused(paused) {
            if (paused === Boolean(allowed)) return;
            if (paused) {
                allowed = new Promise(resolve => { release = resolve; });
                Audio.prototype.resume = wait;
                for (const ref of contexts) {
                    const context = ref.deref();
                    if (context) pause(context);
                    else contexts.delete(ref);
                }
            } else {
                if (Audio.prototype.resume === wait) Audio.prototype.resume = resume;
                allowed = null;
                release();
            }
        }
        Object.defineProperty(window, name, {value: setPaused});
        setPaused(true);
    })();
    """

    private let installed = NSHashTable<WKUserContentController>.weakObjects()
    // Each embedded document has its own Web Audio constructors. Keep the
    // frame handles until pagehide, or until the tab itself goes away.
    private let frames = NSMapTable<WKWebView, NSMutableDictionary>.weakToStrongObjects()
    var paused = false

    // An opener and its popups share a content controller. Never replace the
    // controller's scripts: doing so loses the isolated DOM adapter on navigation.
    func apply(to web: WKWebView) {
        let controller = web.configuration.userContentController
        if paused && !installed.contains(controller) {
            installed.add(controller)
            controller.addUserScript(WKUserScript(source: Self.hold, injectionTime: .atDocumentStart,
                                                   forMainFrameOnly: false, in: .page))
            controller.add(self, contentWorld: .defaultClient, name: "helixPlayback")
            let check = """
                (() => {
                    const id = Math.random().toString(36);
                    const check = present => window.webkit.messageHandlers.helixPlayback.postMessage({id, present});
                    check(true);
                    window.addEventListener("pagehide", () => check(false));
                    window.addEventListener("pageshow", e => { if (e.persisted) check(true); });
                })();
                """
            controller.addUserScript(WKUserScript(source: check, injectionTime: .atDocumentStart,
                                                   forMainFrameOnly: false, in: .defaultClient))
        }
        web.setAllMediaPlaybackSuspended(paused, completionHandler: nil)
        if web.url != nil { update(web, frame: nil) }
        if let children = frames.object(forKey: web) {
            for case let frame as WKFrameInfo in children.allValues { update(web, frame: frame) }
        }
    }

    private func update(_ web: WKWebView, frame: WKFrameInfo?) {
        let script = (paused ? Self.hold : "") + "window['\(Self.event)']?.(\(paused))"
        web.evaluateJavaScript(script, in: frame, in: .page, completionHandler: nil)
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let web = message.webView, let args = message.body as? [String: Any],
              let id = args["id"] as? String, let present = args["present"] as? Bool else { return }
        if !present {
            frames.object(forKey: web)?.removeObject(forKey: id)
            return
        }
        if !message.frameInfo.isMainFrame {
            let children = frames.object(forKey: web) ?? NSMutableDictionary()
            children[id] = message.frameInfo
            frames.setObject(children, forKey: web)
        }
        update(web, frame: message.frameInfo)
    }
}
