import AppKit
import SwiftUI

/// Prose and code as AppKit text (TextKit 2), laid out like the SwiftUI blocks.
/// The app does not use this yet; `Tests/check-native-markdown.sh` compares it
/// with the SwiftUI renderer.
extension MarkdownBlock {
    /// The room above a block that follows another.
    func gap(after previous: MarkdownBlock?, type: HelixTypography) -> CGFloat {
        guard let previous else { return 0 }
        if case .heading = kind { return (type.size * 1.4).rounded() }
        if case .heading = previous.kind { return type.leading + 2 }
        if nesting.listDepth > 0, previous.nesting.listDepth > 0 {
            return type.leading + (nesting.listDepth < previous.nesting.listDepth ? 3 : 0)
        }
        if continuedQuotes(from: previous) > 0 { return type.leading + 2 }
        return (type.size * 0.9).rounded()
    }

    func continuedQuotes(from previous: MarkdownBlock?) -> Int {
        guard let previous else { return 0 }
        return zip(nesting.quoteIDs.reversed(), previous.nesting.quoteIDs.reversed()).prefix(while: { $0 == $1 }).count
    }
}

extension NSAttributedString.Key {
    /// The number of quote bars beside a block, and how many continue from above.
    static let helixQuote = NSAttributedString.Key("helix.quote")
}

struct MarkdownNativeQuote: Hashable {
    let depth: Int
    let continued: Int
    let gap: CGFloat
}

/// One run of blocks that one view draws. The others stay SwiftUI.
struct MarkdownSegment {
    enum Content {
        case text(NSAttributedString)
        case code(language: String, source: String)
        case hosted
    }

    /// Indices into the parsed blocks.
    var blocks: Range<Int>
    var content: Content
    /// The room above, outside the segment's own view.
    let gap: CGFloat
}

@MainActor enum MarkdownNative {
    /// Short segments stay cheap to lay out again and still select across blocks.
    static let segmentBlocks = 6

    static func draws(_ block: MarkdownBlock) -> Bool {
        guard block.nesting.callout == nil, block.nesting.marker != "☑", block.nesting.marker != "☐" else { return false }
        switch block.kind {
        case .paragraph, .heading: return true
        case .code(let language): return block.nesting.quoteIDs.isEmpty && block.nesting.listDepth == 0 &&
            MarkdownFigure.diagram(language, block.text) == nil
        case .divider, .table, .formula: return false
        }
    }

    static func segments(_ blocks: [MarkdownBlock], type: HelixTypography, commentary: Bool = false) -> [MarkdownSegment] {
        var result: [MarkdownSegment] = []
        var text: NSMutableAttributedString?
        var first = 0
        func finish(_ end: Int) {
            guard let current = text else { return }
            let previous = first > 0 ? blocks[first - 1] : nil
            result.append(MarkdownSegment(blocks: first..<end, content: .text(current),
                                          gap: blocks[first].gap(after: previous, type: type)))
            text = nil
        }
        for (index, block) in blocks.enumerated() {
            let previous = index > 0 ? blocks[index - 1] : nil
            guard draws(block) else {
                finish(index)
                result.append(MarkdownSegment(blocks: index..<index + 1, content: .hosted,
                                              gap: block.gap(after: previous, type: type)))
                continue
            }
            if case .code(let language) = block.kind {
                finish(index)
                result.append(MarkdownSegment(blocks: index..<index + 1, content: .code(language: language, source: block.text),
                                              gap: block.gap(after: previous, type: type)))
                continue
            }
            // A quote's bar is drawn by one view, so a segment ends outside a quote.
            if text != nil, index - first >= segmentBlocks, block.continuedQuotes(from: previous) == 0 { finish(index) }
            if let current = text {
                current.append(NSAttributedString(string: "\n", attributes: current.attributes(at: current.length - 1, effectiveRange: nil)))
                current.append(paragraph(block, previous: previous, gap: block.gap(after: previous, type: type),
                                         type: type, commentary: commentary))
            } else {
                first = index
                text = paragraph(block, previous: previous, gap: 0, type: type, commentary: commentary)
            }
        }
        finish(blocks.count)
        return result
    }

    private static var lineHeights: [NSFont: CGFloat] = [:]

    /// The height SwiftUI gives a line. For the system's monospaced face at
    /// some sizes it is one point more than TextKit's own.
    static func lineHeight(_ font: NSFont) -> CGFloat {
        if let known = lineHeights[font] { return known }
        let host = NSHostingController(rootView: Text(verbatim: "Ag").font(Font(font)).fixedSize())
        let height = host.sizeThatFits(in: CGSize(width: 1_000, height: 1_000)).height
        lineHeights[font] = height
        return height
    }

    private struct FontKey: Hashable {
        let type: HelixTypography
        let points: CGFloat
        let strong, italic, heading: Bool
    }

    private static var fonts: [FontKey: NSFont] = [:]
    private static var colors: [Color: NSColor] = [:]

    /// Building a variable face or bridging a color for every run costs more
    /// than laying the text out.
    private static func face(_ type: HelixTypography, _ points: CGFloat, strong: Bool = false, italic: Bool = false,
                             heading: Bool = false) -> NSFont {
        let key = FontKey(type: type, points: points, strong: strong, italic: italic, heading: heading)
        if let known = fonts[key] { return known }
        let font = heading ? type.nativeHeading(points) : type.native(points, strong: strong, italic: italic)
        fonts[key] = font
        return font
    }

    private static func color(_ color: Color) -> NSColor {
        if let known = colors[color] { return known }
        let result = NSColor(color)
        if colors.count > 256 { colors = [:] }
        colors[color] = result
        return result
    }

    static func ink(_ block: MarkdownBlock, commentary: Bool) -> NSColor {
        let plain = commentary ? Color.helixOutput.opacity(0.86) : .helixConversation
        if case .paragraph = block.kind, !commentary, !block.nesting.quoteIDs.isEmpty { return color(.helixOutput) }
        return color(plain)
    }

    /// One block as a TextKit paragraph. Its own line breaks become line
    /// separators, so the room above applies once.
    static func paragraph(_ block: MarkdownBlock, previous: MarkdownBlock?, gap: CGFloat, type: HelixTypography,
                          commentary: Bool) -> NSMutableAttributedString {
        var points = type.size
        var heading = false
        if case .heading(let level) = block.kind {
            heading = true
            points += [6, 4, 2, 1, 0, 0][min(5, max(0, level - 1))]
        }
        let text = ink(block, commentary: commentary)
        let base = face(type, points, heading: heading)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = heading ? 3 : type.leading
        // TextKit 2 also puts a paragraph's own line spacing above its first line.
        if previous != nil { style.paragraphSpacingBefore = max(0, gap - style.lineSpacing) }
        // A theme's face can carry leading that SwiftUI leaves out.
        if base.leading > 0 {
            // TextKit 2 adds the leading to whatever height is set.
            style.minimumLineHeight = lineHeight(base) - base.leading
            style.maximumLineHeight = style.minimumLineHeight
        }
        // SwiftUI does not leave a last word alone on a line.
        style.lineBreakStrategy = .standard
        let nesting = block.nesting
        let quotes = min(nesting.quoteIDs.count, 3)
        var indent = CGFloat(quotes) * 14 + CGFloat(min(max(nesting.listDepth - 1, 0), 4)) * (type.size + 7)
        let result = NSMutableAttributedString()
        if nesting.listDepth > 0 {
            let marker = nesting.marker ?? ""
            let font = digits(face(type, type.size))
            let width = max(type.size * (0.35 + 0.66 * CGFloat(nesting.markerDigits)),
                            ceil((marker as NSString).size(withAttributes: [.font: font]).width))
            let content = indent + width + 7
            style.tabStops = [NSTextTab(textAlignment: .right, location: indent + width), NSTextTab(textAlignment: .left, location: content)]
            style.firstLineHeadIndent = indent
            style.headIndent = content
            if marker.isEmpty {
                style.firstLineHeadIndent = content
            } else {
                result.append(NSAttributedString(string: "\t\(marker)\t", attributes: [.font: font, .foregroundColor: color(.helixOutput)]))
            }
            indent = content
        } else {
            style.firstLineHeadIndent = indent
            style.headIndent = indent
        }
        for run in block.content.runs {
            let intent = run.inlinePresentationIntent ?? []
            var strong = intent.contains(.stronglyEmphasized)
            let italic = intent.contains(.emphasized)
            if heading { strong = true }
            var font = intent.contains(.code)
                ? NSFont.monospacedSystemFont(ofSize: max(12, points * 0.9), weight: intent.contains(.stronglyEmphasized) ? .semibold : .regular)
                : (heading && !italic ? base : face(type, points, strong: strong, italic: italic))
            var attributes: [NSAttributedString.Key: Any] = [.foregroundColor: text]
            if let offset = run.swiftUI.baselineOffset {
                // A citation, or a sub or sup tag.
                font = .systemFont(ofSize: offset == 2 ? 11 : 10.5, weight: offset == 2 ? .medium : .regular)
                attributes[.baselineOffset] = offset
            } else if run.swiftUI.font != nil {
                font = .systemFont(ofSize: 11.5)
            }
            attributes[.font] = font
            if intent.contains(.code) { attributes[.backgroundColor] = color(.helixLine) }
            if let tagged = run.swiftUI.backgroundColor { attributes[.backgroundColor] = color(tagged) }
            if intent.contains(.strikethrough) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if run.swiftUI.underlineStyle != nil { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
            if let url = run.link { attributes[.link] = url }
            let characters = String(block.content[run.range].characters).replacingOccurrences(of: "\n", with: "\u{2028}")
            result.append(NSAttributedString(string: characters, attributes: attributes))
        }
        if result.length == 0 { result.append(NSAttributedString(string: " ", attributes: [.font: base])) }
        let all = NSRange(location: 0, length: result.length)
        result.addAttribute(.paragraphStyle, value: style, range: all)
        // A fixed line height leaves the glyphs a leading too high.
        if base.leading > 0 { result.addAttribute(.baselineOffset, value: -base.leading, range: all) }
        if quotes > 0 {
            result.addAttribute(.helixQuote, value: MarkdownNativeQuote(depth: quotes, continued: block.continuedQuotes(from: previous),
                                                                        gap: gap), range: all)
        }
        return result
    }

    private static func digits(_ font: NSFont) -> NSFont {
        let feature: [NSFontDescriptor.FeatureKey: Int] = [.typeIdentifier: kNumberSpacingType, .selectorIdentifier: kMonospacedNumbersSelector]
        return NSFont(descriptor: font.fontDescriptor.addingAttributes([.featureSettings: [feature]]), size: font.pointSize) ?? font
    }

    static func code(_ source: String, language: String, type: HelixTypography, highlighted: Bool = true) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 4
        let font = type.nativeCode(type.monoSize)
        style.minimumLineHeight = lineHeight(font)
        let base: [NSAttributedString.Key: Any] = [.font: font, .paragraphStyle: style,
                                                   .foregroundColor: self.color(.helixConversation)]
        let result = NSMutableAttributedString(string: source, attributes: base)
        guard highlighted else { return result }
        let colored = MarkdownSyntax.highlight(source, language: language)
        for run in colored.runs {
            guard let ink = run.swiftUI.foregroundColor else { continue }
            result.addAttribute(.foregroundColor, value: self.color(ink), range: NSRange(run.range, in: colored))
        }
        return result
    }
}

/// Selectable text that is as tall as its layout at the width it is given.
final class MarkdownTextView: NSTextView {
    private(set) var content = NSAttributedString()

    static func make(wraps: Bool = true) -> MarkdownTextView {
        let container = NSTextContainer(size: NSSize(width: 0, height: 0))
        container.lineFragmentPadding = 0
        container.widthTracksTextView = false
        let layout = NSTextLayoutManager()
        layout.textContainer = container
        let storage = NSTextContentStorage()
        storage.addTextLayoutManager(layout)
        let view = MarkdownTextView(frame: .zero, textContainer: container)
        view.contentStorage = storage
        view.isEditable = false
        view.drawsBackground = false
        view.textContainerInset = .zero
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        view.linkTextAttributes = [.foregroundColor: NSColor(Color.helixMint), .cursor: NSCursor.pointingHand]
        return view
    }

    /// The text container holds its storage weakly.
    private var contentStorage: NSTextContentStorage?

    /// Replaces only what changed, so a growing answer lays out only its end.
    func show(_ next: NSAttributedString) {
        guard let storage = textContentStorage, let text = storage.textStorage else { return }
        var same = 0
        let limit = min(text.length, next.length)
        let old = text.string as NSString, new = next.string as NSString
        while same < limit {
            var oldRange = NSRange(), newRange = NSRange()
            let a = text.attributes(at: same, effectiveRange: &oldRange) as NSDictionary
            let b = next.attributes(at: same, effectiveRange: &newRange) as NSDictionary
            guard a == b else { break }
            let end = min(limit, NSMaxRange(oldRange), NSMaxRange(newRange))
            while same < end, old.character(at: same) == new.character(at: same) { same += 1 }
            if same < end { break }
        }
        content = next
        guard same < text.length || same < next.length else { return }
        storage.performEditingTransaction {
            text.replaceCharacters(in: NSRange(location: same, length: text.length - same),
                                   with: next.attributedSubstring(from: NSRange(location: same, length: next.length - same)))
        }
    }

    /// Lays out at the width and returns the height.
    @discardableResult
    func fit(width: CGFloat) -> CGFloat {
        guard let container = textContainer, let layout = textLayoutManager else { return 0 }
        if container.size.width != width { container.size = NSSize(width: width, height: 0) }
        layout.ensureLayout(for: layout.documentRange)
        var bottom: CGFloat = 0
        layout.enumerateTextLayoutFragments(from: layout.documentRange.endLocation, options: [.reverse, .ensuresLayout]) { fragment in
            guard let line = fragment.textLineFragments.last else { return false }
            bottom = fragment.layoutFragmentFrame.minY + line.typographicBounds.maxY
            return false
        }
        let height = ceil(bottom)
        setFrameSize(NSSize(width: width, height: height))
        return height
    }

    /// The lines as laid out: the text of each and how wide it is.
    var lines: [(text: String, width: CGFloat, y: CGFloat, height: CGFloat)] {
        guard let layout = textLayoutManager else { return [] }
        var result: [(String, CGFloat, CGFloat, CGFloat)] = []
        layout.enumerateTextLayoutFragments(from: layout.documentRange.location, options: [.ensuresLayout]) { fragment in
            for line in fragment.textLineFragments {
                let text = (line.attributedString.string as NSString).substring(with: line.characterRange)
                result.append((text, line.typographicBounds.width,
                               fragment.layoutFragmentFrame.minY + line.typographicBounds.minY, line.typographicBounds.height))
            }
            return true
        }
        return result
    }

    override func draw(_ dirtyRect: NSRect) {
        drawQuotes()
        super.draw(dirtyRect)
    }

    private func drawQuotes() {
        guard let layout = textLayoutManager else { return }
        layout.enumerateTextLayoutFragments(from: layout.documentRange.location, options: [.ensuresLayout]) { fragment in
            guard let paragraph = (fragment.textElement as? NSTextParagraph)?.attributedString, paragraph.length > 0,
                  let quote = paragraph.attribute(.helixQuote, at: 0, effectiveRange: nil) as? MarkdownNativeQuote,
                  let first = fragment.textLineFragments.first, let last = fragment.textLineFragments.last else { return true }
            let frame = fragment.layoutFragmentFrame
            let top = frame.minY + first.typographicBounds.minY, bottom = frame.minY + last.typographicBounds.maxY
            NSColor(Color.helixControl.opacity(0.55)).setFill()
            for depth in 0..<quote.depth {
                let above = depth < quote.continued ? quote.gap : 0
                NSRect(x: CGFloat(depth) * 14, y: top - above, width: 3, height: bottom - top + above).fill()
            }
            return true
        }
    }

    /// The clipboard gets ordinary line breaks.
    var copyText: String {
        let range = selectedRange()
        let text = range.length > 0 ? (string as NSString).substring(with: range) : string
        return text.replacingOccurrences(of: "\u{2028}", with: "\n")
    }

    override func copy(_ sender: Any?) {
        guard selectedRange().length > 0 else { return }
        HelixFormat.copy(copyText)
    }
}

/// A code block's panel: its name, Copy and Wrap, and lines that scroll or wrap.
final class MarkdownCodeView: NSView {
    private let name = NSTextField(labelWithString: "")
    private let copyButton = NSButton()
    private let wrapButton = NSButton()
    private let scroll = HorizontalScrollView()
    let text = MarkdownTextView.make()
    private var source = ""
    private var wraps = false

    /// Vertical wheel events belong to the transcript.
    private final class HorizontalScrollView: NSScrollView {
        override func scrollWheel(with event: NSEvent) {
            if abs(event.scrollingDeltaX) > abs(event.scrollingDeltaY) { super.scrollWheel(with: event) }
            else { nextResponder?.scrollWheel(with: event) }
        }
    }

    override var isFlipped: Bool { true }

    init() {
        super.init(frame: .zero)
        name.font = .systemFont(ofSize: 12, weight: .medium)
        name.textColor = NSColor(Color.helixOutput)
        name.lineBreakMode = .byTruncatingTail
        for (button, symbol, label, action) in [(copyButton, "doc.on.doc", "Copy code", #selector(copySource)),
                                                (wrapButton, "return", "Wrap long lines", #selector(toggleWrap))] {
            // The same glyph as the SwiftUI button.
            let glyph = ImageRenderer(content: HelixGlyph(symbol, size: 14))
            glyph.scale = 2
            button.image = glyph.nsImage
            button.image?.isTemplate = true
            button.imageScaling = .scaleNone
            button.isBordered = false
            button.contentTintColor = NSColor(Color.helixOutput)
            button.target = self
            button.action = action
            button.toolTip = label
            button.setAccessibilityLabel(label)
        }
        scroll.drawsBackground = false
        scroll.hasHorizontalScroller = true
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        scroll.verticalScrollElasticity = .none
        scroll.documentView = text
        [name, copyButton, wrapButton, scroll].forEach(addSubview)
    }

    required init?(coder: NSCoder) { nil }

    func show(language: String, source: String, type: HelixTypography) {
        self.source = source
        name.stringValue = language.isEmpty ? "Code" : language
        text.show(MarkdownNative.code(source, language: language, type: type))
        needsDisplay = true
    }

    @discardableResult
    func fit(width: CGFloat) -> CGFloat {
        text.fit(width: 1_000_000)
        let longest = ceil(text.lines.map(\.width).max() ?? 0)
        let overflow = longest + 28 > width
        let inner = wraps && overflow ? width - 28 : max(longest, width - 28)
        let height = text.fit(width: inner)
        name.frame = NSRect(x: 14, y: 9, width: max(0, width - 14 - 72), height: 16)
        copyButton.frame = NSRect(x: width - 8 - 24, y: 5, width: 24, height: 24)
        wrapButton.frame = NSRect(x: width - 8 - 52, y: 5, width: 24, height: 24)
        wrapButton.isHidden = !overflow
        text.setFrameOrigin(.zero)
        scroll.frame = NSRect(x: 14, y: 36, width: width - 28, height: height)
        let total = 36 + height + 14
        setFrameSize(NSSize(width: width, height: total))
        return total
    }

    @objc private func copySource() { HelixFormat.copy(source) }

    @objc private func toggleWrap() {
        wraps.toggle()
        fit(width: bounds.width)
        (superview as? MarkdownNativeView)?.invalidate()
    }

    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(cgPath: HelixShape(12).path(in: bounds).cgPath)
        NSColor(Color.helixPanel).setFill()
        path.fill()
        let line = HelixStyle.current.frame / 2
        NSColor(Color.helixFrame).setStroke()
        let border = NSBezierPath(cgPath: HelixShape(12).inset(by: line / 2).path(in: bounds).cgPath)
        border.lineWidth = line
        border.stroke()
    }
}

/// The segments of one answer, stacked. Hosted blocks are supplied by the caller.
final class MarkdownNativeView: NSView {
    private var views: [NSView] = []
    private var segments: [MarkdownSegment] = []
    private var width: CGFloat = 0
    var hosted: (Range<Int>) -> NSView = { _ in NSView() }
    var resized: () -> Void = {}

    override var isFlipped: Bool { true }

    func show(_ next: [MarkdownSegment], type: HelixTypography) {
        for (index, segment) in next.enumerated() {
            let view: NSView
            switch segment.content {
            case .text(let text):
                let existing = index < views.count ? views[index] as? MarkdownTextView : nil
                let target = existing ?? MarkdownTextView.make()
                target.show(text)
                view = target
            case .code(let language, let source):
                let existing = index < views.count ? views[index] as? MarkdownCodeView : nil
                let target = existing ?? MarkdownCodeView()
                target.show(language: language, source: source, type: type)
                view = target
            case .hosted:
                view = hosted(segment.blocks)
            }
            if index == views.count {
                views.append(view)
                addSubview(view)
            } else if views[index] !== view {
                replaceSubview(views[index], with: view)
                views[index] = view
            }
        }
        while views.count > next.count { views.removeLast().removeFromSuperview() }
        segments = next
    }

    func invalidate() {
        fit(width: width)
        resized()
    }

    @discardableResult
    func fit(width: CGFloat) -> CGFloat {
        self.width = width
        var y: CGFloat = 0
        for (segment, view) in zip(segments, views) {
            y += segment.gap
            let height: CGFloat = switch view {
            case let text as MarkdownTextView: text.fit(width: width)
            case let code as MarkdownCodeView: code.fit(width: width)
            default: view.fittingSize.height
            }
            view.setFrameOrigin(NSPoint(x: 0, y: y))
            y += height
        }
        setFrameSize(NSSize(width: width, height: y))
        return y
    }
}
