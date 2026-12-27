import AppKit
import SwiftUI

/// The text of a code block with its colors. A block that grows is colored only
/// from the last token or line that the new text can change.
@MainActor final class MarkdownCode {
    let language: String
    private let type: HelixTypography
    private let highlighted: Bool
    private(set) var source = ""
    /// Counts the texts that were made. `kept` is how much of the last one is in this one.
    private(set) var version = 0
    private(set) var kept = 0
    private let made = NSMutableAttributedString()
    private var marks: [MarkdownSyntax.Mark] = []
    private var pending: String?

    init(_ source: String, language: String, type: HelixTypography, highlighted: Bool) {
        (self.language, self.type, self.highlighted, pending) = (language, type, highlighted, source)
    }

    func fits(_ language: String, _ type: HelixTypography, _ highlighted: Bool) -> Bool {
        language == self.language && type == self.type && highlighted == self.highlighted
    }

    /// The next text. It is colored once a view shows it.
    func take(_ next: String) { pending = next }

    var text: NSAttributedString {
        guard let next = pending else { return made }
        pending = nil
        guard next != source || version == 0 else { return made }
        HelixPerf.time("code") {
            let grows = version > 0 && next.utf8.count > source.utf8.count && next.hasPrefix(source)
            // Where the colors can differ: the lines that were the last, or a token that reached into them.
            var from = grows ? Self.lastLines(source as NSString) : 0
            while let last = marks.last, NSMaxRange(last.range) > from || !grows {
                from = min(from, last.range.location)
                marks.removeLast()
            }
            let base = MarkdownNative.codeAttributes(type), old = made.length
            if grows {
                made.append(NSAttributedString(string: (next as NSString).substring(from: old), attributes: base))
                made.setAttributes(base, range: NSRange(location: from, length: made.length - from))
            } else {
                made.setAttributedString(NSAttributedString(string: next, attributes: base))
            }
            if highlighted {
                let fresh = MarkdownSyntax.marks(next, language: language, from: from, limit: MarkdownSyntax.most - marks.count)
                for mark in fresh { made.addAttribute(.foregroundColor, value: MarkdownNative.color(mark.color), range: mark.range) }
                marks += fresh
            }
            (source, kept) = (next, grows ? min(from, old) : 0)
            version += 1
        }
        return made
    }

    /// Where the last two lines with something on them begin. A rule for the end of
    /// one line may look at the start of the next.
    private static func lastLines(_ text: NSString) -> Int {
        var end = text.length
        for _ in 0..<2 {
            while end > 0, let scalar = UnicodeScalar(text.character(at: end - 1)), CharacterSet.whitespacesAndNewlines.contains(scalar) { end -= 1 }
            while end > 0, text.character(at: end - 1) != 10 { end -= 1 }
        }
        return end
    }
}

/// A code block without a SwiftUI tree. It looks and reads as `HelixCodeBlock`
/// does, and a line added to it lays out and draws that line only.
@MainActor final class MarkdownCodeView: NSView {
    /// Themes with a drawn frame keep the SwiftUI block.
    static var draws: Bool { HelixStyle.current.mark == .none && HelixStyle.current.corner != .painted }

    private static let head: CGFloat = 34, side: CGFloat = 14, above: CGFloat = 2, below: CGFloat = 14

    private(set) var code: MarkdownCode?
    private var shown = -1
    /// The room above the block, and beside it in a list.
    private var gap: CGFloat = 0, lead: CGFloat = 0
    private(set) var wraps = false
    private var fits = true
    private var textHeight: CGFloat = 0, bar: CGFloat = 0
    /// The width and text the height was measured for.
    private var measured: (width: CGFloat, version: Int, wraps: Bool)?
    /// The reader changed how it is shown.
    var rewrapped: (() -> Void)?

    private let panel = Panel()
    let label = NSTextField(labelWithString: "")
    private let wrap = GlyphButton(), copy = GlyphButton()
    private let scroll = MarkdownSideways()
    private let page = Page()
    let text = MarkdownTextView.make()

    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        label.font = .systemFont(ofSize: 12, weight: .medium)
        label.textColor = NSColor(Color.helixOutput)
        label.lineBreakMode = .byTruncatingTail
        label.isSelectable = true
        text.plain = true
        page.addSubview(text)
        scroll.documentView = page
        for view in [panel, label, wrap, copy, scroll] as [NSView] { addSubview(view) }
        wrap.pressed = { [weak self] in self?.toggle() }
        copy.pressed = { [weak self] in
            guard let self, let code = self.code else { return }
            _ = code.text
            HelixFormat.copy(code.source)
            self.copy.show("checkmark", "Copied")
            NSObject.cancelPreviousPerformRequests(withTarget: self, selector: #selector(self.rest), object: nil)
            self.perform(#selector(self.rest), with: nil, afterDelay: 1.5)
        }
        rest()
    }

    required init?(coder: NSCoder) { nil }

    @objc private func rest() { copy.show("doc.on.doc", "Copy code") }

    /// Something here is not in the text: another view would forget it.
    var holds: Bool { wraps || scroll.contentView.bounds.minX > 0.5 }

    func reuse() {
        NSObject.cancelPreviousPerformRequests(withTarget: self, selector: #selector(rest), object: nil)
        rest()
        // The pointer does not leave a view that is taken away.
        for button in [wrap, copy] { button.hover = false }
        (wraps, measured) = (false, nil)
        text.setSelectedRange(NSRange(location: 0, length: 0))
        scroll.contentView.scroll(to: .zero)
    }

    func show(_ code: MarkdownCode, gap: CGFloat, lead: CGFloat, reveal: MarkdownTextView.Reveal = .none) {
        let next = code.text
        if self.code === code, shown == code.version - 1, code.kept > 0 {
            text.grow(next, from: code.kept, reveal: reveal)
        } else if self.code !== code || shown != code.version {
            text.show(next, wraps: wraps, reveal: reveal)
            // A different language creates a new code block whose version can
            // equal the old one, even after several lines have arrived.
            measured = nil
        }
        (self.code, shown) = (code, code.version)
        let name = code.language.isEmpty ? "Code" : code.language
        if label.stringValue != name {
            label.stringValue = name
            needsLayout = true
        }
        if gap != self.gap || lead != self.lead { (self.gap, self.lead, measured) = (gap, lead, nil) }
    }

    private func toggle() {
        wraps.toggle()
        if let code { text.show(code.text, wraps: wraps) }
        needsLayout = true
        rewrapped?()
    }

    func height(width: CGFloat) -> CGFloat {
        if let measured, measured == (width, shown, wraps) { return gap + Self.head + Self.above + textHeight + Self.below + bar }
        let room = width - lead - Self.side * 2
        let natural = text.naturalWidth
        fits = natural <= room
        textHeight = text.height(width: wraps && !fits ? room : natural)
        bar = wraps || fits ? 0 : MarkdownSideways.bar
        measured = (width, shown, wraps)
        needsLayout = true
        return gap + Self.head + Self.above + textHeight + Self.below + bar
    }

    override func layout() {
        super.layout()
        let width = bounds.width - lead, height = bounds.height - gap
        guard width > 0, height > 0 else { return }
        _ = self.height(width: bounds.width)
        func place(_ view: NSView, _ frame: NSRect) { if view.frame != frame { view.frame = frame } }
        place(panel, NSRect(x: lead, y: gap, width: width, height: height))
        // With the 2 pt that a label leaves around its text, unlike its intrinsic size.
        let size = label.cell?.cellSize ?? .zero
        place(copy, NSRect(x: bounds.width - 32, y: gap + 5, width: 24, height: 24))
        place(wrap, NSRect(x: bounds.width - 60, y: gap + 5, width: 24, height: 24))
        if wrap.isHidden != fits { wrap.isHidden = fits }
        wrap.show(wraps ? "arrow.left.and.right" : "return", wraps ? "Scroll long lines" : "Wrap long lines")
        // A label sets its text 2 pt inside its frame.
        place(label, NSRect(x: lead + Self.side - 2, y: gap + (Self.head - size.height) / 2,
                            width: max(0, min(ceil(size.width), width - (fits ? 58 : 86))), height: size.height))
        place(scroll, NSRect(x: lead, y: gap + Self.head, width: width, height: Self.above + textHeight + Self.below + bar))
        let sideways = !wraps && !fits
        if scroll.hasHorizontalScroller != sideways { scroll.hasHorizontalScroller = sideways }
        let room = width - Self.side * 2, across = sideways ? text.naturalWidth : room
        place(page, NSRect(x: 0, y: 0, width: across + Self.side * 2, height: scroll.frame.height - bar))
        place(text, NSRect(x: Self.side, y: Self.above, width: across, height: textHeight))
    }

    private final class Page: NSView {
        override var isFlipped: Bool { true }
    }

    /// The surface and its line, stretched from one small picture, so that a
    /// taller block draws nothing again.
    private final class Panel: NSView {
        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layerContentsRedrawPolicy = .onSetNeedsDisplay
            setAccessibilityElement(false)
        }

        required init?(coder: NSCoder) { nil }
        override var wantsUpdateLayer: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidChangeBackingProperties() {
            super.viewDidChangeBackingProperties()
            needsDisplay = true
        }

        override func updateLayer() {
            let edge: CGFloat = 24, size = edge * 2 + 1, scale = window?.backingScaleFactor ?? 2
            let image = NSImage(size: NSSize(width: size, height: size), flipped: true) { rect in
                guard let context = NSGraphicsContext.current?.cgContext else { return false }
                let line = HelixStyle.current.frame / 2
                context.addPath(HelixShape(12).path(in: rect).cgPath)
                context.setFillColor(NSColor(Color.helixPanel).cgColor)
                context.fillPath()
                context.addPath(HelixShape(12).inset(by: line / 2).path(in: rect).cgPath)
                context.setStrokeColor(NSColor(Color.helixFrame).cgColor)
                context.setLineWidth(line)
                context.strokePath()
                return true
            }
            layer?.contents = image.layerContents(forContentsScale: scale)
            layer?.contentsScale = scale
            layer?.contentsCenter = CGRect(x: edge / size, y: edge / size, width: 1 / size, height: 1 / size)
        }
    }

    /// `HelixIconButton` at 24 pt.
    private final class GlyphButton: NSButton {
        var pressed: (() -> Void)?
        private var symbol = ""
        var hover = false { didSet { if hover != oldValue { needsDisplay = true } } }

        override init(frame: NSRect) {
            super.init(frame: frame)
            isBordered = false
            title = ""
            wantsLayer = true
            layerContentsRedrawPolicy = .onSetNeedsDisplay
            setButtonType(.momentaryChange)
            target = self
            action = #selector(press)
            addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self))
        }

        required init?(coder: NSCoder) { nil }

        func show(_ symbol: String, _ name: String) {
            guard symbol != self.symbol else { return }
            self.symbol = symbol
            toolTip = name
            setAccessibilityLabel(name)
            needsDisplay = true
        }

        /// As the rows of a table.
        override func makeBackingLayer() -> CALayer { CALayer() }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            sharpen()
        }

        override func viewDidChangeBackingProperties() {
            super.viewDidChangeBackingProperties()
            sharpen()
        }

        @objc private func press() { pressed?() }
        override func mouseEntered(with event: NSEvent) { hover = true }
        override func mouseExited(with event: NSEvent) { hover = false }

        override func draw(_ dirtyRect: NSRect) {
            guard let context = NSGraphicsContext.current?.cgContext else { return }
            if hover {
                context.addPath(HelixShape(7, .continuous).path(in: bounds).cgPath)
                context.setFillColor(NSColor(Color.helixHover).cgColor)
                context.fillPath()
            }
            let ink = NSColor(Color.helixOutput).withAlphaComponent(isHighlighted ? 0.75 : 1), size: CGFloat = 14
            if let icon = HelixIcon(symbol: symbol) {
                context.saveGState()
                context.translateBy(x: (bounds.width - size) / 2, y: (bounds.height - size) / 2)
                context.scaleBy(x: size / 16, y: size / 16)
                context.setLineWidth(1.5)
                context.setLineCap(.round)
                context.setLineJoin(.round)
                context.setStrokeColor(ink.cgColor)
                context.setFillColor(ink.cgColor)
                context.addPath(icon.shapes.line.cgPath)
                context.strokePath()
                context.addPath(icon.shapes.fill.cgPath)
                context.fillPath()
                context.restoreGState()
            } else if let image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
                .withSymbolConfiguration(.init(pointSize: size * 0.8, weight: .medium).applying(.init(paletteColors: [ink]))) {
                image.draw(in: NSRect(x: (bounds.width - image.size.width) / 2, y: (bounds.height - image.size.height) / 2,
                                      width: image.size.width, height: image.size.height), from: .zero, operation: .sourceOver,
                           fraction: 1, respectFlipped: true, hints: nil)
            }
        }
    }
}

/// Scrolls sideways and hands every other wheel to the chat.
final class MarkdownSideways: NSScrollView {
    private var passes = false

    #if HELIX_UI_TESTING
    /// Stands in for the setting of the Mac, which AppKit reads by itself.
    static var shows: Bool?
    #endif

    /// The room of a bar that is always visible. A block adds it under its last line.
    static var bar: CGFloat {
        #if HELIX_UI_TESTING
        let visible = shows ?? (NSScroller.preferredScrollerStyle == .legacy)
        #else
        let visible = NSScroller.preferredScrollerStyle == .legacy
        #endif
        return visible ? NSScroller.scrollerWidth(for: .regular, scrollerStyle: .legacy) : 0
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        drawsBackground = false
        borderType = .noBorder
        autohidesScrollers = true
        hasVerticalScroller = false
        verticalScrollElasticity = .none
        automaticallyAdjustsContentInsets = false
    }

    required init?(coder: NSCoder) { nil }

    override func scrollWheel(with event: NSEvent) {
        // A gesture keeps the direction it began with.
        if event.phase.contains(.began) || event.phase.isEmpty && event.momentumPhase.isEmpty {
            passes = !hasHorizontalScroller || abs(event.scrollingDeltaY) >= abs(event.scrollingDeltaX)
        }
        if passes { nextResponder?.scrollWheel(with: event) } else { super.scrollWheel(with: event) }
    }
}
