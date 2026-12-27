import WebKit

/// The picker and the browser's read handles share an isolated content world.
/// Nothing on the inspected page needs to know about the agent's element IDs.
enum HelixWebInspection {
    @MainActor static func pick(in web: WKWebView, world: WKContentWorld) async throws -> [String: Any]? {
        try await web.callAsyncJavaScript("return __helixPick()", arguments: [:], in: nil,
                                          contentWorld: world) as? [String: Any]
    }

    @MainActor static func cancel(in web: WKWebView, world: WKContentWorld) {
        web.evaluateJavaScript("globalThis.__helixCancelPick?.()", in: nil, in: world, completionHandler: nil)
    }

    static let script = #"""
    (() => {
        const trim = text => (text || "").slice(0, 2048).replace(/\p{Surrogate}/gu, "");
        const roleOf = el => {
            const role = el.getAttribute("role") || el.computedRole;
            if (role) return role;
            if (el.matches("a[href],area[href]")) return "link";
            if (el.matches("h1,h2,h3,h4,h5,h6")) return "heading";
            if (el.localName === "input") {
                if (/^(checkbox|radio)$/.test(el.type)) return el.type;
                return {button:"button", submit:"button", reset:"button", search:"searchbox",
                    range:"slider", number:"spinbutton"}[el.type] || "textbox";
            }
            if (el.localName === "select") return el.multiple || el.size > 1 ? "listbox" : "combobox";
            return {img:"img", button:"button", summary:"button", textarea:"textbox", option:"option",
                table:"table", tr:"row", td:"cell", nav:"navigation", main:"main", article:"article",
                ul:"list", ol:"list", li:"listitem", dialog:"dialog"}[el.localName] || "generic";
        };
        const properties = ["display","visibility","position","z-index","box-sizing","width","height",
            "margin","padding","border","border-radius","color","background-color","opacity",
            "font-family","font-size","font-weight","line-height","overflow","transform"];
        globalThis.__helixDescribe = (el, label, protectedField) => {
            const style = getComputedStyle(el);
            const {x, y, width, height} = el.getBoundingClientRect();
            const masked = protectedField || el.type === "password" || /disc|circle|square/.test(style.webkitTextSecurity);
            const attributes = Array.from(el.attributes).filter(a => !masked || a.name !== "value")
                .map(a => [a.name, trim(a.value)]);
            const text = masked ? "" : trim(el.innerText ?? el.textContent).trim();
            return {
                tag:el.localName, classes:Array.from(el.classList), attributes:Object.fromEntries(attributes),
                rect:{x,y,width,height}, text, role:roleOf(el),
                name:trim(label ?? (el.getAttribute("aria-label") || el.labels?.[0]?.innerText || el.alt || el.title || text)),
                styles:Object.fromEntries(properties.map(name => [name, trim(style.getPropertyValue(name))]))
            };
        };
        globalThis.__helixPick = () => new Promise(resolve => {
            globalThis.__helixCancelPick?.();
            const controller = new AbortController();
            const opts = {capture:true, signal:controller.signal};
            const outline = document.createElement("div");
            outline.setAttribute("aria-hidden", "true");
            outline.style.cssText = "all:initial;position:fixed;pointer-events:none;z-index:2147483647;" +
                "outline:2px solid Highlight;background:color-mix(in srgb, Highlight 15%, transparent)";
            const complete = value => {
                controller.abort();
                outline.remove();
                delete globalThis.__helixCancelPick;
                resolve(value);
            };
            const cancel = globalThis.__helixCancelPick = () => complete(null);
            const target = event => event.composedPath().find(node => node instanceof Element);
            addEventListener("pointermove", event => {
                const el = target(event);
                if (!el) return;
                const box = el.getBoundingClientRect();
                for (const name of ["left","top","width","height"]) outline.style[name] = box[name] + "px";
                if (!outline.isConnected) document.documentElement.append(outline);
            }, opts);
            const stop = event => { event.preventDefault(); event.stopImmediatePropagation(); };
            for (const name of ["pointerdown","pointerup","mousedown","mouseup"]) addEventListener(name, stop, opts);
            addEventListener("click", event => {
                stop(event);
                const el = target(event);
                complete(el ? __helixDescribe(el) : null);
            }, opts);
            addEventListener("keydown", event => {
                if (event.key === "Escape") { stop(event); cancel(); }
            }, opts);
            addEventListener("pagehide", cancel, opts);
        });
    })();
    """#
}

/// Presets resize the actual WebKit view. The enclosing panel can scale that
/// view to fit without changing the page's CSS, user agent or snapshot units.
enum HelixWebViewport: Equatable {
    case responsive, mobile, desktop, custom(CGSize)

    var size: CGSize? {
        switch self {
        case .responsive: nil
        case .mobile: CGSize(width: 390, height: 844)
        case .desktop: CGSize(width: 1440, height: 900)
        case .custom(let size): size
        }
    }

    var name: String {
        switch self {
        case .responsive: "responsive"
        case .mobile: "mobile"
        case .desktop: "desktop"
        case .custom: "custom"
        }
    }

    /// A native resize is asynchronous in WebKit's content process. Wait
    /// for the actual CSS dimensions before a dependent read or snapshot.
    @MainActor static func rendered(_ size: CGSize, in web: WKWebView) async throws -> Bool {
        let source = """
        const matches = () => Math.abs(innerWidth - width) < 1 && Math.abs(innerHeight - height) < 1;
        if (matches()) return true;
        return new Promise(resolve => {
            const done = () => {
                clearTimeout(timer);
                removeEventListener("resize", check);
                resolve(matches());
            };
            const check = () => { if (matches()) done(); };
            const timer = setTimeout(done, 2000);
            addEventListener("resize", check);
        });
        """
        let dimensions = ["width": size.width / web.pageZoom, "height": size.height / web.pageZoom]
        return try await web.callAsyncJavaScript(source, arguments: dimensions, in: nil,
                                                 contentWorld: .defaultClient) as? Bool == true
    }

    init(_ request: [String: Any]) throws {
        let width = request.screenOption("width"), height = request.screenOption("height")
        if width == nil, height == nil {
            switch request["preset"] as? String {
            case "reset", "responsive": self = .responsive
            case "mobile": self = .mobile
            case "desktop": self = .desktop
            default: throw HelixBrowserError("Choose mobile, desktop or reset, or specify width and height.")
            }
            return
        }
        func dimension(_ value: Any?) -> CGFloat? {
            guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
                  let points = Int32(exactly: number.doubleValue), points > 0 else { return nil }
            return CGFloat(points)
        }
        guard request.screenOption("preset") == nil, let w = dimension(width), let h = dimension(height) else {
            throw HelixBrowserError("Specify a positive whole width and height without a preset.")
        }
        self = .custom(CGSize(width: w, height: h))
    }
}
