import AppKit
import SwiftUI

/// A part of the transcript with what it shows.
struct TranscriptPart {
    enum Content {
        /// Prose, drawn by one text view.
        case text(MarkdownSegment)
        /// A code block, the room above it and beside it.
        case code(MarkdownCode, gap: CGFloat, lead: CGFloat)
        case table(MarkdownGrid, gap: CGFloat, lead: CGFloat)
        /// Anything else, in a SwiftUI tree of its own.
        case hosted(() -> AnyView)
        /// An answer that is read once it comes near the window.
        case folded(() -> [TranscriptPart])
    }
    let entry: TranscriptEntry
    var inset: CGFloat = 0
    /// Holds state that a new view would not have, such as a live page.
    var kept = false
    /// When it was written, in seconds since 1970. A turn's own line has none.
    var at: Int64 = 0
    var streaming = false
    let content: Content
}

/// A view that shows one part.
@MainActor protocol TranscriptCell: AnyObject {
    var view: NSView { get }
    /// `TranscriptEntry.content` of what it shows.
    var content: Int { get }
    /// The reader has used it. A new view would forget what was opened in it.
    var touched: Bool { get set }
    /// It took another height by itself, so its content does not tell its height.
    var changed: Bool { get }
    /// A new view would forget something the reader did here.
    var holds: Bool { get }
    /// Called with its new height after such a change.
    var resized: ((CGFloat) -> Void)? { get set }
    func height(width: CGFloat) -> CGFloat
    /// Its height at a new width can be known without asking the view.
    func fit(width: CGFloat)
}

/// Prose. Used again for other text once it is far from the window.
@MainActor final class TranscriptTextCell: NSView, TranscriptCell {
    let text = MarkdownTextView.make()
    private(set) var content = 0
    var touched = false
    var changed: Bool { false }
    var holds: Bool { false }
    var resized: ((CGFloat) -> Void)?
    private var gap: CGFloat = 0
    private var quotes = 0

    var view: NSView { self }
    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        addSubview(text)
    }

    required init?(coder: NSCoder) { nil }

    func show(_ segment: MarkdownSegment, content: Int, open: OpenURLAction?, reveal: MarkdownTextView.Reveal) {
        text.open = open
        self.content = content
        gap = segment.gap
        if quotes != segment.continuedQuotes || quotes > 0 { needsDisplay = true }
        quotes = segment.continuedQuotes
        if let string = segment.text { text.show(string, reveal: reveal) }
        needsLayout = true
    }

    func fit(width: CGFloat) {}

    func height(width: CGFloat) -> CGFloat {
        if text.frame.width != width { text.setFrameSize(NSSize(width: width, height: text.frame.height)) }
        return gap + text.height(width: width)
    }

    override func layout() {
        super.layout()
        let frame = NSRect(x: 0, y: gap, width: bounds.width, height: max(0, bounds.height - gap))
        if text.frame != frame { text.frame = frame }
    }

    /// Quote bars that reach up to the segment above.
    override func draw(_ dirtyRect: NSRect) {
        guard quotes > 0 else { return }
        NSColor(Color.helixFrame).setFill()
        for depth in 0..<quotes { NSRect(x: CGFloat(depth) * 14, y: 0, width: 3, height: gap).fill() }
    }
}

/// A code block.
@MainActor final class TranscriptCodeCell: TranscriptCell {
    let block = MarkdownCodeView(frame: .zero)
    private(set) var content = 0
    var touched = false
    var changed: Bool { block.wraps }
    var holds: Bool { block.holds }
    var resized: ((CGFloat) -> Void)?
    var view: NSView { block }

    init() {
        block.rewrapped = { [weak self] in
            guard let self else { return }
            self.resized?(self.block.height(width: self.block.bounds.width))
        }
    }

    func show(_ code: MarkdownCode, gap: CGFloat, lead: CGFloat, content: Int, reveal: MarkdownTextView.Reveal = .none) {
        self.content = content
        block.show(code, gap: gap, lead: lead, reveal: reveal)
    }

    func fit(width: CGFloat) {}
    func height(width: CGFloat) -> CGFloat { block.height(width: width) }
}

@MainActor final class TranscriptTableCell: TranscriptCell {
    let table = MarkdownGridView(frame: .zero)
    private(set) var content = 0
    var touched = false
    var changed: Bool { false }
    var holds: Bool { table.holds }
    var resized: ((CGFloat) -> Void)?
    var view: NSView { table }

    func show(_ grid: MarkdownGrid, gap: CGFloat, lead: CGFloat, content: Int, open: OpenURLAction?, reveal: MarkdownTextView.Reveal = .none) {
        self.content = content
        table.show(grid, gap: gap, lead: lead, open: open, reveal: reveal)
    }

    func fit(width: CGFloat) {}
    func height(width: CGFloat) -> CGFloat { table.height(width: width) }
}

/// Whether a hosted part can be seen, for marks that loop.
@MainActor @Observable final class TranscriptSight {
    var visible = true
}

/// The environment of the list, for the trees inside it.
@MainActor @Observable final class TranscriptEnvironment {
    var values = EnvironmentValues()
}

/// Any other part, in a SwiftUI tree of its own. A change in it lays out
/// neither its neighbours nor the window around the transcript.
@MainActor final class TranscriptHostCell: TranscriptCell {
    struct Root: View {
        let content: AnyView
        let width: CGFloat
        let environment: TranscriptEnvironment
        let sight: TranscriptSight
        let resized: (CGFloat) -> Void

        var body: some View {
            content
                .transformEnvironment(\.helixWindowVisible) { $0 = $0 && sight.visible }
                .frame(width: width, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }, action: resized)
                .frame(maxHeight: .infinity, alignment: .top)
                .environment(\.self, environment.values)
        }
    }

    private let host: NSHostingController<Root>
    private(set) var content: Int
    var touched = false
    private(set) var changed = false
    var holds: Bool { touched }
    let sight = TranscriptSight()
    private var shown: AnyView
    private let environment: TranscriptEnvironment
    private var width: CGFloat
    private var known: CGFloat?
    /// Its content took another height by itself.
    var resized: ((CGFloat) -> Void)?

    var view: NSView { host.view }

    init(_ shown: AnyView, content: Int, width: CGFloat, environment: TranscriptEnvironment) {
        (self.shown, self.content, self.width, self.environment) = (shown, content, width, environment)
        host = NSHostingController(rootView: Root(content: AnyView(EmptyView()), width: width, environment: environment, sight: sight, resized: { _ in }))
        host.sizingOptions = []
        host.safeAreaRegions = []
        update()
        HelixPerf.label(host.view)
        if #available(macOS 26.0, *) { host.view.layer?.preferredDynamicRange = .standard }
    }

    private func update() {
        known = nil
        host.rootView = Root(content: shown, width: width, environment: environment, sight: sight) { [weak self] height in
            guard let self, height != self.known else { return }
            if self.known != nil { self.changed = true }
            self.known = height
            self.resized?(height)
        }
    }

    func show(_ shown: AnyView, content: Int) {
        changed = false
        (self.shown, self.content) = (shown, content)
        HelixPerf.label(host.view)
        update()
    }

    func fit(width: CGFloat) {
        guard width != self.width else { return }
        self.width = width
        update()
    }

    func height(width: CGFloat) -> CGFloat {
        fit(width: width)
        if let known { return known }
        // The root fills any room it is offered and is never less than its content.
        let height = host.sizeThatFits(in: CGSize(width: width, height: 0)).height
        known = height
        return height
    }
}
