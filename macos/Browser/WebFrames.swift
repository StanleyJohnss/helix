import Foundation

/// Hidden WebKit pages can defer every animation frame, including the first
/// paint of a canvas. Advance one pending frame per observation. There is no
/// timer running for an idle tab and visible pages keep the native clock.
enum HelixWebFrames {
    private static let event = "helix-frame-" + UUID().uuidString
    static let advance = "if (document.hidden) window.dispatchEvent(new Event('\(event)'));"

    // Install before page code takes a reference to requestAnimationFrame.
    // Keep the native handles, including cancellation within the same frame.
    static let script = """
    (() => {
        const request = window.requestAnimationFrame;
        const cancel = window.cancelAnimationFrame;
        const pending = new Map();
        window.requestAnimationFrame = function requestAnimationFrame(callback) {
            if (typeof callback !== "function") return request.call(this, callback);
            const id = request.call(this, time => {
                if (pending.delete(id)) callback.call(window, time);
            });
            pending.set(id, callback);
            return id;
        };
        window.cancelAnimationFrame = function cancelAnimationFrame(id) {
            const key = id >>> 0;
            cancel.call(this, key);
            pending.delete(key);
        };
        window.addEventListener("\(event)", () => {
            if (!document.hidden || !pending.size) return;
            const time = performance.now();
            for (const id of Array.from(pending.keys())) {
                const callback = pending.get(id);
                if (!callback) continue;
                cancel.call(window, id);
                pending.delete(id);
                try { callback.call(window, time); }
                catch (error) { window.reportError(error); }
            }
        });
    })();
    """
}
