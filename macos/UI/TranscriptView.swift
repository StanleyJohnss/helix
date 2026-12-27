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
        NSColor(Color.helixControl.opacity(0.55)).setFill()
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

/// The transcript: a list of parts, of which only those near the window have
/// views. All changes go through `change`, which lays out and scrolls at once.
@MainActor final class TranscriptView: NSScrollView, MarkdownKeyScroller {
    final class Document: NSView {
        weak var owner: TranscriptView?
        override var isFlipped: Bool { true }

        /// A click may open or change something in a part.
        override func hitTest(_ point: NSPoint) -> NSView? {
            let hit = super.hitTest(point)
            if let hit, let type = NSApp.currentEvent?.type, [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains(type) {
                owner?.touch(hit)
            }
            return hit
        }

        private var tracking: NSTrackingArea?

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self)
            addTrackingArea(area)
            tracking = area
        }

        override func mouseMoved(with event: NSEvent) { owner?.hover(event.locationInWindow) }
        override func mouseEntered(with event: NSEvent) { owner?.hover(event.locationInWindow) }
        override func mouseExited(with event: NSEvent) { owner?.hover(nil) }

        /// Views come and go as the reader scrolls. A screen reader gets them
        /// from top to bottom.
        override func accessibilityChildren() -> [Any]? {
            guard let owner else { return nil }
            return NSAccessibility.unignoredChildren(from: owner.ordered)
        }
    }

    static let column: CGFloat = 744, margin: CGFloat = 28

    private(set) var parts: [TranscriptPart] = []
    private var layout = TranscriptLayout()
    private var cells: [String: TranscriptCell] = [:]
    private var spare: [TranscriptTextCell] = [], spareCode: [TranscriptCodeCell] = [], spareTables: [TranscriptTableCell] = []
    private let document = Document()
    /// A change of ours moves the clip view too.
    private var working = false
    private var clipSize = CGSize.zero
    private var lastY: CGFloat = 0
    /// From the start of a trackpad or scroller gesture to its end.
    private var gesture = false
    /// The chat stays at its end.
    private(set) var following = true
    /// The end of a passage is not the latest message.
    var canFollow = true
    private let environment = TranscriptEnvironment()
    /// What the hosted trees can tell apart in the environment.
    private var signature = 0
    /// VoiceOver reads the whole chat, so then every part has its view.
    private var mountsAll = false
    /// Rows that have just come and rise into place.
    private var arriving = Set<String>()
    /// From choosing a different chat until its first layout is in place.
    private var switching = false
    /// Only changes received in this pass. Scrolling or returning to a chat
    /// must not play an earlier burst again.
    private var reveals: [String: MarkdownTextView.Reveal] = [:]
    /// When the reader last opened something. Its rows rise into place too.
    var unfolded = -1.0
    /// The pointer came to a row, or left it.
    var hovered: ((_ row: String, _ inside: Bool) -> Void)?
    private var hovering: String?
    #if HELIX_UI_TESTING
    /// The rows that show themselves under the pointer.
    var hovers: (() -> [String])?
    var streamed: (() -> Int)?
    var compare: (() -> (rows: String, parts: String)?)?
    #endif
    /// After every change of place or size.
    var placed: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        contentView = NSClipView()
        contentView.drawsBackground = false
        drawsBackground = false
        borderType = .noBorder
        hasVerticalScroller = true
        autohidesScrollers = true
        hasHorizontalScroller = false
        horizontalScrollElasticity = .none
        automaticallyAdjustsContentInsets = false
        document.owner = self
        documentView = document
        contentView.postsBoundsChangedNotifications = true
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: contentView)
        center.addObserver(self, selector: #selector(gestureBegan), name: NSScrollView.willStartLiveScrollNotification, object: self)
        center.addObserver(self, selector: #selector(gestureEnded), name: NSScrollView.didEndLiveScrollNotification, object: self)
    }

    required init?(coder: NSCoder) { nil }

    // MARK: Geometry

    private var columnWidth: CGFloat { min(Self.column, clipSize.width - Self.margin * 2).rounded(.down) }
    private var columnX: CGFloat { ((clipSize.width - columnWidth) / 2).rounded(.down) }

    var ordered: [NSView] {
        cells.compactMap { id, cell in layout.index(of: id).map { ($0, cell.view) } }.sorted { $0.0 < $1.0 }.map(\.1)
    }

    /// How far the end is below the window.
    var gap: CGFloat { document.frame.height - contentView.bounds.maxY }

    /// Allow only rounding to the nearest backing pixel. A one-pixel
    /// movement away from the end belongs to the reader.
    private var atEnd: Bool {
        document.frame.height <= clipSize.height || gap <= 0.5 / (window?.backingScaleFactor ?? 1)
    }

    override func tile() {
        super.tile()
        let size = contentView.bounds.size
        guard size != clipSize, size.width > 100, size.height > 0 else { return }
        stopMotion()
        clipSize = size
        guard !working else { return DispatchQueue.main.async { [weak self] in self?.change { _ in } } }
        change { _ in }
    }

    // MARK: Changes

    private enum Motion { case none, growth, jump }

    /// Applies a change, lays out what the window shows and scrolls, all before
    /// the next frame.
    private func change(_ motion: Motion = .none, _ body: (inout TranscriptLayout) -> Void) {
        guard clipSize.width > 0 else { return body(&layout) }
        precondition(!working, "The transcript changed during a change")
        working = true
        defer { working = false }
        let animate = motion != .none && following && !gesture && canAnimate
        // Measure displacement from a visible line. Resolving a height above
        // the window can change the whole document without moving that line.
        let before = animate && motion == .growth ? place : nil
        let jump = animate && motion == .jump ? max(0, gap) : 0
        // Moved and not copied, or every change would copy the whole chat.
        var next = TranscriptLayout()
        swap(&next, &layout)
        next.viewport = clipSize.height
        next.resize(to: columnWidth, known: height(known:))
        body(&next)
        settle(&next)
        var distance = jump
        if let before, let index = next.index(of: before.part) {
            distance = next.origin() - next.top(index) - before.offset
        }
        var above: CGFloat = 0
        if abs(distance) > 0.01 {
            // Continue from the presentation position. On a jump through a
            // long history, load and ease in only the destination.
            let travel = max(0, distance + motionOffset)
            above = min(next.origin(), travel > clipSize.height ? clipSize.height / 4 : travel)
            if above > 0 {
                settle(&next, margin: above)
                above = min(above, next.origin())
            }
            if above == 0 { stopMotion() }
        }
        put(&next, at: next.origin(), above: above)
        if above > 0 { ease(from: above) }
        if following { next.follow() }
        layout = next
        placed?()
        rest()
        hover()
    }

    private func settle(_ next: inout TranscriptLayout, clamp: Bool = true, margin: CGFloat = 0) {
        next.settle(margin: mountsAll ? 1e9 : margin, clamp: clamp, known: height(known:)) { index, _ in measure(index) }
    }

    /// Only what comes near the window needs a view to be measured with.
    private func measure(_ index: Int, near: Bool = true) -> TranscriptLayout.Measure {
        if case .folded(let read) = parts[index].content {
            var read = HelixPerf.time("read") { read() }
            if read.isEmpty { read = [TranscriptPart(entry: TranscriptEntry(id: parts[index].entry.id, row: parts[index].entry.row, content: 0, estimate: 0), content: .hosted { AnyView(EmptyView()) })] }
            parts.replaceSubrange(index...index, with: read)
            return .parts(read.map(\.entry))
        }
        let part = parts[index]
        // A mounted part just outside the window may still show an earlier
        // packet. Update it before measuring the new content.
        let mounted = near || cells[part.entry.id] != nil
        let cell = mounted ? mount(part) : make(part)
        let height = HelixPerf.time("measure") { cell.height(width: columnWidth - part.inset) }
        if !cell.holds, !cell.changed { remember(part.entry, height) }
        if !mounted { keep(cell) }
        return .height(height)
    }

    private func put(_ next: inout TranscriptLayout, at y: CGFloat, above: CGFloat = 0) {
        let size = NSSize(width: clipSize.width, height: max(next.height(), clipSize.height))
        if document.frame.size != size { document.setFrameSize(size) }
        let window = mountsAll ? -1e9...1e9 : (y - clipSize.height * 2)...(y + clipSize.height * 3)
        let shown = next.range(from: y, to: y + clipSize.height)
        let needed = above > 0 ? next.range(from: y - above, to: y + clipSize.height) : shown
        for index in mountsAll ? 0..<parts.count : needed where !parts[index].entry.folded { _ = mount(parts[index]) }
        for (id, cell) in cells {
            guard let index = next.index(of: id) else { unmount(id, cell); continue }
            let (top, height) = next.frame(index)
            if !window.overlaps(top...(top + height)), !keeps(parts[index], cell) { unmount(id, cell); continue }
            let inset = parts[index].inset
            let frame = NSRect(x: columnX + inset, y: top, width: columnWidth - inset, height: height)
            cell.fit(width: frame.width)
            if cell.view.frame != frame { cell.view.frame = frame }
            if let table = cell as? TranscriptTableCell {
                table.table.reveal(mountsAll ? nil : (y - clipSize.height - top)...(y + clipSize.height * 2 - top))
            }
            if cell.view.superview == nil { document.addSubview(cell.view) }
            if let host = cell as? TranscriptHostCell, host.sight.visible != shown.contains(index) { host.sight.visible = shown.contains(index) }
        }
        if contentView.bounds.minY != y {
            contentView.scroll(to: NSPoint(x: 0, y: y))
            reflectScrolledClipView(contentView)
        }
        lastY = contentView.bounds.minY
    }

    // MARK: Heights

    /// A wide block is taller with a scroll bar that is always visible.
    private struct Known: Hashable { let content: Int, width: CGFloat, bar = MarkdownSideways.bar }
    private static var heights: [Known: CGFloat] = [:]

    private func height(known entry: TranscriptEntry) -> CGFloat? {
        // A hosted view can keep its state across updates. A formula may
        // already be drawn where another instance measured a placeholder.
        if let cell = cells[entry.id], cell.holds || cell.changed || (cell is TranscriptHostCell && cell.content != entry.content) {
            return nil
        }
        return Self.heights[Known(content: entry.content, width: columnWidth)]
    }

    private func remember(_ entry: TranscriptEntry, _ height: CGFloat) {
        if Self.heights.count > 20_000 { Self.heights = [:] }
        Self.heights[Known(content: entry.content, width: columnWidth)] = height
    }

    // MARK: Views

    fileprivate func cell(_ id: String) -> TranscriptCell? { cells[id] }
    fileprivate var mounted: Int { cells.count }

    private func prepareReveals(_ next: [TranscriptPart]) {
        guard !parts.isEmpty, environment.values.allowsMarkdownMotion else { return }
        for part in next where part.streaming {
            let id = part.entry.id
            if let old = cells[id] {
                if old.content != part.entry.content { reveals[id] = .append }
            } else if layout.index(of: id) == nil {
                reveals[id] = .first
            }
        }
    }

    /// Completion can leave the rendered string identical down to its attributes.
    func finishReveals(in row: String? = nil) {
        for (id, cell) in cells {
            if let row {
                guard let index = layout.index(of: id), layout.entries[index].row == row else { continue }
            }
            (cell as? TranscriptTextCell)?.text.finishReveal()
            (cell as? TranscriptCodeCell)?.block.text.finishReveal()
            (cell as? TranscriptTableCell)?.table.finishReveal()
        }
    }

    private func mount(_ part: TranscriptPart) -> TranscriptCell {
        let id = part.entry.id
        if let cell = cells[id] {
            if cell.content == part.entry.content { return cell }
            switch (part.content, cell) {
            case (.text(let segment), let cell as TranscriptTextCell):
                cell.show(segment, content: part.entry.content, open: environment.values.openURL, reveal: reveals[id] ?? .none)
                return cell
            case (.code(let code, let gap, let lead), let cell as TranscriptCodeCell):
                cell.show(code, gap: gap, lead: lead, content: part.entry.content, reveal: reveals[id] ?? .none)
                return cell
            case (.table(let grid, let gap, let lead), let cell as TranscriptTableCell):
                cell.show(grid, gap: gap, lead: lead, content: part.entry.content, open: environment.values.openURL, reveal: reveals[id] ?? .none)
                return cell
            case (.hosted(let view), let cell as TranscriptHostCell):
                cell.show(view(), content: part.entry.content)
                return cell
            default: unmount(id, cell)
            }
        }
        let cell = make(part)
        cell.resized = { [weak self, weak cell] height in
            if let self, let cell { self.resized(id, cell, height) }
        }
        cells[id] = cell
        if let host = cell as? TranscriptHostCell {
            // Joining the window changes its environment, so it is measured there.
            host.view.frame = NSRect(x: columnX + part.inset, y: -10_000, width: columnWidth - part.inset, height: part.entry.estimate)
            document.addSubview(host.view)
        }
        if !part.streaming && arriving.contains(part.entry.row) { rise(cell.view) }
        return cell
    }

    /// Lets a new row arrive without moving anything around it.
    private func rise(_ view: NSView) {
        guard environment.values.allowsMarkdownMotion else { return }
        view.wantsLayer = true
        let fade = CABasicAnimation(keyPath: "opacity"), move = CABasicAnimation(keyPath: "transform.translation.y")
        fade.fromValue = 0
        move.fromValue = 6
        for animation in [fade, move] {
            animation.duration = 0.28
            animation.timingFunction = CAMediaTimingFunction(controlPoints: 0.16, 1, 0.3, 1)
            view.layer?.add(animation, forKey: animation.keyPath)
        }
    }

    private func make(_ part: TranscriptPart) -> TranscriptCell {
        HelixPerf.time("make") {
            switch part.content {
            case .text(let segment):
                let cell = spare.popLast() ?? TranscriptTextCell(frame: .zero)
                cell.show(segment, content: part.entry.content, open: environment.values.openURL, reveal: reveals[part.entry.id] ?? .none)
                return cell
            case .code(let code, let gap, let lead):
                let cell = spareCode.popLast() ?? TranscriptCodeCell()
                cell.show(code, gap: gap, lead: lead, content: part.entry.content, reveal: reveals[part.entry.id] ?? .none)
                return cell
            case .table(let grid, let gap, let lead):
                let cell = spareTables.popLast() ?? TranscriptTableCell()
                cell.show(grid, gap: gap, lead: lead, content: part.entry.content, open: environment.values.openURL, reveal: reveals[part.entry.id] ?? .none)
                return cell
            case .hosted(let view):
                return TranscriptHostCell(view(), content: part.entry.content, width: columnWidth - part.inset, environment: environment)
            case .folded: fatalError("A folded answer has no view.")
            }
        }
    }

    private func unmount(_ id: String, _ cell: TranscriptCell) {
        cells[id] = nil
        // A quick switch can reuse this cell before its entrance finishes.
        cell.view.layer?.removeAnimation(forKey: "opacity")
        cell.view.layer?.removeAnimation(forKey: "transform.translation.y")
        cell.view.removeFromSuperview()
        // A change can come out of the layout of this very view.
        DispatchQueue.main.async { withExtendedLifetime(cell) {} }
        keep(cell)
    }

    private static var warmed = false

    /// The first block of each kind takes three times as long as the next. One of each
    /// is made while nothing happens, one after the other.
    private func warm() {
        guard !Self.warmed else { return }
        Self.warmed = true
        let type = environment.values.helixType
        let work: [() -> Void] = [
            { [weak self] in
                let cell = TranscriptCodeCell()
                cell.show(MarkdownCode("let a = 1", language: "swift", type: type, highlighted: true), gap: 0, lead: 0, content: 0)
                _ = cell.height(width: 600)
                self?.keep(cell)
            }, { [weak self] in
                let cell = TranscriptTableCell()
                let table = MarkdownBlock.Table(columns: [.left], rows: [[0: AttributedString("A")], [0: AttributedString("1")]])
                cell.show(MarkdownGrid(table, type: type), gap: 0, lead: 0, content: 0, open: nil)
                _ = cell.height(width: 600)
                self?.keep(cell)
            }, {
                let formula = MarkdownFormula(source: "\\int_0^1 x^2 = \\frac{1}{3}").environment(\.helixType, type)
                _ = NSHostingController(rootView: formula).sizeThatFits(in: CGSize(width: 600, height: 1_000))
            },
        ]
        for (index, item) in work.enumerated() {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1 + Double(index) * 0.1, execute: item)
        }
    }

    /// Text views are used again. Making one takes longer than filling it.
    private func keep(_ cell: TranscriptCell) {
        cell.resized = nil
        cell.touched = false
        if let text = cell as? TranscriptTextCell, spare.count < 24 { spare.append(text) }
        if let code = cell as? TranscriptCodeCell, spareCode.count < 12 {
            code.block.reuse()
            spareCode.append(code)
        }
        if let table = cell as? TranscriptTableCell, spareTables.count < 8 {
            table.table.reuse()
            spareTables.append(table)
        }
    }

    private func keeps(_ part: TranscriptPart, _ cell: TranscriptCell) -> Bool {
        part.kept || cell.holds || hasFocus(cell)
    }

    private func hasFocus(_ cell: TranscriptCell) -> Bool {
        (window?.firstResponder as? NSView)?.isDescendant(of: cell.view) == true
    }

    private func touch(_ view: NSView) {
        for cell in cells.values where view.isDescendant(of: cell.view) { cell.touched = true }
    }

    /// Something in a part was opened, or its content arrived later.
    private func resized(_ id: String, _ cell: TranscriptCell, _ height: CGFloat) {
        guard cells[id] === cell else { return }
        // The keyboard opens things too.
        if hasFocus(cell) { cell.touched = true }
        guard !working else {
            DispatchQueue.main.async { [weak self, weak cell] in
                if let self, let cell { self.resized(id, cell, height) }
            }
            return
        }
        guard let index = layout.index(of: id) else { return }
        guard abs(layout.frame(index).height - height) > 0.01 || !layout.isExact(index) else { return }
        // A formula can replace its placeholder after measurement. Keep its
        // final height for a return above it, never a reader's local changes.
        let part = parts[index]
        if cell is TranscriptHostCell, cell.content == part.entry.content, !part.streaming, !keeps(part, cell) {
            remember(part.entry, height)
        }
        // A first visit can still finish measuring during the transition.
        let growing = part.streaming || document.layer?.animation(forKey: Self.switchKey) != nil
        change(growing ? .growth : .none) { $0.measured(index, height) }
    }

    // MARK: Scrolling

    private var canAnimate: Bool {
        !inLiveResize && !mountsAll && environment.values.allowsMarkdownMotion && window != nil
    }

    private static let motionKey = "helix.follow"
    private static let switchKey = "helix.switch"

    /// Layout, the scroller and the saved anchor reach the new end together.
    /// Core Animation moves the document layer without laying out the rows again.
    private func ease(from distance: CGFloat) {
        if document.layer == nil { document.wantsLayer = true }
        guard let layer = document.layer else { return }
        let motion = CABasicAnimation(keyPath: "transform.translation.y")
        motion.fromValue = distance
        motion.toValue = 0
        // Give a large block a little more time than a single new line.
        motion.duration = min(0.22, 0.13 + distance * 0.0004)
        motion.timingFunction = CAMediaTimingFunction(name: .easeOut)
        layer.add(motion, forKey: Self.motionKey)
    }

    private var motionOffset: CGFloat {
        guard let layer = document.layer, let motion = layer.animation(forKey: Self.motionKey) as? CABasicAnimation else { return 0 }
        // Two updates can land in one transaction. Core Animation sets the
        // start time at commit, so the presentation layer can still be a frame behind.
        if motion.beginTime == 0 { return motion.fromValue as? CGFloat ?? 0 }
        return layer.presentation()?.transform.m42 ?? 0
    }

    private func stopMotion() { document.layer?.removeAnimation(forKey: Self.motionKey) }

    /// Clicks and selections use AppKit coordinates. Put the clip view where
    /// the user sees it before AppKit chooses a text view or a button.
    override func hitTest(_ point: NSPoint) -> NSView? {
        if !working, let event = NSApp.currentEvent,
           [.leftMouseDown, .otherMouseDown, .rightMouseDown].contains(event.type),
           contentView.bounds.contains(contentView.convert(point, from: superview)) {
            let offset = motionOffset
            if offset > 0 {
                stopMotion()
                contentView.scroll(to: NSPoint(x: 0, y: max(0, lastY - offset)))
                reflectScrolledClipView(contentView)
            }
        }
        return super.hitTest(point)
    }

    @objc private func gestureBegan() { gesture = true }
    @objc private func gestureEnded() {
        gesture = false
        // Resume measuring distant rows. Lifting a finger never changes the anchor.
        rest()
    }

    func setFollowing(_ end: Bool) {
        stopMotion()
        following = end && canFollow
        if following { change { $0.follow() } } else { layout.hold(at: contentView.bounds.minY) }
        placed?()
    }

    @objc private func scrolled() {
        var y = contentView.bounds.minY
        let down = y > lastY
        // Another window size moves the page before `tile` hears of it.
        guard !working, !parts.isEmpty, y != lastY, contentView.bounds.size == clipSize else { return }
        working = true
        defer { working = false }
        if !down, !atEnd, following {
            // Keep the line that was on screen as the reader took over.
            following = false
            let offset = motionOffset
            if offset > 0 { y = max(0, y - offset) }
            stopMotion()
        }
        var next = layout
        next.hold(at: y, seenAt: lastY)
        let held = next.origin(of: next.anchor)
        settle(&next, clamp: false)
        // Only what turned out taller or shorter above moves the page. It can
        // stand past either end while it bounces.
        let place = y + next.origin(of: next.anchor) - held
        put(&next, at: place)
        next.hold(at: place)
        if down, atEnd { following = canFollow }
        if following { next.follow() }
        layout = next
        placed?()
        rest()
        hover()
    }

    // MARK: Keyboard

    /// Keys that nothing inside the chat has used.
    override func keyDown(with event: NSEvent) {
        guard event.modifierFlags.isDisjoint(with: [.command, .control, .option]), scroll(with: event) else { return super.keyDown(with: event) }
    }

    func scroll(with event: NSEvent) -> Bool {
        let page = clipSize.height - 40, y = contentView.bounds.minY, back = event.modifierFlags.contains(.shift)
        // Shift extends a selection.
        guard !back || event.charactersIgnoringModifiers == " " else { return false }
        let to: CGFloat
        switch event.specialKey {
        case .pageUp: to = y - page
        case .pageDown: to = y + page
        case .upArrow: to = y - 40
        case .downArrow: to = y + 40
        case .home: to = 0
        case .end: to = .infinity
        default:
            guard event.charactersIgnoringModifiers == " " else { return false }
            to = back ? y - page : y + page
        }
        contentView.scroll(to: NSPoint(x: 0, y: min(max(0, to), max(0, document.frame.height - clipSize.height))))
        reflectScrolledClipView(contentView)
        return true
    }

    // MARK: Contents

    /// Which fonts and colors the parts are made with.
    var look = 0

    /// The place to save.
    var place: TranscriptPlace? {
        var layout = layout
        let y = contentView.bounds.minY
        guard let index = layout.first(at: y) else { return nil }
        let frame = layout.frame(index)
        return TranscriptPlace(row: layout.entries[index].row, part: layout.entries[index].id, offset: y - frame.top,
                               height: frame.height, width: columnWidth, look: look)
    }

    /// Where a row begins in the window.
    func position(of row: String) -> CGFloat? {
        var layout = layout
        return layout.index(ofRow: row).map { layout.top($0) - contentView.bounds.minY }
    }

    /// Keep this row where it is, if it can be seen.
    func hold(row: String) {
        guard let place = position(of: row), place < clipSize.height, let index = layout.index(ofRow: row) else { return }
        layout.hold(layout.entries[index].id, offset: -place)
    }

    /// New contents. The clicked row, if any, stays where it is in the window. The
    /// chat follows its end again only if that is where the new height leaves it.
    func show(_ next: [TranscriptPart], holding row: String? = nil) {
        if !switching {
            let old = Set(layout.entries.map(\.row)), now = Date().timeIntervalSince1970
            let opening = CACurrentMediaTime() - unfolded < 0.4
            for part in next where part.at > 0 && (opening || abs(now - Double(part.at)) < 2.5) && !old.contains(part.entry.row) {
                arriving.insert(part.entry.row)
            }
        }
        prepareReveals(next)
        defer { arriving = []; reveals = [:] }
        let place = row.flatMap(position)
        if place != nil {
            stopMotion()
            following = false
        }
        replace(next) { layout in
            if let row, let place, let index = layout.index(ofRow: row) { layout.hold(layout.entries[index].id, offset: -place) }
        }
        if place != nil { followAtEnd() }
    }

    /// New contents of one row. False if the list does not have that row.
    func show(_ next: [TranscriptPart], for row: String) -> Bool {
        guard let last = parts.lastIndex(where: { $0.entry.row == row }) else { return false }
        prepareReveals(next)
        defer { reveals = [:] }
        var first = last
        while first > 0, parts[first - 1].entry.row == row { first -= 1 }
        let streaming = parts[last].streaming || next.last?.streaming == true
        parts.replaceSubrange(first...last, with: next)
        change(streaming ? .growth : .none) { $0.replace(first..<(last + 1), with: next.map(\.entry), known: height(known:)) }
        return true
    }

    /// New contents, with the window at a place in them.
    func show(_ next: [TranscriptPart], at place: TranscriptPlace) {
        stopMotion()
        following = false
        replace(next) { layout in
            guard let index = layout.index(of: place.part) ?? layout.index(ofRow: place.row) else { return }
            guard layout.entries[index].id == place.part else { return layout.hold(layout.entries[index].id, offset: 0) }
            // Another width or font wraps the text elsewhere. Text that has only grown did not move.
            if place.width == columnWidth, place.look == look { layout.hold(place.part, offset: place.offset) }
            else { layout.hold(place.part, offset: place.offset, of: place.height) }
        }
        if place.offset == 0 { followAtEnd() }
    }

    private func replace(_ next: [TranscriptPart], then body: (inout TranscriptLayout) -> Void) {
        let streaming = parts.last?.streaming == true || next.last?.streaming == true
        parts = next
        change(streaming ? .growth : .none) {
            $0.replace(with: next.map(\.entry), known: height(known:))
            body(&$0)
        }
        guard switching else { return }
        switching = false
        guard canAnimate, !parts.isEmpty else { return }
        // Only the destination fades in. Its saved position, scroll bar,
        // selection and composer are already at their final coordinates.
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.45
        fade.toValue = 1
        fade.duration = 0.14
        fade.timingFunction = CAMediaTimingFunction(name: .easeOut)
        if document.layer == nil { document.wantsLayer = true }
        document.layer?.add(fade, forKey: Self.switchKey)
    }

    private func followAtEnd() {
        guard canFollow, clipSize.height > 0, atEnd else { return }
        following = true
        layout.follow()
        placed?()
    }

    func follow() {
        following = canFollow
        change(.jump) { $0.follow() }
    }

    func use(_ values: EnvironmentValues, mountsAll: Bool) {
        var hasher = Hasher()
        hasher.combine(values.colorScheme)
        hasher.combine(values.colorSchemeContrast)
        hasher.combine(values.accessibilityReduceMotion)
        hasher.combine(values.accessibilityVoiceOverEnabled)
        hasher.combine(values.accessibilityDifferentiateWithoutColor)
        hasher.combine(values.accessibilityReduceTransparency)
        hasher.combine(values.helixWindowVisible)
        hasher.combine(values.helixType)
        hasher.combine(values.controlActiveState)
        hasher.combine(values.isEnabled)
        hasher.combine(values.locale)
        let next = hasher.finalize()
        if next != signature {
            signature = next
            environment.values = values
            if !values.allowsMarkdownMotion { finishReveals() }
        }
        if mountsAll != self.mountsAll {
            self.mountsAll = mountsAll
            change { _ in }
        }
        if !canAnimate {
            stopMotion()
            document.layer?.removeAnimation(forKey: Self.switchKey)
        }
    }

    /// The row under the pointer shows its actions.
    fileprivate func hover(_ point: NSPoint?) {
        var row: String?
        if let point, contentView.bounds.contains(contentView.convert(point, from: nil)) {
            let place = document.convert(point, from: nil)
            var layout = layout
            if place.x >= columnX, place.x < columnX + columnWidth, let index = layout.range(from: place.y, to: place.y + 1).first {
                row = layout.entries[index].row
            }
        }
        guard row != hovering else { return }
        if let hovering { hovered?(hovering, false) }
        hovering = row
        if let row { hovered?(row, true) }
    }

    /// The page moved under the pointer.
    private func hover() {
        guard hovering != nil || gesture, let window else { return }
        hover(window.mouseLocationOutsideOfEventStream)
    }

    /// Another chat or another appearance.
    func clear(switching: Bool) {
        self.switching = switching
        document.layer?.removeAnimation(forKey: Self.switchKey)
        stopMotion()
        finishReveals()
        gesture = false
        unfolded = -1
        for (id, cell) in cells { unmount(id, cell) }
        if let hovering { hovered?(hovering, false) }
        hovering = nil
        parts = []
        layout = TranscriptLayout()
        following = true
    }

    // MARK: The rest, in short steps

    private var resting = false

    /// Views just outside the window, then the heights of everything else.
    private func rest() {
        guard !resting else { return }
        resting = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.012) { [weak self] in
            guard let self else { return }
            self.resting = false
            self.step()
        }
    }

    private func step() {
        guard window != nil, clipSize.width > 0, !inLiveResize, !isHiddenOrHasHiddenAncestor, !working else { return }
        working = true
        defer { working = false }
        let began = CACurrentMediaTime(), y = contentView.bounds.minY
        var next = layout, changed = false
        let held = next.origin(of: next.anchor)
        repeat {
            // Near parts first, so that they are there when the reader comes.
            let near = next.range(from: y - clipSize.height, to: y + clipSize.height * 2)
            let missing = near.first { cells[parts[$0].entry.id] == nil }
            guard let index = missing ?? (gesture ? nil : next.nextGuess()) else { break }
            changed = true
            switch measure(index, near: missing != nil) {
            case .parts(let parts): next.unfold(index, into: parts, known: height(known:))
            case .height(let height): next.measured(index, height)
            }
        } while CACurrentMediaTime() - began < 0.003
        guard changed else { return warm() }
        // A height that differs from its guess can bring others into the window.
        settle(&next, clamp: false)
        put(&next, at: following ? next.origin() : y + next.origin(of: next.anchor) - held)
        layout = next
        rest()
    }
}

#if HELIX_UI_TESTING
extension TranscriptView {
    /// A point in the last part on screen of this kind of row, in the window.
    /// Without `x` or `y` it is in the middle. A negative `x` counts from the right.
    func point(in step: HelixObject) -> NSPoint? {
        let cells = parts.filter { part in
            if step.flag("prose") { guard case .text = part.content else { return false } }
            if step.string("kind") == "code" { guard case .code = part.content else { return false } }
            if step.string("kind") == "table" { guard case .table = part.content else { return false } }
            return part.entry.row.hasPrefix(step.string("row"))
        }.compactMap { self.cell($0.entry.id)?.view }
        guard let view = cells.last(where: { $0.frame.minY >= contentView.bounds.minY && $0.frame.maxY <= contentView.bounds.maxY }) else { return nil }
        let x = CGFloat(step.number("x")), y = CGFloat(step.number("y"))
        return document.convert(NSPoint(x: x > 0 ? view.frame.minX + x : x < 0 ? view.frame.maxX + x : view.frame.midX, y: y > 0 ? view.frame.minY + y : view.frame.midY), to: nil)
    }

    /// What this part shows, apart from the numbers that only tell versions apart.
    static func description(_ part: TranscriptPart) -> String {
        let text = switch part.content {
        case .text(let segment): "text " + (segment.text.map(\.description) ?? "")
        case .code(let code, let gap, let lead): "code \(gap) \(lead) " + code.text.description
        case .table(let grid, let gap, let lead): "table \(gap) \(lead) " + "\(grid.table.columns) " + grid.table.rows.map { row in "\(row.sorted { $0.key < $1.key })" }.joined()
        case .hosted: "hosted"
        case .folded: "folded"
        }
        return "\(part.entry.id) \(part.entry.row) \(part.entry.gap) \(part.inset) \(part.kept) \(part.at) "
            + text.replacingOccurrences(of: "0x[0-9a-f]+", with: "", options: .regularExpression)
    }

    /// What a check can compare before and after a change.
    var report: HelixObject {
        var shown: [[Any]] = [], wrong: [[Any]] = [], text = "", tableRows = 0
        for part in parts {
            if case .text(let segment) = part.content { text += (segment.text?.string ?? "") + "\n" }
            if case .code(let code, _, _) = part.content { text += code.text.string + "\n" }
            if case .table(let grid, _, _) = part.content { text += grid.table.text(separator: "\t") + "\n" }
            let id = part.entry.id
            guard let cell = self.cell(id), cell.view.frame.intersects(contentView.bounds) else { continue }
            let height = cell.height(width: cell.view.frame.width)
            if abs(height - cell.view.frame.height) > 0.6 { wrong.append([id, cell.view.frame.height, height]) }
            if let table = cell as? TranscriptTableCell {
                let top = contentView.bounds.minY - cell.view.frame.minY, rows = table.table.mounted(from: top, to: top + contentView.bounds.height)
                if !rows.complete { wrong.append([id, "rows"]) }
                tableRows = rows.count
            }
            shown.append([id, cell.view.frame.minY - contentView.bounds.minY, cell.view.frame.height])
        }
        let picked = (window?.firstResponder as? NSTextView).map { ($0.string as NSString).substring(with: $0.selectedRange()) } ?? ""
        return ["wrong": wrong, "text": text, "selected": picked, "hovering": hovers?() ?? [], "place": place.map { [$0.part, $0.offset] } ?? [], "following": following, "gap": gap, "parts": parts.count,
                "mounted": mounted, "table_rows": tableRows, "shown": shown, "rows": parts.map(\.entry.row)]
    }
}
#endif
