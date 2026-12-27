#if HELIX_UI_TESTING
import AppKit
import QuartzCore
import SwiftUI

/// Watches the real window while the service subscription drives it. Unlike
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
    /// One turn of the run loop, from waking to sleeping again.
    private var passStart: HelixPerf.Mark?
    private var passApplied = 0
    private var passTotals: [String: HelixPerf.Total] = [:]
    /// The slowest updates, with the time of each phase in them.
    private var ownBefore: [String: Double] = [:]
    /// Every pass that changed the chat: how long, what changed, and where the time went.
    private var redraws: [HelixObject] = []
    private var slowest: [(ms: Double, phases: [String: Double])] = []
    private var passMegas: [Double] = []
    private var updatePasses: [Double] = []
    private var updateMegas: [Double] = []
    /// When the pass that took in the awaited chat ended.
    private var awaited: String?
    private var shownAt: Double?
    private var layoutBefore = 0.0, layoutAt = 0.0

    init(_ session: HelixSession, _ window: NSWindow) {
        self.session = session
        self.window = window
    }

    private static func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(views) }

    private func transcript() -> NSScrollView? {
        if let scroll, scroll.window === window { return scroll }
        guard let content = window.contentView else { return nil }
        scroll = Self.views(content).lazy.compactMap { $0 as? TranscriptView }.first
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

    private func pass(_ activity: CFRunLoopActivity) {
        let now = CACurrentMediaTime()
        if activity == .afterWaiting {
            awake = now
            passStart = HelixPerf.mark()
            passApplied = HelixPerf.applied
            passTotals = HelixPerf.totals
            ownBefore = HelixPerf.own
            HelixPerf.changed = []
            return
        }
        guard let start = awake else { return }
        awake = nil
        let ms = (now - start) * 1000
        stalls.append(ms)
        let megas = passStart.map { Double(HelixPerf.instructions() &- $0.instructions) / 1e6 } ?? 0
        passMegas.append(megas)
        // A pass that applied a snapshot also updates and draws what it changed.
        // Text parsed on another thread comes to the list in a later pass.
        if HelixPerf.applied != passApplied || HelixPerf.totals["list"]?.count != passTotals["list"]?.count {
            updatePasses.append(ms)
            let own = HelixPerf.own.merging(ownBefore.mapValues { -$0 }) { $0 + $1 }.filter { $0.value > 0.05 }
            redraws.append(["ms": ms, "kinds": HelixPerf.changed.sorted(), "own": own])
            updateMegas.append(megas)
            if slowest.count < 8 || ms > slowest[slowest.count - 1].ms {
                let phases = HelixPerf.totals.compactMapValues { $0.ms }.merging(passTotals.mapValues { -$0.ms }) { $0 + $1 }.filter { $0.value > 0.3 }
                slowest = Array((slowest + [(ms, phases)]).sorted { $0.ms > $1.ms }.prefix(8))
            }
        }
        if let awaited, shownAt == nil, HelixPerf.appliedThread == awaited {
            shownAt = now
            layoutAt = HelixPerf.totals["layout"]?.ms ?? 0
        }
    }

    private static func phases() -> HelixObject {
        var result: HelixObject = [:]
        for (name, total) in HelixPerf.totals {
            result[name] = ["count": total.count, "ms": (total.ms * 10).rounded() / 10,
                            "mi": (Double(total.instructions) / 1e5).rounded() / 10, "kb": total.bytes / 1024] as HelixObject
        }
        return result
    }

    private static func layers(_ layer: CALayer) -> Int { 1 + (layer.sublayers ?? []).reduce(0) { $0 + layers($1) } }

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
        let interval = Double(max(8, step.number("interval_ms") == 0 ? 90 : step.number("interval_ms"))) / 1000
        let threads = step.strings("threads"), typed = Array(step.string("type"))
        let still = step.flag("still")
        var scrolled: [Double] = [], heading = -1.0
        var latencies: [Double] = [], opened: [Double] = [], moved = 0, compared = 0
        var replies: [Double] = [], trees: [Double] = [], layouts: [Double] = [], rests: [Double] = [], openMegas: [Double] = []
        HelixPerf.watchLayout(of: window.contentView!)
        HelixPerf.watchWindow(window)
        HelixPerf.reset()

        let link = window.contentView!.displayLink(target: self, selector: #selector(frame(_:)))
        link.add(to: .main, forMode: .common)
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.afterWaiting.rawValue | CFRunLoopActivity.beforeWaiting.rawValue, true, .max) { [weak self] _, activity in
            MainActor.assumeIsolated { self?.pass(activity) }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        defer {
            link.invalidate()
            CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes)
        }

        // Scripted windows normally refresh only between commands.
        session.start()
        let cpu = Self.cpu(), start = CACurrentMediaTime(), instructions = HelixPerf.instructions()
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
            } else if step["scroll"] != nil, let scroll = transcript(), let document = scroll.documentView {
                // One frame of a wheel, down to one end and back.
                let clip = scroll.contentView, began = CACurrentMediaTime()
                let end = document.bounds.height - clip.bounds.height
                if clip.bounds.minY <= 0 { heading = 1 } else if clip.bounds.minY >= end - 0.5 { heading = -1 }
                clip.scroll(to: CGPoint(x: 0, y: min(max(0, clip.bounds.minY + heading * Double(step.number("scroll"))), end)))
                scroll.reflectScrolledClipView(clip)
                window.contentView?.layoutSubtreeIfNeeded()
                window.contentView?.displayIfNeeded()
                CATransaction.flush()
                scrolled.append((CACurrentMediaTime() - began) * 1000)
            } else if !threads.isEmpty {
                let target = threads[turn % threads.count], asked = CACurrentMediaTime()
                let before = HelixPerf.instructions()
                (awaited, shownAt, layoutBefore) = (target, nil, HelixPerf.totals["layout"]?.ms ?? 0)
                session.show(.chat(target))
                while !session.current || (!HelixPerf.emptyTranscript && transcript() == nil) || shownAt == nil,
                      CACurrentMediaTime() - asked < 5 { try await Task.sleep(for: .milliseconds(4)) }
                window.contentView?.layoutSubtreeIfNeeded()
                window.contentView?.displayIfNeeded()
                CATransaction.flush()
                let done = CACurrentMediaTime()
                opened.append((done - asked) * 1000)
                openMegas.append(Double(HelixPerf.instructions() &- before) / 1e6)
                if let shownAt {
                    let layout = layoutAt - layoutBefore
                    replies.append((HelixPerf.appliedAt - asked) * 1000)
                    trees.append((shownAt - HelixPerf.appliedAt) * 1000 - layout)
                    layouts.append(layout)
                    rests.append((done - shownAt) * 1000)
                }
                awaited = nil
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
            "main_mi": Double(HelixPerf.instructions() &- instructions) / 1e6,
            "busy_over_8": stalls.filter { $0 > 8.33 }.count,
            "passes": Self.summary(passMegas), "update_ms": Self.summary(updatePasses), "update_mi": Self.summary(updateMegas),
            "slowest": slowest.map { ["ms": $0.ms.rounded(), "phases": $0.phases.mapValues { ($0 * 10).rounded() / 10 }] as HelixObject },
            "redraws": redraws,
            "snapshots": HelixPerf.applied, "phases": Self.phases(), "view_layouts": HelixPerf.viewLayouts,
            "views": window.contentView.map { Self.views($0).count } ?? 0,
            "layers": window.contentView?.layer.map(Self.layers) ?? 0,
        ]
        if !latencies.isEmpty { result["key_ms"] = Self.summary(latencies) }
        if !scrolled.isEmpty { result["scroll_ms"] = Self.summary(scrolled) }
        if !opened.isEmpty {
            result["open_ms"] = Self.summary(opened)
            result["opened_ms"] = opened.map { $0.rounded() }
            result["open_mi"] = Self.summary(openMegas)
            result["open_split"] = ["reply": Self.summary(replies), "update": Self.summary(trees),
                                    "layout": Self.summary(layouts), "after": Self.summary(rests)] as HelixObject
        }
        if still { result["still"] = ["compared": compared, "moved": moved] }
        return result
    }
}
#endif
