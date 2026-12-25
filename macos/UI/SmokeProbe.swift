#if HELIX_UI_TESTING
import AppKit
import QuartzCore
import SwiftUI

/// Watches the real window while the normal poller drives it. Unlike
/// `measure`, it forces no snapshots, so the numbers are what a reader gets.
@MainActor final class HelixSmokeProbe: NSObject {
    private let session: HelixSession
    private let window: NSWindow
    private var frames: [Double] = []
    private var stalls: [Double] = []
    private var lastFrame: CFTimeInterval?
    private var awake: CFTimeInterval?
    private var heights: [Double] = []
    private var origins: [Double] = []
    private var gaps: [Double] = []
    private weak var scroll: NSScrollView?

    init(_ session: HelixSession, _ window: NSWindow) {
        self.session = session
        self.window = window
    }

    private static func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(views) }

    private func transcript() -> NSScrollView? {
        if let scroll, scroll.window === window { return scroll }
        guard let content = window.contentView else { return nil }
        // The transcript monitor is private to the chat and to agent details.
        scroll = Self.views(content).compactMap { $0 as? HelixScrollMonitor.Monitor }
            .first { $0.expectedHeight != nil }?.enclosingScrollView
        return scroll
    }

    @objc private func frame(_ link: CADisplayLink) {
        let now = CACurrentMediaTime()
        if let lastFrame { frames.append((now - lastFrame) * 1000) }
        lastFrame = now
        guard let scroll = transcript(), let document = scroll.documentView else { return }
        let visible = scroll.documentVisibleRect
        heights.append(document.bounds.height)
        origins.append(visible.minY)
        gaps.append(document.bounds.maxY - visible.maxY)
    }

    private static func cpu() -> Double {
        var info = thread_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<thread_basic_info>.size / MemoryLayout<integer_t>.size)
        let thread = mach_thread_self()
        defer { mach_port_deallocate(mach_task_self_, thread) }
        _ = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { thread_info(thread, thread_flavor_t(THREAD_BASIC_INFO), $0, &count) }
        }
        return Double(info.user_time.seconds + info.system_time.seconds) * 1000
            + Double(info.user_time.microseconds + info.system_time.microseconds) / 1000
    }

    private static func summary(_ values: [Double]) -> HelixObject {
        guard !values.isEmpty else { return ["count": 0] }
        let sorted = values.sorted()
        func at(_ part: Double) -> Double { sorted[min(sorted.count - 1, Int((Double(sorted.count) * part).rounded(.up)) - 1)] }
        return ["count": sorted.count, "median": at(0.5), "p95": at(0.95), "p99": at(0.99), "max": sorted[sorted.count - 1]]
    }

    /// The visible text of the reading position, without the moving parts below.
    private func picture() -> Data? {
        guard let scroll = transcript(), let document = scroll.documentView else { return nil }
        var rect = scroll.documentVisibleRect
        rect.size.height = (rect.height / 2).rounded()
        guard let bitmap = document.bitmapImageRepForCachingDisplay(in: rect) else { return nil }
        document.cacheDisplay(in: rect, to: bitmap)
        return bitmap.representation(using: .png, properties: [:])
    }

    func run(_ step: HelixObject) async throws -> HelixObject {
        let seconds = Double(max(1, min(120, step.number("seconds"))))
        let interval = Double(max(20, step.number("interval_ms") == 0 ? 90 : step.number("interval_ms"))) / 1000
        let threads = step.strings("threads"), typed = Array(step.string("type"))
        let still = step.flag("still")
        var latencies: [Double] = [], opened: [Double] = [], moved = 0, compared = 0

        let link = window.contentView!.displayLink(target: self, selector: #selector(frame(_:)))
        link.add(to: .main, forMode: .common)
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.afterWaiting.rawValue | CFRunLoopActivity.beforeWaiting.rawValue, true, .max) { [weak self] _, activity in
            MainActor.assumeIsolated {
                guard let self else { return }
                let now = CACurrentMediaTime()
                if activity == .afterWaiting { self.awake = now }
                else if let start = self.awake { self.stalls.append((now - start) * 1000); self.awake = nil }
            }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        defer {
            link.invalidate()
            CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes)
        }

        // A driven window has no poller of its own.
        session.start()
        let cpu = Self.cpu(), start = CACurrentMediaTime()
        let first = still ? picture() : nil
        var turn = 0
        while CACurrentMediaTime() - start < seconds {
            if step.flag("until_idle"), !session.hasActiveWork { break }
            let due = CACurrentMediaTime() + interval
            try await Task.sleep(for: .seconds(interval))
            if !typed.isEmpty {
                guard let id = session.threadID, let content = window.contentView,
                      let text = Self.views(content).compactMap({ $0 as? NSTextView }).first(where: { $0.editsHelixDraft(session.draft(id)) })
                else { continue }
                text.insertText(String(typed[turn % typed.count]), replacementRange: NSRange(location: NSNotFound, length: 0))
                content.layoutSubtreeIfNeeded()
                content.displayIfNeeded()
                CATransaction.flush()
                // From when the key was due, so a blocked main thread counts.
                latencies.append((CACurrentMediaTime() - due) * 1000)
            } else if !threads.isEmpty {
                let target = threads[turn % threads.count], asked = CACurrentMediaTime()
                session.show(.chat(target))
                while !session.current || transcript() == nil, CACurrentMediaTime() - asked < 5 { try await Task.sleep(for: .milliseconds(4)) }
                window.contentView?.layoutSubtreeIfNeeded()
                window.contentView?.displayIfNeeded()
                CATransaction.flush()
                opened.append((CACurrentMediaTime() - asked) * 1000)
            } else if let first, let next = picture() {
                compared += 1
                if next != first { moved += 1 }
            }
            turn += 1
        }
        let elapsed = CACurrentMediaTime() - start
        let refresh = 1000 / Double(window.screen?.maximumFramesPerSecond ?? 60)
        var drops: [Double] = [], shifts: [Double] = []
        for i in heights.indices.dropFirst() {
            if heights[i] < heights[i - 1] - 0.5 { drops.append(heights[i - 1] - heights[i]) }
            if abs(origins[i] - origins[i - 1]) > 0.5 { shifts.append(origins[i] - origins[i - 1]) }
        }
        var result: HelixObject = [
            "seconds": elapsed, "main_cpu_ms": Self.cpu() - cpu, "refresh_ms": refresh,
            "frame_ms": Self.summary(frames), "busy_ms": Self.summary(stalls),
            "hitch_ms_per_s": frames.reduce(0) { $0 + max(0, $1 - refresh * 1.5) } / elapsed,
            "busy_over_16": stalls.filter { $0 > 16.7 }.count, "busy_over_50": stalls.filter { $0 > 50 }.count,
            "stalls_ms": stalls.filter { $0 > 16.7 }.map { ($0 * 10).rounded() / 10 },
            "height_drops": drops, "backward_shifts": shifts.filter { $0 < 0 }, "shift_count": shifts.count,
            "gap_ms_over_24": gaps.filter { $0 > 24 }.count, "gap_max": gaps.max() ?? 0,
            "height": heights.last ?? 0, "visible": window.occlusionState.contains(.visible),
            "pinned": session.threadID.map { session.draft($0).pinned } ?? false,
        ]
        if !latencies.isEmpty { result["key_ms"] = Self.summary(latencies) }
        if !opened.isEmpty { result["open_ms"] = Self.summary(opened); result["opened_ms"] = opened.map { $0.rounded() } }
        if still { result["still"] = ["compared": compared, "moved": moved] }
        return result
    }
}
#endif
