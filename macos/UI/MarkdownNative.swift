import AppKit
import QuartzCore
import SwiftUI

private extension NSColor {
    static var helixLink: NSColor {
        HelixStyle.current.overridesAccent ? NSColor(Color.helixAccentText) : .linkColor
    }
}

/// Prose and code as AppKit text (TextKit 2), laid out like the SwiftUI blocks,
/// which VoiceOver still gets. `Tests/check-native-markdown.sh` compares them.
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
    /// Fenced code has no list tabs or soft breaks to undo when copied.
    static let helixVerbatim = NSAttributedString.Key("helix.verbatim")
}

struct MarkdownNativeQuote: Hashable {
    let depth: Int
    let continued: Int
    let gap: CGFloat
}

/// One run of blocks that one view draws, or one block that stays SwiftUI.
struct MarkdownSegment {
    /// Indices into the parsed blocks.
    let blocks: Range<Int>
    /// Nil for a hosted block.
    let text: NSAttributedString?
    /// The room above a native segment, outside its view.
    let gap: CGFloat
    /// Quote bars that reach up through that room.
    let continuedQuotes: Int
    /// About how tall it is, before anything is laid out.
    let height: CGFloat
    /// The same text in the same type takes the same room.
    let content: Int
}

@MainActor enum MarkdownNative {
    /// Short segments stay cheap to lay out again and still select across blocks.
    static let segmentBlocks = 6

    static func draws(_ block: MarkdownBlock, type: HelixTypography) -> Bool {
        guard block.nesting.callout == nil, block.nesting.marker != "☑", block.nesting.marker != "☐" else { return false }
        switch block.kind {
        case .paragraph: return true
        case .heading(let level):
            let points = type.size + [6, 4, 2, 1, 0, 0][min(5, max(0, level - 1))]
            let font = face(type, points, heading: true)
            // Keep headings with extra ascent in SwiftUI. Palatino reports zero leading,
            // but TextKit still adds 4–6 points above each line at chat sizes.
            return font.leading == 0 && font.familyName != "Palatino"
        case .image, .code, .divider, .table, .formula: return false
        }
    }

    /// Which blocks share a view. A boundary depends only on the blocks before
    /// it, so a growing answer keeps the views it has.
    static func ranges(_ blocks: [MarkdownBlock], type: HelixTypography) -> [(blocks: Range<Int>, native: Bool)] {
        var result: [(Range<Int>, Bool)] = []
        var first: Int?
        for (index, block) in blocks.enumerated() {
            guard draws(block, type: type) else {
                if let start = first { result.append((start..<index, true)) }
                first = nil
                result.append((index..<index + 1, false))
                continue
            }
            // A quote's bar is drawn by one view, so a segment ends outside a quote.
            if let start = first, index - start >= segmentBlocks,
               block.continuedQuotes(from: blocks[index - 1]) == 0 {
                result.append((start..<index, true))
                first = nil
            }
            if first == nil { first = index }
        }
        if let start = first { result.append((start..<blocks.count, true)) }
        return result
    }

    static func segment(_ blocks: [MarkdownBlock], _ range: Range<Int>, native: Bool, type: HelixTypography) -> MarkdownSegment {
        let first = range.lowerBound, previous = first > 0 ? blocks[first - 1] : nil
        var text: NSMutableAttributedString?
        if native {
            for index in range {
                let block = blocks[index], above = index > 0 ? blocks[index - 1] : nil
                let gap = index == first ? 0 : block.gap(after: above, type: type)
                let next = paragraph(block, previous: above, gap: gap, type: type)
                if let text {
                    text.append(NSAttributedString(string: "\n", attributes: text.attributes(at: text.length - 1, effectiveRange: nil)))
                    text.append(next)
                } else {
                    text = next
                }
            }
        }
        var hasher = Hasher()
        var height: CGFloat = 0
        for block in blocks[range] {
            block.sum(into: &hasher)
            height += block.height
        }
        hasher.combine(type)
        hasher.combine(blocks[first].gap(after: previous, type: type))
        hasher.combine(blocks[first].continuedQuotes(from: previous))
        return MarkdownSegment(blocks: range, text: text,
                               gap: native ? blocks[first].gap(after: previous, type: type) : 0,
                               continuedQuotes: native ? min(3, blocks[first].continuedQuotes(from: previous)) : 0,
                               height: height, content: hasher.finalize())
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

    static func color(_ color: Color) -> NSColor {
        if let known = colors[color] { return known }
        let result = NSColor(color)
        if colors.count > 256 { colors = [:] }
        colors[color] = result
        return result
    }

    static func ink(_ block: MarkdownBlock) -> NSColor {
        if case .paragraph = block.kind, !block.nesting.quoteIDs.isEmpty { return color(.helixOutput) }
        return color(.helixConversation)
    }

    /// One block as a TextKit paragraph. Its own line breaks become line
    /// separators, so the room above applies once.
    static func paragraph(_ block: MarkdownBlock, previous: MarkdownBlock?, gap: CGFloat, type: HelixTypography) -> NSMutableAttributedString {
        var points = type.size
        var heading = false
        if case .heading(let level) = block.kind {
            heading = true
            points += [6, 4, 2, 1, 0, 0][min(5, max(0, level - 1))]
        }
        let text = ink(block)
        let base = face(type, points, heading: heading)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = heading ? 3 : type.leading
        // TextKit 2 also puts a paragraph's own line spacing above its first line.
        if previous != nil { style.paragraphSpacingBefore = max(0, gap - style.lineSpacing) }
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
        append(block.content, to: result, points: points, base: base, heading: heading, ink: text, type: type)
        if result.length == 0 { result.append(NSAttributedString(string: " ", attributes: [.font: base])) }
        let all = NSRange(location: 0, length: result.length)
        result.addAttribute(.paragraphStyle, value: style, range: all)
        if quotes > 0 {
            result.addAttribute(.helixQuote, value: MarkdownNativeQuote(depth: quotes, continued: block.continuedQuotes(from: previous),
                                                                        gap: gap), range: all)
        }
        return result
    }

    /// The runs of a text with their faces, colors and links.
    private static func append(_ content: AttributedString, to result: NSMutableAttributedString, points: CGFloat, base: NSFont,
                               heading: Bool, plain: NSFont? = nil, ink text: NSColor, type: HelixTypography) {
        for run in content.runs {
            let intent = run.inlinePresentationIntent ?? []
            var strong = intent.contains(.stronglyEmphasized)
            let italic = intent.contains(.emphasized)
            if heading { strong = true }
            var font = intent.contains(.code)
                ? type.nativeCode(max(12, points * 0.9), strong: intent.contains(.stronglyEmphasized))
                : heading && !italic ? base : !strong && !italic ? plain ?? face(type, points) : face(type, points, strong: strong, italic: italic)
            var attributes: [NSAttributedString.Key: Any] = [.foregroundColor: text]
            if let offset = run.swiftUI.baselineOffset {
                // A citation, or a sub or sup tag.
                font = .systemFont(ofSize: offset == 2 ? 11 : 10.5, weight: offset == 2 ? .medium : .regular)
                attributes[.baselineOffset] = offset
            } else if run.swiftUI.font != nil {
                font = .systemFont(ofSize: 11.5)
            }
            attributes[.font] = font
            if intent.contains(.code) { attributes[.backgroundColor] = color(.helixTint) }
            if let tagged = run.swiftUI.backgroundColor { attributes[.backgroundColor] = color(tagged) }
            if intent.contains(.strikethrough) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if run.swiftUI.underlineStyle != nil { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
            if let url = run.link { attributes[.link] = url }
            let characters = String(content[run.range].characters).replacingOccurrences(of: "\n", with: "\u{2028}")
            result.append(NSAttributedString(string: characters, attributes: attributes))
        }
    }

    /// One cell of a table, as `MarkdownTableView` sets it.
    static func cell(_ content: AttributedString, header: Bool, align: MarkdownBlock.Table.Alignment, type: HelixTypography) -> NSAttributedString {
        let base = header ? face(type, type.tableSize, strong: true) : face(type, type.tableSize)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3.5
        style.lineBreakStrategy = .standard
        style.alignment = align == .right ? .right : align == .center ? .center : .left
        let result = NSMutableAttributedString()
        append(content, to: result, points: type.tableSize, base: base, heading: false, plain: base, ink: color(.helixConversation), type: type)
        if result.length == 0 { result.append(NSAttributedString(string: " ", attributes: [.font: base])) }
        let all = NSRange(location: 0, length: result.length)
        result.addAttribute(.paragraphStyle, value: style, range: all)
        // Both the row and its selectable overlay use the cell's link style.
        result.enumerateAttribute(.link, in: all) { link, range, _ in
            guard link != nil else { return }
            result.addAttributes([.foregroundColor: NSColor.helixLink, .underlineStyle: NSUnderlineStyle.single.rawValue], range: range)
        }
        return result
    }

    private static func digits(_ font: NSFont) -> NSFont {
        let feature: [NSFontDescriptor.FeatureKey: Int] = [.typeIdentifier: kNumberSpacingType, .selectorIdentifier: kMonospacedNumbersSelector]
        return NSFont(descriptor: font.fontDescriptor.addingAttributes([.featureSettings: [feature]]), size: font.pointSize) ?? font
    }

    static func codeAttributes(_ type: HelixTypography) -> [NSAttributedString.Key: Any] {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 4
        let font = type.nativeCode(type.monoSize)
        style.minimumLineHeight = lineHeight(font)
        return [.font: font, .paragraphStyle: style, .foregroundColor: color(.helixConversation), .helixVerbatim: true]
    }

    static func code(_ source: String, language: String, type: HelixTypography, highlighted: Bool = true) -> NSAttributedString {
        let result = NSMutableAttributedString(string: source, attributes: codeAttributes(type))
        guard highlighted else { return result }
        let colored = MarkdownSyntax.highlight(source, language: language)
        for run in colored.runs {
            guard let ink = run.swiftUI.foregroundColor else { continue }
            result.addAttribute(.foregroundColor, value: self.color(ink), range: NSRange(run.range, in: colored))
        }
        return result
    }
}

/// The segments of one answer. A streamed update converts only those whose
/// blocks changed, which is normally the last.
@MainActor final class MarkdownNativeMemo {
    private var blocks: [MarkdownBlock] = []
    private var segments: [MarkdownSegment] = []
    private var type: HelixTypography?

    func segments(_ next: [MarkdownBlock], type: HelixTypography) -> [MarkdownSegment] {
        let same = type == self.type
        var old = 0
        let result = MarkdownNative.ranges(next, type: type).map { range, native in
            while old < segments.count, segments[old].blocks.lowerBound < range.lowerBound { old += 1 }
            // The block above decides the room over the first one.
            if same, old < segments.count, segments[old].blocks == range, (segments[old].text != nil) == native {
                if alike(next, from: max(0, range.lowerBound - 1), to: range.upperBound) { return segments[old] }
            }
            return HelixPerf.time("convert") {
                MarkdownNative.segment(next, range, native: native, type: type)
            }
        }
        (blocks, segments, self.type) = (next, result, type)
        return result
    }

    /// The parser numbers lists and quotes anew each time, so a finished answer
    /// has other numbers than its stream. Only what follows from them counts.
    private func alike(_ next: [MarkdownBlock], from: Int, to: Int) -> Bool {
        guard to <= blocks.count else { return false }
        for index in from..<to {
            var a = blocks[index], b = next[index]
            guard a.nesting.quoteIDs.count == b.nesting.quoteIDs.count else { return false }
            if index > from {
                let old = blocks[index - 1], new = next[index - 1]
                guard a.continuedQuotes(from: old) == b.continuedQuotes(from: new),
                      (a.nesting.orderedListID == old.nesting.orderedListID) == (b.nesting.orderedListID == new.nesting.orderedListID)
                else { return false }
            }
            (a.nesting.quoteIDs, b.nesting.quoteIDs) = ([], [])
            (a.nesting.orderedListID, b.nesting.orderedListID) = (nil, nil)
            guard a == b else { return false }
        }
        return true
    }
}

/// A finished answer is read once, so that leaving a chat and coming back
/// does not parse and convert it again. Bounded by the bytes of the answers.
@MainActor final class MarkdownParsed {
    private static let cache: NSCache<NSString, MarkdownParsed> = {
        let cache = NSCache<NSString, MarkdownParsed>()
        cache.totalCostLimit = 1_000_000
        return cache
    }()

    let blocks: [MarkdownBlock]
    private var segments: [Int: [MarkdownSegment]] = [:]

    private init(_ blocks: [MarkdownBlock]) { self.blocks = blocks }

    /// `blocks` is what the text was read into already, on another thread.
    static func of(_ text: String, sources: [MarkdownSource], blocks: [MarkdownBlock]? = nil) -> MarkdownParsed {
        var key = text
        for source in sources { key += "\u{0}\(source.url.absoluteString) \(source.start) \(source.end) \(source.number)" }
        if let known = cache.object(forKey: key as NSString) { return known }
        let parsed = MarkdownParsed(blocks ?? HelixPerf.time("parse", bytes: text.utf8.count) {
            HelixMarkdown.parse(text, sources: sources)
        })
        cache.setObject(parsed, forKey: key as NSString, cost: key.utf8.count)
        return parsed
    }

    func segments(type: HelixTypography, memo: MarkdownNativeMemo) -> [MarkdownSegment] {
        var hasher = Hasher()
        hasher.combine(type)
        hasher.combine(HelixStyle.current.renderID)
        let key = hasher.finalize()
        if let known = segments[key] { return known }
        let made = memo.segments(blocks, type: type)
        segments[key] = made
        return made
    }
}

extension NSView {
    /// AppKit sets the scale of its own layers only.
    func sharpen() {
        guard let layer, let scale = window?.backingScaleFactor, layer.contentsScale != scale else { return }
        layer.contentsScale = scale
        needsDisplay = true
    }
}

/// A page that scrolls by the keys a text in it has no use for.
@MainActor protocol MarkdownKeyScroller {
    func scroll(with event: NSEvent) -> Bool
}

/// The same transient colors for text views and directly drawn table cells.
@MainActor struct MarkdownRendering {
    let layout: NSTextLayoutManager
    let storage: NSTextContentStorage
    var linkColor: NSColor?

    static func clock(for view: NSView, selector: Selector) -> CADisplayLink {
        let link = view.displayLink(target: view, selector: selector)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        return link
    }

    private func textRange(_ range: NSRange) -> NSTextRange? {
        guard let start = storage.location(storage.documentRange.location, offsetBy: range.location),
              let end = storage.location(start, offsetBy: range.length) else { return nil }
        return NSTextRange(location: start, end: end)
    }

    func clear(_ range: NSRange) {
        if let target = textRange(range) { layout.invalidateRenderingAttributes(for: target) }
    }

    func hide(_ range: NSRange) {
        guard range.length > 0, let target = textRange(range) else { return }
        layout.setRenderingAttributes([.foregroundColor: NSColor.clear, .backgroundColor: NSColor.clear], for: target)
    }

    func paint(_ pace: MarkdownPace, at now: TimeInterval, refresh: Bool) {
        // The grid supplies an immutable attributed string without an NSTextStorage.
        guard let last = pace.spans.last, let text = storage.textStorage ?? storage.attributedString else { return }
        for span in pace.spans {
            if span.start >= now {
                if refresh { hide(NSUnionRange(span.range, last.range)) }
                break
            }
            let opacity = MarkdownReveal.opacity(elapsed: now - span.start)
            text.enumerateAttributes(in: span.range, options: .longestEffectiveRangeNotRequired) { attributes, run, _ in
                guard let target = textRange(run) else { return }
                let link = attributes[.link] == nil ? nil : linkColor
                let color = link ?? attributes[.foregroundColor] as? NSColor ?? .textColor
                var ink: [NSAttributedString.Key: Any] = [.foregroundColor: color.withAlphaComponent(color.alphaComponent * opacity)]
                if let background = attributes[.backgroundColor] as? NSColor {
                    ink[.backgroundColor] = background.withAlphaComponent(background.alphaComponent * opacity)
                }
                layout.setRenderingAttributes(ink, for: target)
            }
        }
    }
}

/// Selectable text that is as tall as its layout at the width it is given.
final class MarkdownTextView: NSTextView, NSTextViewDelegate {
    /// Where the window sends a clicked link.
    var open: OpenURLAction?
    private(set) var wraps = true
    /// Has no quotes to draw.
    var plain = false
    /// What the menu offers after Copy, in place of the usual entries.
    var extras: (() -> [NSMenuItem])?
    /// The text container holds its storage weakly.
    private var contentStorage: NSTextContentStorage?
    private var heights: [CGFloat: CGFloat] = [:]
    private var longest: CGFloat?
    private var pace = MarkdownPace()
    private var clock: CADisplayLink?

    /// A new cell can still contain the text of a different answer.
    enum Reveal { case none, first, append }

    private static let unbounded: CGFloat = 100_000

    static func make() -> MarkdownTextView {
        let container = NSTextContainer(size: NSSize(width: 0, height: 0))
        container.lineFragmentPadding = 0
        container.widthTracksTextView = false
        let layout = NSTextLayoutManager()
        // SwiftUI uses the paragraph spacing without adding the font's own leading.
        layout.usesFontLeading = false
        layout.textContainer = container
        let storage = NSTextContentStorage()
        storage.addTextLayoutManager(layout)
        let view = MarkdownTextView(frame: .zero, textContainer: container)
        view.contentStorage = storage
        view.delegate = view
        view.isEditable = false
        view.drawsBackground = false
        view.textContainerInset = .zero
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        // What SwiftUI text shows for a link in the chat.
        view.linkTextAttributes = [.foregroundColor: NSColor.helixLink, .cursor: NSCursor.pointingHand]
        return view
    }

    /// Replaces only what changed, so a growing answer lays out only its end
    /// and a selection above it stays.
    func show(_ next: NSAttributedString, wraps: Bool = true, reveal: Reveal = .none, now: TimeInterval = CACurrentMediaTime()) {
        if wraps != self.wraps {
            self.wraps = wraps
            heights = [:]
        }
        guard let storage = textContentStorage, let text = storage.textStorage else { return }
        if text.isEqual(to: next) {
            if reveal != .append { finishReveal() }
            if reveal == .first {
                pace.append(next.string, after: 0, now: now)
                paint(at: now, refresh: true)
            }
            return
        }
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
        // A new scalar can extend the last character, or share the leading
        // surrogate of the one it replaces.
        if same > 0, same < next.length {
            same = new.rangeOfComposedCharacterSequence(at: same).location
        }
        let revised = reveal == .append && same < text.length && !next.string.utf8.starts(with: text.string.utf8)
        longest = nil
        replace(next, from: same, storage: storage, text: text, reveal: revised ? .none : reveal, now: now)
    }

    /// The same text with more at its end. Everything before `start` keeps its layout.
    func grow(_ next: NSAttributedString, from start: Int, reveal: Reveal = .none, now: TimeInterval = CACurrentMediaTime()) {
        guard let storage = textContentStorage, let text = storage.textStorage, start >= 0, start <= text.length, text.length <= next.length else {
            return show(next, wraps: wraps, reveal: reveal, now: now)
        }
        let known = longest
        replace(next, from: start, storage: storage, text: text, reveal: reveal, now: now)
        // No line gets shorter, so only the new ones can be the longest.
        guard !wraps, let known, let layout = lay(Self.unbounded),
              let from = storage.location(storage.documentRange.location, offsetBy: start) else { return longest = nil }
        var width: CGFloat = 0
        layout.enumerateTextLayoutFragments(from: from, options: [.ensuresLayout]) { fragment in
            for line in fragment.textLineFragments { width = max(width, line.typographicBounds.width) }
            return true
        }
        longest = max(known, ceil(width))
    }

    private func replace(_ next: NSAttributedString, from start: Int, storage: NSTextContentStorage,
                         text: NSTextStorage, reveal: Reveal, now: TimeInterval) {
        if reveal != .append { finishReveal() }
        // Syntax highlighting can revisit earlier characters. Fade only the
        // letters beyond the old end, regardless of how far back the edit goes.
        let offset = reveal == .first ? 0 : text.length
        let selected = selectedRanges
        heights = [:]
        storage.performEditingTransaction {
            text.replaceCharacters(in: NSRange(location: start, length: text.length - start),
                                   with: next.attributedSubstring(from: NSRange(location: start, length: next.length - start)))
        }
        if selected.contains(where: { $0.rangeValue.length > 0 }),
           selected.allSatisfy({ NSMaxRange($0.rangeValue) <= text.length }), selectedRanges != selected {
            selectedRanges = selected
        }
        guard reveal != .none else { return }
        pace.append(next.string, after: offset, now: now)
        // A plain append keeps earlier rendering attributes. Leave their next
        // update to the display link instead of painting twice in one frame.
        if clock != nil, start == offset, let rendering {
            rendering.hide(NSRange(location: offset, length: next.length - offset))
        } else {
            paint(at: now, refresh: true)
        }
    }

    // MARK: Streaming ink

    private var rendering: MarkdownRendering? {
        guard let layout = textLayoutManager, let storage = contentStorage else { return nil }
        return MarkdownRendering(layout: layout, storage: storage, linkColor: linkTextAttributes?[.foregroundColor] as? NSColor)
    }

    func finishReveal() {
        guard !pace.spans.isEmpty || clock != nil else { return }
        clock?.invalidate()
        clock = nil
        if let first = pace.spans.first, let last = pace.spans.last {
            rendering?.clear(NSUnionRange(first.range, last.range))
            redrawInk(from: first.range.location)
        }
        pace = MarkdownPace()
    }

    @objc private func frame(_ sender: CADisplayLink) { paint(at: CACurrentMediaTime()) }

    /// Rendering attributes leave the stored colors, layout and selection alone.
    /// A storage edit or appearance change also needs the hidden suffix repainted.
    func paint(at now: TimeInterval, refresh: Bool = false) {
        guard let rendering, let first = pace.spans.first else { return finishReveal() }
        // Include the groups retiring this frame, even on the final tick.
        defer { redrawInk(from: first.range.location) }
        if let retired = pace.retire(at: now) { rendering.clear(retired) }
        guard !pace.spans.isEmpty else { return finishReveal() }
        effectiveAppearance.performAsCurrentDrawingAppearance {
            rendering.paint(pace, at: now, refresh: refresh)
        }
        if clock == nil, window != nil {
            clock = MarkdownRendering.clock(for: self, selector: #selector(frame(_:)))
        }
    }

    /// AppKit caches paragraphs in separate views. Invalidating only the
    /// text view leaves the last translucent image in those views on scroll.
    private func redrawInk(from offset: Int) {
        guard !bounds.isEmpty else { return }
        var region = bounds
        if let storage = contentStorage, let start = storage.location(storage.documentRange.location, offsetBy: offset),
           let fragment = textLayoutManager?.textLayoutFragment(for: start) {
            let y = textContainerOrigin.y + fragment.layoutFragmentFrame.minY
            region.origin.y = y
            region.size.height = max(0, bounds.maxY - y)
        }
        func invalidate(_ view: NSView, in rect: NSRect) {
            view.setNeedsDisplay(rect)
            for child in view.subviews where child.frame.intersects(rect) {
                invalidate(child, in: child.convert(rect, from: view).intersection(child.bounds))
            }
        }
        invalidate(self, in: region)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil else { return finishReveal() }
        if !pace.spans.isEmpty { paint(at: CACurrentMediaTime(), refresh: true) }
    }

    override func viewDidHide() {
        super.viewDidHide()
        finishReveal()
    }

    // MARK: Layout

    private func lay(_ width: CGFloat) -> NSTextLayoutManager? {
        guard let container = textContainer, let layout = textLayoutManager else { return nil }
        if container.size.width != width { container.size = NSSize(width: width, height: 0) }
        layout.ensureLayout(for: layout.documentRange)
        return layout
    }

    /// Lays the text out for a width that the view does not have yet. AppKit
    /// gives the container the view's own width back, so the view takes the
    /// width while the body reads the layout.
    private func measure<T>(_ width: CGFloat, _ body: (NSTextLayoutManager) -> T) -> T? {
        let size = frame.size
        // Text that does not wrap is laid out the same in any frame.
        let resize = wraps && size.width > 0 && size.width != width
        if resize { super.setFrameSize(NSSize(width: width, height: size.height)) }
        defer {
            if resize {
                super.setFrameSize(size)
                _ = lay(wraps ? size.width : Self.unbounded)
            }
        }
        return lay(width).map(body)
    }

    /// The height of the whole text at a width.
    func height(width: CGFloat) -> CGFloat {
        let width = wraps ? width : Self.unbounded
        if let known = heights[width] { return known }
        var bottom: CGFloat = 0
        _ = measure(width) { layout in
            layout.enumerateTextLayoutFragments(from: layout.documentRange.endLocation, options: [.reverse, .ensuresLayout]) { fragment in
                guard let line = fragment.textLineFragments.last else { return false }
                bottom = fragment.layoutFragmentFrame.minY + line.typographicBounds.maxY
                return false
            }
        }
        if heights.count > 8 { heights = [:] }
        heights[width] = ceil(bottom)
        return ceil(bottom)
    }

    /// The width of the longest line when nothing wraps it.
    var naturalWidth: CGFloat {
        if let longest { return longest }
        let width = ceil(lines(at: Self.unbounded).map(\.width).max() ?? 0)
        longest = width
        return width
    }

    /// The lines as laid out: the text of each and how wide it is.
    func lines(at width: CGFloat) -> [(text: String, width: CGFloat)] {
        var result: [(String, CGFloat)] = []
        _ = measure(width) { layout in
            layout.enumerateTextLayoutFragments(from: layout.documentRange.location, options: [.ensuresLayout]) { fragment in
                for line in fragment.textLineFragments {
                    let text = (line.attributedString.string as NSString).substring(with: line.characterRange)
                    result.append((text, line.typographicBounds.width))
                }
                return true
            }
        }
        return result
    }

    override func setFrameSize(_ size: NSSize) {
        super.setFrameSize(size)
        // Measuring at other widths leaves the container at the last one asked.
        let width = wraps ? size.width : Self.unbounded
        if width > 0, textContainer?.size.width != width { _ = lay(width) }
    }

    override func layout() {
        super.layout()
        let width = wraps ? bounds.width : Self.unbounded
        if width > 0, textContainer?.size.width != width { _ = lay(width) }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        guard let layout = textLayoutManager else { return }
        layout.invalidateRenderingAttributes(for: layout.documentRange)
        if !pace.spans.isEmpty { paint(at: CACurrentMediaTime(), refresh: true) }
        needsDisplay = true
    }

    /// One selection at a time, as in SwiftUI text.
    override func resignFirstResponder() -> Bool {
        setSelectedRange(NSRange(location: selectedRange().location, length: 0))
        return super.resignFirstResponder()
    }

    func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
        guard let open, let url = link as? URL else { return false }
        open(url)
        return true
    }

    /// The chat scrolls for a text that is read. The text would take the keys and do nothing.
    override func keyDown(with event: NSEvent) {
        let list = sequence(first: self as NSView, next: \.superview).lazy.compactMap { $0 as? MarkdownKeyScroller }.first
        if event.modifierFlags.isDisjoint(with: [.command, .control, .option]), list?.scroll(with: event) == true { return }
        super.keyDown(with: event)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        guard let extras else { return super.menu(for: event) }
        let menu = NSMenu()
        if selectedRange().length > 0 { menu.addItem(withTitle: "Copy", action: #selector(copy(_:)), keyEquivalent: "") }
        for item in extras() { menu.addItem(item) }
        return menu
    }

    override func draw(_ dirtyRect: NSRect) {
        if !plain { drawQuotes() }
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
            NSColor(Color.helixFrame).setFill()
            for depth in 0..<quote.depth {
                let above = depth < quote.continued ? quote.gap : 0
                NSRect(x: CGFloat(depth) * 14, y: top - above, width: 3, height: bottom - top + above).fill()
            }
            return true
        }
    }

    /// The clipboard gets ordinary line breaks and list markers.
    var copyText: String {
        let range = selectedRange()
        let text = range.length > 0 ? (string as NSString).substring(with: range) : string
        if !text.isEmpty, textContentStorage?.textStorage?.attribute(.helixVerbatim, at: 0, effectiveRange: nil) != nil { return text }
        return text.components(separatedBy: "\n").map { line in
            line.hasPrefix("\t") ? String(line.dropFirst()).replacingOccurrences(of: "\t", with: " ") : line
        }.joined(separator: "\n").replacingOccurrences(of: "\u{2028}", with: "\n")
    }

    override var writablePasteboardTypes: [NSPasteboard.PasteboardType] { [.string] }

    override func writeSelection(to pasteboard: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard type == .string else { return super.writeSelection(to: pasteboard, type: type) }
        return pasteboard.setString(copyText, forType: type)
    }
}

/// One segment, or one code block, inside SwiftUI.
struct MarkdownNativeText: NSViewRepresentable {
    let text: NSAttributedString
    var wraps = true
    var inlineActions = false

    func makeNSView(context: Context) -> MarkdownTextView { MarkdownTextView.make() }

    func updateNSView(_ view: MarkdownTextView, context: Context) {
        view.open = context.environment.openURL
        let ink = context.environment.helixLocalAccent.map { NSColor($0) }
            ?? (inlineActions ? NSColor(Color.helixConversation) : NSColor.helixLink)
        if view.linkTextAttributes?[.foregroundColor] as? NSColor != ink {
            view.linkTextAttributes = [.foregroundColor: ink, .cursor: NSCursor.pointingHand]
        }
        view.show(text, wraps: wraps, reveal: context.environment.revealMarkdown)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView view: MarkdownTextView, context: Context) -> CGSize? {
        view.show(text, wraps: wraps, reveal: context.environment.revealMarkdown)
        guard wraps else {
            let width = view.naturalWidth
            return CGSize(width: width, height: view.height(width: width))
        }
        var width = proposal.width ?? .infinity
        if !width.isFinite { width = view.naturalWidth }
        else if inlineActions { width = min(width, view.naturalWidth) }
        guard width >= 1 else { return CGSize(width: 0, height: 0) }
        return CGSize(width: width, height: view.height(width: width))
    }
}

extension EnvironmentValues {
    /// Off where the SwiftUI renderer is the one being compared.
    @Entry var helixNativeText: Bool = !HelixPerf.swiftUIText
    @Entry var helixStreamingMarkdown = false

    @MainActor var allowsMarkdownMotion: Bool {
        MarkdownPace.enabled(visible: helixWindowVisible, reduceMotion: accessibilityReduceMotion,
                             voiceOver: accessibilityVoiceOverEnabled || HelixPerf.voiceOver)
    }

    @MainActor fileprivate var revealMarkdown: MarkdownTextView.Reveal {
        helixStreamingMarkdown && allowsMarkdownMotion ? .append : .none
    }
}
