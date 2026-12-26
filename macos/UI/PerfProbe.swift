import AppKit

/// Fixture-only accounting of where the main thread spends a chat update. In a
/// product build every call is an empty inline function.
#if HELIX_UI_TESTING
@MainActor enum HelixPerf {
    /// Measures everything but the transcript.
    static let emptyTranscript = ProcessInfo.processInfo.environment["HELIX_UI_EMPTY_TRANSCRIPT"] == "1"

    /// Publishes a streamed delta to the whole window again, to compare.
    static let publishAll = ProcessInfo.processInfo.environment["HELIX_UI_PUBLISH_ALL"] == "1"

    /// Keeps the SwiftUI text for a comparison.
    nonisolated static let swiftUIText = ProcessInfo.processInfo.environment["HELIX_UI_SWIFTUI_TEXT"] == "1"

    /// The SwiftUI list in a page of its own for each chat, to compare.
    static let swiftUIList = ProcessInfo.processInfo.environment["HELIX_UI_SWIFTUI_LIST"] == "1"

    struct Mark { let ms: Double, instructions: UInt64 }
    struct Total { var count = 0, ms = 0.0, instructions: UInt64 = 0, bytes = 0 }

    private(set) static var totals: [String: Total] = [:]
    private(set) static var applied = 0
    /// The chat of the last applied snapshot, and when it arrived.
    private(set) static var appliedThread = ""
    private(set) static var appliedAt = 0.0
    private(set) static var viewLayouts = 0

    private typealias Counts = @convention(c) (Int32, UnsafeMutableRawPointer, Int) -> Int32
    /// Instructions and cycles of this thread. The call is not in the SDK.
    private static let selfcounts: Counts? = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "thread_selfcounts")
        .map { unsafeBitCast($0, to: Counts.self) }

    static func instructions() -> UInt64 {
        var values: (UInt64, UInt64) = (0, 0)
        _ = withUnsafeMutableBytes(of: &values) { selfcounts?(1, $0.baseAddress!, $0.count) }
        return values.0
    }

    static func mark() -> Mark { Mark(ms: CACurrentMediaTime() * 1000, instructions: instructions()) }

    static func end(_ phase: String, _ mark: Mark, bytes: Int = 0) {
        let now = self.mark()
        var total = totals[phase] ?? Total()
        total.count += 1
        total.ms += now.ms - mark.ms
        total.instructions += now.instructions &- mark.instructions
        total.bytes += bytes
        totals[phase] = total
    }

    static func time<T>(_ phase: String, bytes: Int = 0, _ work: () throws -> T) rethrows -> T {
        let start = mark()
        defer { end(phase, start, bytes: bytes) }
        return try work()
    }

    static func snapshotApplied(_ thread: String) {
        applied += 1
        appliedThread = thread
        appliedAt = CACurrentMediaTime()
    }

    static func reset() {
        totals = [:]
        viewLayouts = 0
    }

    private static var counting = false
    private static var timed = Set<ObjectIdentifier>()
    private static var inLayout = false

    /// Counts the layout of every view, and times that of the hosting view,
    /// which holds the SwiftUI layout of the window.
    static func watchLayout(of root: NSView) {
        let selector = #selector(NSView.layout)
        typealias Layout = @convention(c) (AnyObject, Selector) -> Void
        if !counting, let method = class_getInstanceMethod(NSView.self, selector) {
            counting = true
            let original = unsafeBitCast(method_getImplementation(method), to: Layout.self)
            let block: @convention(block) (AnyObject) -> Void = { view in
                MainActor.assumeIsolated { viewLayouts += 1 }
                original(view, selector)
            }
            method_setImplementation(method, imp_implementationWithBlock(block))
        }
        let type: AnyClass = Swift.type(of: root)
        guard timed.insert(ObjectIdentifier(type)).inserted, let method = class_getInstanceMethod(type, selector) else { return }
        let original = unsafeBitCast(method_getImplementation(method), to: Layout.self)
        let block: @convention(block) (AnyObject) -> Void = { view in
            MainActor.assumeIsolated {
                if inLayout { return original(view, selector) }
                inLayout = true
                time("layout") { original(view, selector) }
                inLayout = false
            }
        }
        if !class_addMethod(type, selector, imp_implementationWithBlock(block), method_getTypeEncoding(method)) {
            method_setImplementation(method, imp_implementationWithBlock(block))
        }
    }
}
#else
@MainActor enum HelixPerf {
    struct Mark {}
    static let emptyTranscript = false
    static let publishAll = false
    static let swiftUIList = false
    nonisolated static let swiftUIText = false
    @inline(__always) static func mark() -> Mark { Mark() }
    @inline(__always) static func end(_ phase: String, _ mark: Mark, bytes: Int = 0) {}
    @inline(__always) static func time<T>(_ phase: String, bytes: Int = 0, _ work: () throws -> T) rethrows -> T { try work() }
    @inline(__always) static func snapshotApplied(_ thread: String) {}
}
#endif
