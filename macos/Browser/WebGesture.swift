import AppKit
import WebKit

/// Send events straight to this view, even on another Space. Neither the
/// system event queue nor the window under the user's pointer is involved.
@MainActor
struct HelixWebGesture {
    private let path: [CGPoint]
    private let bounds: CGRect
    private let window: NSWindow
    private let web: WKWebView

    init(_ request: [String: Any], in web: WKWebView) throws {
        guard let window = web.window else { throw HelixBrowserError("Select the tab first.") }
        self.window = window
        self.web = web
        bounds = web.bounds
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
            context: nil, eventNumber: 1, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1) else {
            throw HelixBrowserError("The browser couldn’t create the pointer event.")
        }
        return event
    }

    func post(pointer: HelixAgentPointer?, current: () -> Bool) async throws -> [String: Any] {
        let down = try event(.leftMouseDown, path[0])
        guard current(), web.window === window, web.bounds == bounds else {
            throw HelixBrowserError("The page changed. Check the tab before clicking.")
        }
        pointer?.show(at: path[0])
        web.mouseDown(with: down)
        do {
            for point in path.dropFirst() {
                // Give WebKit a chance to process each waypoint. A page's
                // requestAnimationFrame may never fire in the background.
                try await Task.sleep(for: .milliseconds(16))
                guard current(), web.window === window, web.bounds == bounds else { throw CancellationError() }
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
        _ = try? await web.evaluateJavaScript("0", in: nil, contentWorld: .defaultClient)
        return ["ok": true, "posted": true]
    }
}
