import AppKit

/// Fixture-only accounting of where the main thread spends a chat update. In a
/// product build every call is an empty inline function.
#if HELIX_UI_TESTING
@MainActor enum HelixPerf {
    /// Measures everything but the transcript.
    static let emptyTranscript = ProcessInfo.processInfo.environment["HELIX_UI_EMPTY_TRANSCRIPT"] == "1"
    /// The chat as VoiceOver gets it, without turning VoiceOver on.
    static let voiceOver = ProcessInfo.processInfo.environment["HELIX_UI_VOICEOVER"] == "1"

    /// Publishes a streamed delta to the whole window again, to compare.
    static let publishAll = ProcessInfo.processInfo.environment["HELIX_UI_PUBLISH_ALL"] == "1"

    /// Keeps the SwiftUI text for a comparison.
    nonisolated static let swiftUIText = ProcessInfo.processInfo.environment["HELIX_UI_SWIFTUI_TEXT"] == "1"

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
        enter(phase)
        defer { leave(); end(phase, start, bytes: bytes) }
        return try work()
    }

    /// The time of each phase without the phases inside it.
    private(set) static var own: [String: Double] = [:]
    private static var inside: [(phase: String, start: Double, inner: Double)] = []

    static func enter(_ phase: String) { inside.append((phase, CACurrentMediaTime() * 1000, 0)) }
    static func leave() {
        guard let (phase, start, inner) = inside.popLast() else { return }
        let whole = CACurrentMediaTime() * 1000 - start
        own[phase, default: 0] += whole - inner
        if !inside.isEmpty { inside[inside.count - 1].inner += whole }
    }

    /// What kinds of parts were given new contents since the last reset.
    static var changed = Set<String>()
    /// The kind of the SwiftUI part that is being made.
    private static var hosting = "row"
    static func hosting(_ kind: @autoclosure () -> String) { hosting = kind() }
    static func label(_ view: NSView) {
        changed.insert(hosting)
        view.identifier = NSUserInterfaceItemIdentifier("helix " + hosting)
        hosting = "row"
        if hooked { hook(Swift.type(of: view), #selector(NSView.layout)) { "layout " + (($0 as? NSView)?.identifier?.rawValue.dropFirst(6) ?? "") } }
    }

    private static var hooked = false
    private static var hooks = Set<String>()

    /// Times a method without arguments as a phase of its own.
    private static func hook(_ type: AnyClass, _ selector: Selector, _ name: @escaping (AnyObject) -> String) {
        guard hooks.insert("\(ObjectIdentifier(type)) \(selector)").inserted, let method = class_getInstanceMethod(type, selector) else { return }
        typealias Call = @convention(c) (AnyObject, Selector) -> Void
        let original = unsafeBitCast(method_getImplementation(method), to: Call.self)
        let block: @convention(block) (AnyObject) -> Void = { object in
            MainActor.assumeIsolated {
                enter(name(object))
                original(object, selector)
                leave()
            }
        }
        if !class_addMethod(type, selector, imp_implementationWithBlock(block), method_getTypeEncoding(method)) {
            method_setImplementation(method, imp_implementationWithBlock(block))
        }
    }

    /// Splits what AppKit does after a change: constraints, layout and drawing.
    static func watchWindow(_ window: NSWindow) {
        hooked = true
        hook(Swift.type(of: window), #selector(NSWindow.layoutIfNeeded)) { _ in "window layout" }
        hook(Swift.type(of: window), #selector(NSWindow.updateConstraintsIfNeeded)) { _ in "constraints" }
        hook(MarkdownTextView.self, #selector(NSView.layout)) { _ in "layout text" }
        if let layer = NSClassFromString("_NSViewBackingLayer") ?? NSClassFromString("NSViewBackingLayer") {
            hook(layer, #selector(CALayer.display)) { layer in
                "draw " + ((layer as? CALayer)?.delegate.map { String(String(describing: Swift.type(of: $0)).prefix(28)) } ?? "")
            }
        }
        hook(CALayer.self, #selector(CALayer.display)) { "draw " + String(String(describing: Swift.type(of: $0)).prefix(28)) }
    }

    static func snapshotApplied(_ thread: String) {
        applied += 1
        appliedThread = thread
        appliedAt = CACurrentMediaTime()
    }

    static func reset() {
        totals = [:]
        viewLayouts = 0
        own = [:]
        changed = []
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
    static let voiceOver = false
    static let publishAll = false
    nonisolated static let swiftUIText = false
    @inline(__always) static func mark() -> Mark { Mark() }
    @inline(__always) static func end(_ phase: String, _ mark: Mark, bytes: Int = 0) {}
    @inline(__always) static func time<T>(_ phase: String, bytes: Int = 0, _ work: () throws -> T) rethrows -> T { try work() }
    @inline(__always) static func snapshotApplied(_ thread: String) {}
    @inline(__always) static func hosting(_ kind: @autoclosure () -> String) {}
    @inline(__always) static func label(_ view: NSView) {}
}
#endif
