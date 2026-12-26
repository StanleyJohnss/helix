import AppKit
import WebKit

/// Send events straight to this view, even on another Space. Neither the
/// system event queue nor the window under the user's pointer is involved.
@MainActor
struct HelixWebGesture {
    private let path: [CGPoint]
    private let moving: Bool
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
        let modifiers = request.screenOption("modifiers") ?? [String]()
        let count = request.screenOption("count") ?? 1
        guard request.screenOption("element") == nil, button as? String == "left",
              (modifiers as? [String])?.isEmpty == true, let number = count as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID(), number.doubleValue == 1 else {
            throw HelixBrowserError("Use a single left button for a page gesture.")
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
        guard let event = NSEvent.mouseEvent(with: type, location: web.convert(point, to: nil), modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, eventNumber: 1, clickCount: moving ? 0 : 1, pressure: moving || type == .leftMouseUp ? 0 : 1) else {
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
            if (!e.isTrusted || e.button > 0) return;
            const down = e.type.endsWith("down"), up = e.type.endsWith("up");
            if (!started && !down) return;
            const next = up ? points.length - 1 : index;
            const hit = i => i < points.length && Math.abs(points[i][0] - e.clientX) < 1
                && Math.abs(points[i][1] - e.clientY) < 1;
            if (hit(next)) index = next;
            else if (!down && hit(index + 1)) ++index;
            else return;
            started = true;
            const buttons = up ? 0 : 1;
            if (e.buttons !== buttons) Object.defineProperty(e, "buttons", {value: buttons, configurable: true});
            if (e.type === "mouseup") stop();
        };
        for (const kind of ["pointerdown", "pointermove", "pointerup", "mousedown", "mousemove", "mouseup"])
            window.addEventListener(kind, adjust, options);
        """
        let points = path.map { [$0.x / zoom, $0.y / zoom] }
        _ = try await web.callAsyncJavaScript(script, arguments: ["points": points, "finished": finished],
                                              in: nil, contentWorld: .page)
    }
}
