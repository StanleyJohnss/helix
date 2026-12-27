import AppKit
import QuartzCore
import SwiftUI

/// The cells of a table, laid out by TextKit. A table that grows keeps those
/// that did not change, with their heights.
@MainActor final class MarkdownGrid {
    /// Plain values can share the height of a single line. A font switch,
    /// explicit break or styled span still needs a full text layout.
    @MainActor fileprivate final class Face {
        let type: HelixTypography, header: Bool, font: NSFont
        private let covered: CharacterSet
        lazy var height = MarkdownNative.lineHeight(font)

        init(_ type: HelixTypography, header: Bool) {
            (self.type, self.header) = (type, header)
            font = type.tableFont(header: header)
            covered = font.coveredCharacterSet.subtracting(.controlCharacters).subtracting(.newlines)
        }

        func singleLine(_ content: AttributedString) -> CGFloat? {
            guard let run = content.runs.first, run.range.upperBound == content.endIndex,
                  run.attributes == AttributeContainer() else { return nil }
            let value = String(content.characters)
            guard value.unicodeScalars.allSatisfy(covered.contains) else { return nil }
            // Allow for rounding in the text container near a line break.
            return ceil((value as NSString).size(withAttributes: [.font: font]).width) + 2
        }
    }

    /// Keep the cell's link styling instead of applying the system link color
    /// over it when there is no text view under the pointer.
    private final class CellLayout: NSTextLayoutManager {
        override func renderingAttributes(forLink link: Any, at location: NSTextLocation) -> [NSAttributedString.Key: Any] { [:] }
    }

    @MainActor final class Cell {
        let content: AttributedString
        let align: MarkdownBlock.Table.Alignment
        private let face: Face
        private(set) lazy var text = MarkdownNative.cell(content, header: face.header, align: align, type: face.type)
        /// The space that gives an empty cell its height is not a prefix.
        fileprivate var value: String { content.characters.isEmpty ? "" : text.string }
        private let single: CGFloat?
        fileprivate let natural: CGFloat
        private var layout: NSTextLayoutManager?
        /// The layout manager holds its storage weakly.
        private var storage: NSTextContentStorage?
        private var measured: (width: CGFloat, height: CGFloat)?

        fileprivate init(_ content: AttributedString, align: MarkdownBlock.Table.Alignment, face: Face, measured: Bool) {
            (self.content, self.align, self.face) = (content, align, face)
            natural = measured ? TableColumns.natural(content, header: face.header, type: face.type) : 0
            single = face.singleLine(content)
        }

        func height(width: CGFloat) -> CGFloat {
            if let single, single <= width { return face.height }
            if let measured, measured.width == width { return measured.height }
            let layout = lay(width)
            var bottom: CGFloat = 0
            layout.enumerateTextLayoutFragments(from: layout.documentRange.endLocation, options: [.reverse, .ensuresLayout]) { fragment in
                guard let line = fragment.textLineFragments.last else { return false }
                bottom = fragment.layoutFragmentFrame.minY + line.typographicBounds.maxY
                return false
            }
            measured = (width, ceil(bottom))
            return ceil(bottom)
        }

        private func lay(_ width: CGFloat) -> NSTextLayoutManager {
            let layout: NSTextLayoutManager
            if let known = self.layout { layout = known } else {
                layout = CellLayout()
                layout.usesFontLeading = false
                let container = NSTextContainer(size: .zero), storage = NSTextContentStorage()
                container.lineFragmentPadding = 0
                layout.textContainer = container
                storage.addTextLayoutManager(layout)
                storage.attributedString = text
                (self.layout, self.storage) = (layout, storage)
            }
            if layout.textContainer?.size.width != width { layout.textContainer?.size = NSSize(width: width, height: 0) }
            layout.ensureLayout(for: layout.documentRange)
            return layout
        }

        fileprivate func draw(at origin: NSPoint, width: CGFloat, in context: CGContext, ink: MarkdownPace?) {
            let layout = lay(width)
            // Identical cells share a layout. Limit its temporary ink to this draw.
            if let ink, let storage {
                MarkdownRendering(layout: layout, storage: storage).paint(ink, at: CACurrentMediaTime(), refresh: true)
            }
            defer { if ink != nil { layout.invalidateRenderingAttributes(for: layout.documentRange) } }
            layout.enumerateTextLayoutFragments(from: layout.documentRange.location, options: [.ensuresLayout]) { fragment in
                let place = fragment.layoutFragmentFrame.origin
                // TextKit draws whole-fragment backgrounds at the context origin
                // even when draw(at:in:) offsets the glyphs.
                context.saveGState()
                context.translateBy(x: origin.x + place.x, y: origin.y + place.y)
                fragment.draw(at: .zero, in: context)
                context.restoreGState()
                return true
            }
        }
    }

    private let type: HelixTypography
    private lazy var header = Face(type, header: true)
    private lazy var body = Face(type, header: false)
    private(set) var table: MarkdownBlock.Table
    /// Counts the tables that were made.
    private(set) var version = 0
    private var pending = true
    private var made: (rows: [[Cell]], columns: TableColumns)?

    init(_ table: MarkdownBlock.Table, type: HelixTypography) { (self.table, self.type) = (table, type) }

    func fits(_ type: HelixTypography) -> Bool { type == self.type }

    /// The next table. Its cells are made once a view shows it.
    func take(_ next: MarkdownBlock.Table) {
        guard next != table else { return }
        (table, pending) = (next, true)
    }

    var content: (rows: [[Cell]], columns: TableColumns) {
        if !pending, let made { return made }
        return HelixPerf.time("table") {
            let old = made?.rows ?? []
            var previous: [Cell] = []
            let rows = table.rows.indices.map { i in
                let row = table.columns.indices.map { j -> Cell in
                    let text = table.rows[i][j] ?? AttributedString(), align = table.columns[j]
                    if old.indices.contains(i), old[i].indices.contains(j), old[i][j].align == align, old[i][j].content == text { return old[i][j] }
                    // Adjacent values in a column often repeat. Body cells in
                    // that column share a width, but the header has its own face.
                    if i > 1, previous[j].content == text { return previous[j] }
                    return Cell(text, align: align, face: i == 0 ? header : body, measured: i < TableColumns.sampled && table.rows[i][j] != nil)
                }
                previous = row
                return row
            }
            var widths = Array(repeating: TableColumns.least, count: table.columns.count)
            for row in rows.prefix(TableColumns.sampled) {
                for (j, cell) in row.enumerated() { widths[j] = max(widths[j], cell.natural) }
            }
            let next = (rows, TableColumns(natural: widths, type: type))
            (made, pending) = (next, false)
            version += 1
            return next
        }
    }
}

/// A table without a SwiftUI tree. It looks and reads as `MarkdownTableView`
/// does. Each row draws itself, so a new row leaves the others as they are, and a
/// long table has views for the rows near the window only.
@MainActor final class MarkdownGridView: NSView {
    private static let padding: CGFloat = 9

    private(set) var grid: MarkdownGrid?
    private var shown = -1
    private var gap: CGFloat = 0, lead: CGFloat = 0
    private var measured: (width: CGFloat, version: Int)?
    private var rowsHeight: CGFloat = 0, sideways = false
    private var rows: [Band] = []
    private var spare: [Row] = []
    private var fading: [Band] = []
    private var clock: CADisplayLink?
    /// The part of this view that is near the window. Nothing for all of it.
    private var near: ClosedRange<CGFloat>?
    private let page = MarkdownGridPage()
    private var scroll: MarkdownSideways?
    private var hint: NSTextField?
    /// Lies over the cell that the reader points at or selects in.
    private(set) lazy var text: MarkdownTextView = {
        let text = MarkdownTextView.make()
        text.plain = true
        text.linkTextAttributes = [.cursor: NSCursor.pointingHand]
        text.extras = { [weak self] in self?.items() ?? [] }
        return text
    }()
    private weak var edited: Band?
    private var column = 0
    var open: OpenURLAction?

    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        page.owner = self
        addSubview(page)
    }

    required init?(coder: NSCoder) { nil }

    var holds: Bool { (scroll?.contentView.bounds.minX ?? 0) > 0.5 }

    func reuse() {
        finishReveal()
        leave()
        (measured, near) = (nil, nil)
        // The same table may come back, with a height that is known.
        needsLayout = true
        scroll?.contentView.scroll(to: .zero)
    }

    func show(_ grid: MarkdownGrid, gap: CGFloat, lead: CGFloat, open: OpenURLAction?,
              reveal: MarkdownTextView.Reveal = .none, now: TimeInterval = CACurrentMediaTime()) {
        self.open = open
        let content = grid.content
        if gap != self.gap || lead != self.lead { (self.gap, self.lead, measured) = (gap, lead, nil) }
        let first = self.grid !== grid || reveal == .first
        if first || reveal == .none { finishReveal() }
        guard first || shown != grid.version else { return }
        (self.grid, shown, measured) = (grid, grid.version, nil)
        while rows.count > content.rows.count {
            let row = rows.removeLast()
            if row === edited { leave() }
            put(row, away: true)
        }
        for (index, cells) in content.rows.enumerated() {
            if index == rows.count { rows.append(Band()) }
            let row = rows[index]
            let old = first ? [] : row.cells
            row.show(cells, line: index == content.rows.count - 1 ? .none : index == 0 ? .head : .plain,
                     heading: index == 0 ? nil : content.rows[0])
            if reveal != .none {
                if row.view != nil { animate(row, from: old, at: now) }
                else if old.isEmpty { row.arrived = now }
            }
        }
        if let edited {
            if edited.cells.indices.contains(column) { text.show(edited.cells[column].text, reveal: reveal) } else { leave() }
        }
        needsLayout = true
    }

    /// Mounted rows share a clock. Only changed cells need rendering attributes.
    private func animate(_ row: Band, from old: [MarkdownGrid.Cell], at now: TimeInterval) {
        let idle = row.ink.isEmpty
        if old.count > row.cells.count { row.ink = row.ink.filter { row.cells.indices.contains($0.key) } }
        for (index, cell) in row.cells.enumerated() {
            let previous = old.indices.contains(index) ? old[index] : nil
            guard previous !== cell else { continue }
            let prefix = previous?.value ?? "", next = cell.value
            guard next.utf8.starts(with: prefix.utf8) else { row.ink[index] = nil; continue }
            if next.utf16.count > prefix.utf16.count {
                row.ink[index, default: MarkdownPace()].append(next, after: prefix.utf16.count, now: now)
            }
        }
        if idle, !row.ink.isEmpty {
            fading.append(row)
            row.view?.needsDisplay = true
            startClock()
        } else if !idle, row.ink.isEmpty {
            fading.removeAll { $0 === row }
        }
    }

    private func startClock() {
        if clock == nil, window != nil, !fading.isEmpty {
            clock = MarkdownRendering.clock(for: self, selector: #selector(frame(_:)))
        }
    }

    @objc private func frame(_ sender: CADisplayLink) {
        let now = CACurrentMediaTime()
        fading.removeAll { row in
            row.view?.needsDisplay = true
            for index in row.ink.keys {
                _ = row.ink[index]?.retire(at: now)
                if row.ink[index]?.spans.isEmpty == true { row.ink[index] = nil }
            }
            return row.ink.isEmpty
        }
        if fading.isEmpty { clock?.invalidate(); clock = nil }
    }

    func finishReveal() {
        clock?.invalidate()
        clock = nil
        for row in fading { row.ink = [:]; row.view?.needsDisplay = true }
        fading = []
        for row in rows { row.arrived = nil }
        if edited != nil { text.finishReveal() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { finishReveal() } else { startClock() }
    }

    override func viewDidHide() {
        super.viewDidHide()
        finishReveal()
    }

    func height(width: CGFloat) -> CGFloat {
        guard let grid else { return 0 }
        if measured == nil || measured! != (width, shown) {
            let columns = grid.content.columns, room = width - lead
            sideways = columns.minimum > room
            let widths = columns.widths(for: sideways ? columns.preferred : room)
            var top: CGFloat = 0
            for row in rows {
                let height = row.fit(widths, spacing: columns.spacing, padding: Self.padding)
                row.top = top
                top += height
            }
            (rowsHeight, measured) = (top, (width, shown))
            needsLayout = true
        }
        return gap + rowsHeight + (sideways ? MarkdownSideways.bar + 4 + Self.hintHeight : 0)
    }

    private static let hintFont = NSFont.preferredFont(forTextStyle: .caption1)
    private static var hintHeight: CGFloat { MarkdownNative.lineHeight(hintFont) }

    override func layout() {
        super.layout()
        guard let grid, bounds.width > lead else { return }
        _ = height(width: bounds.width)
        func place(_ view: NSView, _ frame: NSRect) { if view.frame != frame { view.frame = frame } }
        let room = NSRect(x: lead, y: gap, width: bounds.width - lead, height: rowsHeight)
        let across = sideways ? grid.content.columns.preferred : room.width
        if sideways {
            let scroll = scroll ?? MarkdownSideways()
            if self.scroll == nil {
                self.scroll = scroll
                addSubview(scroll)
                let hint = NSTextField(labelWithAttributedString: Self.hintText)
                hint.setAccessibilityLabel("Scroll horizontally")
                self.hint = hint
                addSubview(hint)
            }
            if scroll.documentView !== page { scroll.documentView = page }
            if !scroll.hasHorizontalScroller { scroll.hasHorizontalScroller = true }
            place(scroll, NSRect(x: room.minX, y: room.minY, width: room.width, height: room.height + MarkdownSideways.bar))
            place(page, NSRect(x: 0, y: 0, width: across, height: rowsHeight))
            if let hint { place(hint, NSRect(x: lead - 2, y: scroll.frame.maxY + 4, width: hint.intrinsicContentSize.width, height: Self.hintHeight)) }
        } else {
            if page.superview !== self {
                scroll?.documentView = nil
                addSubview(page)
            }
            place(page, room)
        }
        scroll?.isHidden = !sideways
        hint?.isHidden = !sideways
        fill()
        if let edited, let frame = edited.frame(of: column) { place(text, frame.offsetBy(dx: 0, dy: edited.top)) }
    }

    /// Tells which part of this view is near the window.
    func reveal(_ near: ClosedRange<CGFloat>?) {
        let near = rows.count > 60 ? near : nil
        guard near != self.near else { return }
        self.near = near
        if measured != nil, !needsLayout { fill() }
    }

    #if HELIX_UI_TESTING
    /// How many rows have a view, and whether each of those between two heights has one in its place.
    func mounted(from top: CGFloat, to bottom: CGFloat) -> (count: Int, complete: Bool) {
        (rows.filter { $0.view != nil }.count, rows.allSatisfy { row in
            gap + row.top + row.height <= top || gap + row.top >= bottom || row.view?.frame.minY == row.top && row.view?.superview === page
        })
    }
    #endif

    /// Gives the rows near the window a view.
    private func fill() {
        let width = page.frame.width
        for row in rows {
            let far = near.map { !$0.overlaps((gap + row.top)...(gap + row.top + row.height)) } ?? false
            guard !far || row === edited else {
                if row.view != nil { put(row, away: true) }
                continue
            }
            if row.view == nil { put(row, away: false) }
            let frame = NSRect(x: 0, y: row.top, width: width, height: row.height)
            if let view = row.view, view.frame != frame { view.frame = frame }
        }
    }

    private func put(_ row: Band, away: Bool) {
        if away {
            guard let view = row.view else { return }
            view.removeFromSuperview()
            (view.band, row.view) = (nil, nil)
            if spare.count < 60 { spare.append(view) }
        } else {
            let view = spare.popLast() ?? Row()
            (view.band, row.view) = (row, view)
            if let start = row.arrived {
                row.arrived = nil
                if CACurrentMediaTime() - start < MarkdownPace.window + MarkdownReveal.duration { animate(row, from: [], at: start) }
            }
            view.needsDisplay = true
            // The text view stays above the rows.
            if text.superview === page { page.addSubview(view, positioned: .below, relativeTo: text) } else { page.addSubview(view) }
        }
    }

    private static var hintText: NSAttributedString {
        let result = NSMutableAttributedString()
        let ink = NSColor(Color.helixOutput)
        if let image = NSImage(systemSymbolName: "arrow.left.and.right", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: hintFont.pointSize, weight: .regular)) {
            let mark = NSTextAttachment()
            image.isTemplate = true
            mark.image = image
            result.append(NSAttributedString(attachment: mark))
            result.append(NSAttributedString(string: "  "))
        }
        result.append(NSAttributedString(string: "Scroll horizontally"))
        result.addAttributes([.font: hintFont, .foregroundColor: ink], range: NSRange(location: 0, length: result.length))
        return result
    }

    // MARK: The cell under the pointer

    /// Puts the text view over the cell at a point of the page. It stays where the
    /// reader has selected something, until the next press.
    @discardableResult fileprivate func point(at point: NSPoint, pressing: Bool = false) -> Bool {
        guard page.bounds.contains(point), let row = rows.first(where: { point.y < $0.top + $0.height }), let column = row.column(at: point.x) else { return false }
        if row === edited, column == self.column { return true }
        if !pressing, text.window != nil, text.window?.firstResponder === text, text.selectedRange().length > 0 { return false }
        leave()
        guard let frame = row.frame(of: column) else { return false }
        (edited, self.column) = (row, column)
        row.edited = column
        text.open = open
        text.show(row.cells[column].text)
        text.setSelectedRange(NSRange(location: 0, length: 0))
        text.frame = frame.offsetBy(dx: 0, dy: row.top)
        page.addSubview(text)
        return true
    }

    fileprivate func leave() {
        guard let row = edited else { return }
        edited = nil
        if text.window?.firstResponder === text { text.window?.makeFirstResponder(nil) }
        text.removeFromSuperview()
        row.edited = nil
    }

    /// The pointer went. A text with the keyboard stays.
    fileprivate func left() { if text.window?.firstResponder !== text { leave() } }

    fileprivate func items() -> [NSMenuItem] {
        [("Copy Table", #selector(copyTable)), ("Copy as CSV", #selector(copyCSV))].map { title, action in
            let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
            item.target = self
            return item
        }
    }

    @objc private func copyTable() { if let grid { HelixFormat.copy(grid.table.text(separator: "\t")) } }
    @objc private func copyCSV() { if let grid { HelixFormat.copy(grid.table.text(separator: ",")) } }

    /// The cells of a row and where they stand.
    @MainActor private final class Band {
        enum Line { case none, head, plain }

        private(set) var cells: [MarkdownGrid.Cell] = []
        var arrived: TimeInterval?
        var ink: [Int: MarkdownPace] = [:]
        private(set) var line = Line.none
        private var widths: [CGFloat] = [], spacing: CGFloat = 0, padding: CGFloat = 0
        private(set) var heading: [MarkdownGrid.Cell]?
        private(set) var height: CGFloat = 0
        var top: CGFloat = 0
        /// The cell that the text view draws.
        var edited: Int? { didSet { if edited != oldValue { view?.needsDisplay = true } } }
        weak var view: Row?

        func show(_ cells: [MarkdownGrid.Cell], line: Line, heading: [MarkdownGrid.Cell]?) {
            self.heading = heading
            guard line != self.line || !cells.elementsEqual(self.cells, by: ===) else { return }
            (self.cells, self.line) = (cells, line)
            view?.needsDisplay = true
        }

        func fit(_ widths: [CGFloat], spacing: CGFloat, padding: CGFloat) -> CGFloat {
            if widths != self.widths { view?.needsDisplay = true }
            (self.widths, self.spacing, self.padding) = (widths, spacing, padding)
            height = (zip(cells, widths).map { $0.height(width: $1) }.max() ?? 0) + padding * 2
            return height
        }

        func frame(of column: Int) -> NSRect? {
            guard cells.indices.contains(column), widths.indices.contains(column) else { return nil }
            let x = widths[..<column].reduce(0) { $0 + $1 + spacing }
            return NSRect(x: x, y: padding, width: widths[column], height: cells[column].height(width: widths[column]))
        }

        func column(at x: CGFloat) -> Int? {
            var left: CGFloat = 0
            for (index, width) in widths.enumerated() {
                if x < left + width + spacing / 2 { return index }
                left += width + spacing
            }
            return widths.indices.last
        }
    }

    private final class Row: NSView {
        weak var band: Band?

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layerContentsRedrawPolicy = .onSetNeedsDisplay
        }

        required init?(coder: NSCoder) { nil }
        override var isFlipped: Bool { true }
        /// AppKit's own layer draws again in every pass that moves or scrolls the list.
        override func makeBackingLayer() -> CALayer { CALayer() }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            sharpen()
        }

        override func viewDidChangeBackingProperties() {
            super.viewDidChangeBackingProperties()
            sharpen()
        }

        /// The page looks for the cell.
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func setFrameSize(_ size: NSSize) {
            if size != frame.size { needsDisplay = true }
            super.setFrameSize(size)
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            needsDisplay = true
        }

        override func draw(_ dirtyRect: NSRect) {
            guard let context = NSGraphicsContext.current?.cgContext, let band else { return }
            let line = band.line
            for index in band.cells.indices where index != band.edited {
                guard let frame = band.frame(of: index) else { continue }
                band.cells[index].draw(at: frame.origin, width: frame.width, in: context, ink: band.ink[index])
            }
            guard line != .none else { return }
            let thick: CGFloat = line == .head ? 1 : 0.5
            NSColor(line == .head ? Color.helixPanelLine : .helixLine).setFill()
            NSRect(x: 0, y: bounds.height - thick, width: bounds.width, height: thick).fill()
        }

        /// One element for each cell, named with its column.
        override func accessibilityChildren() -> [Any]? {
            guard let band else { return nil }
            return band.cells.indices.compactMap { index -> NSAccessibilityElement? in
                guard let frame = band.frame(of: index) else { return nil }
                let value = String(band.cells[index].content.characters)
                let label = band.heading.flatMap { $0.indices.contains(index) && !$0[index].content.characters.isEmpty
                    ? "\(String($0[index].content.characters)), \(value)" : nil } ?? value
                let element = NSAccessibilityElement()
                element.setAccessibilityRole(.staticText)
                element.setAccessibilityValue(label)
                element.setAccessibilityParent(self)
                element.setAccessibilityFrameInParentSpace(NSRect(x: frame.minX, y: bounds.height - frame.maxY, width: frame.width, height: frame.height))
                return element
            }
        }
    }
}

/// Finds the cell under the pointer.
final class MarkdownGridPage: NSView {
    fileprivate weak var owner: MarkdownGridView?
    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self))
    }

    required init?(coder: NSCoder) { nil }

    override func mouseMoved(with event: NSEvent) { owner?.point(at: convert(event.locationInWindow, from: nil)) }
    override func mouseExited(with event: NSEvent) { owner?.left() }

    /// The first click after the pointer jumped here.
    override func mouseDown(with event: NSEvent) {
        guard let owner, owner.point(at: convert(event.locationInWindow, from: nil), pressing: true) else { return super.mouseDown(with: event) }
        window?.makeFirstResponder(owner.text)
        owner.text.mouseDown(with: event)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = NSMenu()
        menu.items = owner?.items() ?? []
        return menu
    }
}
