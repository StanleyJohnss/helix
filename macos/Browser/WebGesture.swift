import AppKit
import WebKit

/// Send events straight to this view, even on another Space. Neither the
/// system event queue nor the window under the user's pointer is involved.
@MainActor
struct HelixWebGesture {
    // A native context menu can take focus and stall input in a background
    // tab. Mark our secondary and Control clicks with a zero click count.
    // Keep the page event in every frame, including embedded applications.
    static let contextMenus = """
    (() => {
        let automated = false;
        window.addEventListener("mousedown", event => {
            automated = event.isTrusted && event.detail === 0 && (event.button === 2 || event.ctrlKey);
        }, true);
        window.addEventListener("mouseup", () => { automated = false; }, true);
        window.addEventListener("contextmenu", event => {
            if (automated && event.isTrusted) event.preventDefault();
        }, true);
    })();
    """

    private let path: [CGPoint]
    private let moving: Bool
    private let secondary: Bool
    private let modifiers: NSEvent.ModifierFlags
    private let duration: Duration
    private let bounds: CGRect
    private let window: NSWindow
    private let web: WKWebView
    private let zoom: CGFloat

    init(_ request: [String: Any], in web: WKWebView) throws {
        guard let window = web.window else { throw HelixBrowserError("Select the tab first.") }
        self.window = window
        self.web = web
        bounds = web.bounds
        zoom = web.pageZoom
        moving = request["action"] as? String == "move"
        if moving, ["element", "id", "button", "count", "path", "duration_ms"].contains(where: {
            request.screenOption($0) != nil
        }) {
            throw HelixBrowserError("Use x and y for a pointer move. To wait for a hover effect, use observe with settle_ms.")
        }
        duration = try HelixWebFrames.duration(request)
        let button = request.screenOption("button") ?? "left"
        secondary = button as? String == "right"
        modifiers = NSEvent.ModifierFlags(rawValue: UInt(try HelixMacEvents.flags(request).rawValue))
        let count = request.screenOption("count") ?? 1
        guard request.screenOption("element") == nil, button as? String == "left" || secondary,
              !secondary || (request["action"] as? String == "click" && duration == .zero),
              let number = count as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID(), number.doubleValue == 1 else {
            throw HelixBrowserError("Use a single left click or a right click without a hold. Drags require the left button.")
        }
        if request["action"] as? String == "drag" {
            guard let steps = request["path"] as? [[String: Any]], steps.count >= 2 else {
                throw HelixBrowserError("Supply a path of at least two {x, y} points.")
            }
            path = try steps.map { try $0.screenPoint() }
        } else {
            path = [try request.screenPoint()]
        }
        // Check every point before sending even the first mouse-down.
        guard path.allSatisfy(bounds.contains) else {
            throw HelixBrowserError("Choose points inside the page, measured from its top left.")
        }
    }

    private func event(_ type: NSEvent.EventType, _ point: CGPoint) throws -> NSEvent {
        let count = moving || secondary || modifiers.contains(.control) ? 0 : 1
        let released = moving || type == .leftMouseUp || type == .rightMouseUp
        guard let event = NSEvent.mouseEvent(with: type, location: web.convert(point, to: nil), modifierFlags: modifiers,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, eventNumber: 1, clickCount: count, pressure: released ? 0 : 1) else {
            throw HelixBrowserError("The browser couldn’t create the pointer event.")
        }
        return event
    }

    func post(pointer: HelixAgentPointer?, world: WKContentWorld, lease: String, origin: String,
              current: () -> Bool) async throws -> [String: Any] {
        func ready() -> Bool {
            current() && web.window === window && web.bounds == bounds && web.pageZoom == zoom
        }
        if moving {
            guard ready() else { throw HelixBrowserError("The page changed. Check the selected tab.") }
            // An inactive WebKit view drops mouseMoved. Its tracking path
            // delivers pointermove and :hover without a mouseDown. Leave the
            // pressure and click count at zero and skip the drag button shim.
            let move = try event(.leftMouseDragged, path[0])
            pointer?.show(at: path[0], click: false)
            web.mouseDragged(with: move)
            _ = try? await web.evaluateJavaScript("0", in: nil, contentWorld: .defaultClient)
            return ["ok": true, "posted": true]
        }
        let finished = UUID().uuidString
        defer {
            web.callAsyncJavaScript("window.dispatchEvent(new Event(finished))",
                arguments: ["finished": finished], in: nil, in: .page, completionHandler: nil)
        }
        try await prepareButtons(until: finished)
        if secondary {
            let down = try event(.rightMouseDown, path[0])
            let up = try event(.rightMouseUp, path[0])
            guard ready() else { throw HelixBrowserError("The page changed. Check the tab before clicking.") }
            pointer?.show(at: path[0])
            web.rightMouseDown(with: down)
            web.rightMouseUp(with: up)
            _ = try? await web.evaluateJavaScript("0", in: nil, contentWorld: .defaultClient)
            return ["ok": true, "posted": true]
        }
        let down = try event(.leftMouseDown, path[0])
        guard ready() else {
            throw HelixBrowserError("The page changed. Check the tab before clicking.")
        }
        pointer?.show(at: path[0])
        web.mouseDown(with: down)
        do {
            if path.count == 1 && duration > .zero {
                try await HelixWebFrames.advance(web, for: duration, current: ready)
            }
            let start = ContinuousClock.now
            for (index, point) in path.enumerated().dropFirst() {
                if duration == .zero {
                    try await Task.sleep(for: .milliseconds(16))
                } else {
                    // Keep every specified waypoint, without accumulating
                    // the time spent waiting for the page at earlier points.
                    let end = start + duration * index / (path.count - 1)
                    let remaining = ContinuousClock.now.duration(to: end)
                    if remaining > .zero {
                        try await HelixWebFrames.advance(web, for: remaining, current: ready)
                    }
                }
                guard ready() else { throw CancellationError() }
                pointer?.show(at: point, click: false)
                web.mouseDragged(with: try event(.leftMouseDragged, point))
            }
            web.mouseUp(with: try event(.leftMouseUp, path[path.count - 1]))
        } catch {
            // Release outside the page, never at the unvisited destination.
            if web.window === window, let cancel = try? event(.leftMouseUp, CGPoint(x: -1, y: -1)) {
                web.mouseUp(with: cancel)
            }
            pointer?.dismiss()
            return ["ok": false, "outcome_unknown": true, "error": "Gesture interrupted. Check the page before retrying."]
        }
        // WebKit queues the release until it has processed the preceding
        // down or drag. Let that acknowledgement reach the UI process before
        // a dependent read can overtake the release. A link can navigate now.
        if path.count == 1, current() {
            // Use this same round trip to bind the field under the click.
            // A navigation can discard the reply after the click has landed.
            let focus: [String: Any] = ["kind": "webkit", "action": "rememberFocus", "origin": origin,
                                       "lease": lease, "x": path[0].x / zoom, "y": path[0].y / zoom]
            _ = try? await web.callAsyncJavaScript("helixPage(request);", arguments: ["request": focus],
                                                   in: nil, contentWorld: world)
        } else {
            _ = try? await web.evaluateJavaScript("0", in: nil, contentWorld: .defaultClient)
        }
        return ["ok": true, "posted": true]
    }

    // WebKit takes MouseEvent.buttons from the Mac's physical button mask,
    // even for a view-local drag. Keep the virtual button state on these
    // individual events. Do not change AppKit or the page's event prototypes.
    private func prepareButtons(until finished: String) async throws {
        let script = """
        const controller = new AbortController();
        const options = {capture: true, signal: controller.signal};
        const stop = () => controller.abort();
        window.addEventListener(finished, stop, options);
        window.addEventListener("pagehide", stop, options);
        let index = 0, started = false;
        const adjust = e => {
            if (!e.isTrusted || (e.button >= 0 && e.button !== button)) return;
            const down = e.type.endsWith("down"), up = e.type.endsWith("up");
            if (!started && !down) return;
            const next = up ? points.length - 1 : index;
            const hit = i => i < points.length && Math.abs(points[i][0] - e.clientX) < 1
                && Math.abs(points[i][1] - e.clientY) < 1;
            if (hit(next)) index = next;
            else if (!down && hit(index + 1)) ++index;
            else return;
            started = true;
            const buttons = up ? 0 : button === 2 ? 2 : 1;
            if (e.buttons !== buttons) Object.defineProperty(e, "buttons", {value: buttons, configurable: true});
            if (e.type === "mouseup") stop();
        };
        for (const kind of ["pointerdown", "pointermove", "pointerup", "mousedown", "mousemove", "mouseup", "contextmenu"])
            window.addEventListener(kind, adjust, options);
        """
        let points = path.map { [$0.x / zoom, $0.y / zoom] }
        let args: [String: Any] = ["points": points, "button": secondary ? 2 : 0, "finished": finished]
        _ = try await web.callAsyncJavaScript(script, arguments: args, in: nil, contentWorld: .page)
    }
}
