import WebKit

/// Hidden WebKit pages can defer the first paint of a canvas and freeze CSS
/// effects. Observe them on demand without a timer in idle tabs.
enum HelixWebFrames {
    private static let event = "helix-frame-" + UUID().uuidString
    static let advance = "if (document.hidden) window.dispatchEvent(new Event('\(event)'));"

    static func duration(_ request: [String: Any], field: String = "duration_ms") throws -> Duration {
        guard let raw = request.screenOption(field) else { return .zero }
        // The service stops waiting for a control reply after 120 seconds.
        guard let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
              number.doubleValue >= 0, number.doubleValue < 120_000 else {
            throw HelixBrowserError("Use \(field) from 0 to under 120000.")
        }
        return .milliseconds(number.doubleValue)
    }

    // WebKit suspends animation frames in a hidden window. During timed input
    // or a requested delay, let the page run at display cadence. Never replay missed
    // frames in a burst or run a timer on an idle tab.
    @MainActor static func advance(_ web: WKWebView, for duration: Duration, current: () -> Bool) async throws {
        let clock = ContinuousClock()
        let end = clock.now + duration
        var next = clock.now
        repeat {
            guard current() else { throw CancellationError() }
            _ = try await web.evaluateJavaScript(advance, in: nil, contentWorld: .defaultClient)
            next += .seconds(1.0 / 60)
            if next < clock.now { next = clock.now + .seconds(1.0 / 60) }
            try await clock.sleep(until: min(next, end))
        } while clock.now < end
        guard current() else { throw CancellationError() }
    }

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

    // Unlike the frame callbacks, the CSS clock can stay entirely
    // in the isolated world, independent of the page's JavaScript globals.
    static let css = """
    (() => {
        // WebKit can freeze the document timeline even as performance.now()
        // advances. Carry a finite CSS effect across an interval only when
        // neither it nor its clock moved. Leave script-driven timelines alone.
        let samples = new WeakMap();
        const sample = () => {
            if (!document.hidden) return;
            const now = performance.now(), clock = document.timeline.currentTime;
            for (const effect of document.getAnimations()) {
                if (effect.timeline !== document.timeline) continue;
                if (!(effect instanceof CSSTransition) && !(effect instanceof CSSAnimation)) continue;
                const time = effect.currentTime, rate = effect.playbackRate;
                const before = samples.get(effect);
                if (effect.playState !== "running" || time === null || rate <= 0 ||
                    !Number.isFinite(effect.effect?.getComputedTiming().endTime)) {
                    samples.delete(effect);
                    continue;
                }
                if (before && before.clock === clock && before.time === time && before.rate === rate)
                    effect.currentTime = time + (now - before.now) * rate;
                samples.set(effect, {now, clock, time: effect.currentTime, rate});
            }
        };
        document.addEventListener("visibilitychange", () => { samples = new WeakMap(); });
        window.addEventListener("click", () => {
            if (document.hidden) queueMicrotask(sample);
        });
        window.addEventListener("\(event)", sample);
    })();
    """
}
