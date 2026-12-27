import AppKit
import SwiftUI

// The reference is the SwiftUI renderer of the same build, so this needs no
// stored pictures. A difference of more than 2 pt or another line break fails.

/// Compares MarkdownNative with the SwiftUI renderer: heights and line breaks
/// at the widths of the chat, links and copied text. `--bench` times it, and
/// `--pictures DIR` writes both renderings side by side.
@main @MainActor struct NativeMarkdownCheck {
    static let widths: [CGFloat] = [334, 650, 688]

    static let samples: [(String, String)] = [
        ("latin", "The measured run finished in 142 ms with cache=4, slightly ahead of the previous one. The reply continues with enough ordinary prose to wrap over several lines, so the paragraph grows while it is being read."),
        ("cyrillic", "Замер завершился за 142 мс, чуть быстрее предыдущего. Ответ продолжается обычным текстом, чтобы абзац занял несколько строк и вырос, пока его читают; перенос слов должен совпасть."),
        ("emoji", "Done ✅ and shipped 🚀 to the team 👩‍💻. A line with emoji 🎉 should keep its height, even when it wraps onto the next line of a narrow window 🙂 and again after that."),
        ("strong", "A **strong phrase** and *an emphasized one* inside ***ordinary prose*** that is long enough to wrap twice at the narrow width and once at the wide one."),
        ("code", "Call `HelixMarkdown.parse(_:)` with `streaming: true`, then read `macos/UI/Markdown.swift` and the `MarkdownStream` memo before changing `boundary.bytes`."),
        ("link", "See the [previous run](https://example.org/1) and the [documentation of TextKit](https://example.org/textkit) for the details of how fragments are laid out."),
        ("breaks", "First line of a paragraph\nsecond line after a soft break\nthird line, which is much longer than the others and wraps in every width that the chat column can take."),
        ("tags", "Water is H<sub>2</sub>O, the area is r<sup>2</sup>, press <kbd>⌘K</kbd>, <u>underlined</u> and <mark>marked</mark> text, ~~struck~~ too."),
        ("h1", "# A first heading that is long enough to wrap in the narrow column"),
        ("h2", "## Section 12"),
        ("h3", "### Раздел с кириллицей и emoji 🚀"),
        ("bullets", "- First point with *emphasis* and a longer explanation that wraps onto a second line in a narrow window\n- Second point\n  - Nested step one\n  - Nested step two, which is also long enough to wrap at the narrow width of the chat"),
        ("ordered", "9. Ninth\n10. Tenth point with a longer explanation that wraps onto a second line in a narrow window\n11. Eleventh"),
        ("quote", "> A quotation that arrives in pieces and explains the result of the section in enough words to wrap.\n>\n> Its second paragraph."),
        ("document", "## Section 3\n\nThe measured run 3 finished in **342 ms** with `cache=3`, slightly ahead of the [previous one](https://example.org/3). The reply continues with enough ordinary prose to wrap.\n\n- First point with *emphasis*\n- Second point\n  1. Nested step one\n  2. Nested step two\n\n> A quotation that arrives in pieces.\n\nПоследний абзац на русском языке, который тоже переносится на вторую строку."),
        ("fence", "```rust\nfn section(values: &[u64]) -> u64 {\n    // Pick the middle value of a sorted copy.\n    let mut sorted = values.to_vec();\n    sorted.sort_unstable();\n    sorted[sorted.len() / 2]\n}\n```"),
    ]

    static func main() {
        let arguments = Array(CommandLine.arguments.dropFirst())
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.prohibited)
        let root = URL(fileURLWithPath: ProcessInfo.processInfo.environment["HELIX_FONTS"] ?? "")
        HelixTypography.register(in: root)
        guard HelixTypography.available else { fail("Inter is not registered.") }
        if let at = arguments.firstIndex(of: "--pictures") { return pictures(URL(fileURLWithPath: arguments[at + 1])) }
        if arguments.contains("--bench") { return bench() }
        if arguments.contains("--bars") { return verifyBars() }
        verifyReveal()
        verifyContents()
        verifyGeometry(verbose: arguments.contains("--verbose"))
        verifyBaselines()
        verifyCode()
        verifyTables()
    }

    static func table(_ source: String) -> MarkdownBlock.Table {
        for block in HelixMarkdown.parse(source) { if case .table(let table) = block.kind { return table } }
        fail("No table in \(source)")
    }

    /// The lazy rows of a SwiftUI table are only estimated until they are laid out.
    static func laidHeight(_ source: String, _ type: HelixTypography, _ width: CGFloat) -> CGFloat {
        let laid = hosted(source, type, width, native: false)
        var height: CGFloat = -1
        for _ in 0..<8 where height != laid.host.fittingSize.height {
            height = laid.host.fittingSize.height
            settle(laid.host)
        }
        return height
    }

    /// A table has the height of the SwiftUI one at every width, and one that
    /// grows cell by cell that of one made at once.
    static func verifyTables() {
        let samples = [
            ("short", "| Step | Time | Note |\n|:--|--:|:-:|\n| one | 12 ms | ok |\n| two | 1,240 ms | slow |\n| three | | `cache` |"),
            ("wrapping", "| Name | What it does and why it is here | Result |\n|---|---|---|\n| **HelixMarkdown** | Reads a text into blocks, then hands each of them to the view that draws it in the chat, *also while it streams* | See [the notes](https://example.org/a) |\n| `TranscriptView` | Замер завершился за 142 мс, чуть быстрее предыдущего, и абзац занял несколько строк | H<sub>2</sub>O ✅ |"),
            ("wide", "| A long heading one | A long heading two | A long heading three | A long heading four | A long heading five | A long heading six |\n|---|---|---|---|---|---|\n| some value here | another value here | a third value here | a fourth value here | a fifth value here | a sixth value here |"),
        ]
        var cases = 0
        for style in HelixStyle.all {
            for size in [13, 14, 17] {
                let type = typography(size, style)
                for (name, source) in samples {
                    for width in [334, 500, 688] as [CGFloat] {
                        let view = MarkdownGridView(frame: .zero)
                        view.show(MarkdownGrid(table(source), type: type), gap: 0, lead: 0, open: nil)
                        let made = view.height(width: width)
                        let wanted = laidHeight(source, type, width)
                        guard abs(made - wanted) <= 1.5 else { fail("table \(name) (\(style.id) \(size) pt \(width)): \(made), SwiftUI \(wanted)") }
                        cases += 1
                    }
                }
            }
        }
        let type = typography(14)
        let pieces = MarkdownPieces()
        func revision(_ text: String) -> Int {
            let next = pieces.make(text, citations: [], commentary: false, streaming: true, answeredAt: 0, type: type)
            guard let first = next.first, case .table = first.shown else { fail("Missing streamed table.") }
            return first.content
        }
        let headings = "| Name | Bytes |\n|---|---"
        guard revision(headings) != revision(headings + ":|") else { fail("A streamed alignment change kept the previous table.") }
        for (name, source) in samples {
            let head = source.split(separator: "\n", omittingEmptySubsequences: false).prefix(2).joined(separator: "\n").count
            let grown = MarkdownGrid(table(String(source.prefix(head))), type: type), view = MarkdownGridView(frame: .zero)
            var first: MarkdownGrid.Cell?
            for end in stride(from: head, through: source.count, by: 3) + [source.count] {
                let next = table(String(source.prefix(end)))
                grown.take(next)
                view.show(grown, gap: 5, lead: 9, open: nil)
                let once = MarkdownGridView(frame: .zero)
                once.show(MarkdownGrid(next, type: type), gap: 5, lead: 9, open: nil)
                guard view.height(width: 500) == once.height(width: 500) else { fail("table \(name): another height after growing") }
                guard first == nil || first === grown.content.rows[0][0] else { fail("table \(name): an unchanged cell was made again") }
                first = grown.content.rows[0][0]
            }
        }
        let copied = table("| A | B |\n|---|---|\n| one, two | say \"hi\" |\n| | 3 |")
        guard copied.text(separator: "\t") == "A\tB\none, two\tsay \"hi\"\n\t3",
              copied.text(separator: ",") == "A,B\n\"one, two\",\"say \"\"hi\"\"\"\n,3" else { fail("Copied table differs: \(copied.text(separator: ","))") }
        // A view that is used again shows its rows, for the same table and for another one.
        func long(_ word: String, _ count: Int) -> MarkdownGrid {
            MarkdownGrid(table("| Step | Words |\n|---|---|\n" + (0..<count).map { "| \(word) \($0) | Some words |\n" }.joined()), type: type)
        }
        func drawn(_ view: MarkdownGridView, _ grid: MarkdownGrid, near: ClosedRange<CGFloat>) -> Data {
            view.show(grid, gap: 5, lead: 0, open: nil)
            view.setFrameSize(NSSize(width: 500, height: view.height(width: 500)))
            return seen(view, near: near)
        }
        /// As the list does with a height that it knows.
        func seen(_ view: MarkdownGridView, near: ClosedRange<CGFloat>) -> Data {
            view.reveal(near)
            view.layoutSubtreeIfNeeded()
            let part = NSRect(x: 0, y: 0, width: 500, height: 600)
            guard let picture = view.bitmapImageRepForCachingDisplay(in: part) else { fail("No picture of a table.") }
            view.cacheDisplay(in: part, to: picture)
            return picture.tiffRepresentation ?? Data()
        }
        let first = long("Alpha", 100), second = long("Bravo", 80), top: ClosedRange<CGFloat> = 0...600
        // In a window a view is laid out only when it asks for it.
        let used = MarkdownGridView(frame: .zero), page = NSView(frame: NSRect(x: 0, y: 0, width: 500, height: 600)), holder = window(page, page.frame.size)
        defer { holder.contentView = nil }
        page.addSubview(used)
        func fresh(_ grid: MarkdownGrid) -> Data {
            let view = MarkdownGridView(frame: .zero)
            page.addSubview(view)
            defer { view.removeFromSuperview() }
            return drawn(view, grid, near: top)
        }
        let empty = drawn(used, first, near: 90_000...91_000)
        // The first layout asks for one more.
        page.layoutSubtreeIfNeeded()
        used.reuse()
        used.show(first, gap: 5, lead: 0, open: nil)
        let again = seen(used, near: top)
        guard again != empty, again == fresh(first) else { fail("A table that comes back lacks its rows.") }
        used.reuse()
        let other = drawn(used, second, near: top)
        guard other != again, other == fresh(second) else { fail("A view shows rows of its last table.") }
        // Adjacent identical cells share a layout. Fading the second one
        // must leave the previously drawn value at full opacity.
        let source = "| Step | Status |\n|---|---|\n| First | Ready |\n| Next | "
        let grid = MarkdownGrid(table(source + "|"), type: type)
        let before = drawn(used, grid, near: top)
        grid.take(table(source + "Ready |"))
        used.show(grid, gap: 5, lead: 0, open: nil, reveal: .append, now: CACurrentMediaTime() + 60)
        guard seen(used, near: top) == before else { fail("A new table cell appeared in one frame or dimmed its neighbour.") }
        used.finishReveal()
        let after = seen(used, near: top)
        guard after != before, after == fresh(grid) else { fail("A table kept unfinished ink after completion.") }
        // Blocks inside a list stand and take room as in SwiftUI.
        for source in ["- Point\n\n  ```swift\n  let a = 1\n  ```\n- Next", "10. Point\n\n    | A | B |\n    |---|---|\n    | 1 | 2 |\n\nAfter.", "Text\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n## Next"] {
            for width in widths {
                var total: CGFloat = 0, own = 0
                for piece in MarkdownPieces().make(source, citations: [], commentary: false, streaming: true, answeredAt: 0, type: type) {
                    switch piece.shown {
                    case .native(let segment):
                        let text = MarkdownTextView.make()
                        text.show(segment.text!)
                        total += segment.gap + text.height(width: width)
                    case .code(let code, let gap, let lead):
                        let view = MarkdownCodeView(frame: .zero)
                        view.show(code, gap: gap, lead: lead)
                        (total, own) = (total + view.height(width: width), own + 1)
                    case .table(let grid, let gap, let lead):
                        let view = MarkdownGridView(frame: .zero)
                        view.show(grid, gap: gap, lead: lead, open: nil)
                        (total, own) = (total + view.height(width: width), own + 1)
                    case .hosted: fail("Hosted in \(source)")
                    }
                }
                let wanted = laidHeight(source, type, width)
                guard own == 1, abs(total - wanted) <= 2 else { fail("\(source.debugDescription) at \(width): \(total), SwiftUI \(wanted)") }
            }
        }
        print("tables: \(cases) heights as SwiftUI, growing gives what making at once does")
    }

    /// A code block that grows in pieces has the colors, the size and the text of
    /// one that is made at once, and that of the SwiftUI block.
    static func verifyCode() {
        let type = typography(14)
        let samples = [
            ("rust", "/* A comment\nover \"two\" lines */\nfn section(values: &[u64]) -> u64 {\n    // Pick the middle value of a sorted copy, which makes this line rather long for a narrow window.\n    let name = \"a /* b */\";\n    sorted[sorted.len() / 2]\n}\n\n/* Open"),
            ("python", "def run(values):\n    # Not 'a string'\n    return \"one\" if values else None\n\nprint(run([1, 2.5, 0x1f]))"),
            ("css", ".a\n\n  { color : #fff; --gap: 2px }\n/* x\n*/ @media print { b\n: c }"),
            ("html", "<p class=\"a\">One</p>\n<!-- two\nthree -->\n<br/>"), ("yaml", "name: value # note\n\nlist:\n  - \"a\": 1"),
            ("diff", "@@ -1 +1 @@\n-old\n+new\n same"), ("sh", "export A=$HOME # x\nif true; then echo 'два 🚀'; fi"), ("", "plain\n\ttext"),
        ]
        var random = SystemRandomNumberGenerator()
        for (language, source) in samples {
            for round in 0..<40 {
                let grown = MarkdownCode("", language: language, type: type, highlighted: true)
                let view = MarkdownCodeView(frame: NSRect(x: 0, y: 0, width: 420, height: 100))
                var end = 0
                while end < source.count {
                    end = min(source.count, end + (round == 0 ? 1 : Int.random(in: 1...30, using: &random)))
                    let text = String(source.prefix(end))
                    grown.take(text)
                    let once = MarkdownCode(text, language: language, type: type, highlighted: true)
                    guard grown.text.isEqual(to: once.text) else { fail("\(language): colors differ after \(text.debugDescription)") }
                    guard once.text.isEqual(to: MarkdownNative.code(text, language: language, type: type)) else { fail("\(language): not the colors of the SwiftUI block") }
                    // A view does not have to see every text.
                    if round % 2 == 1, Bool.random(using: &random) { continue }
                    view.show(grown, gap: 13, lead: 0)
                    let height = view.height(width: 420)
                    view.setFrameSize(NSSize(width: 420, height: height))
                    view.layoutSubtreeIfNeeded()
                    let fresh = MarkdownCodeView(frame: view.frame)
                    fresh.show(once, gap: 13, lead: 0)
                    guard view.text.string == text, height == fresh.height(width: 420), view.text.naturalWidth == fresh.text.naturalWidth else {
                        fail("\(language): \(height) and \(view.text.naturalWidth) after growing, \(fresh.height(width: 420)) and \(fresh.text.naturalWidth) at once")
                    }
                }
            }
            for width in widths {
                let view = MarkdownCodeView(frame: .zero)
                view.show(MarkdownCode(source, language: language, type: type, highlighted: true), gap: 0, lead: 0)
                // A windowless size proposal can omit the space for a legacy scroll bar.
                let wanted = laidHeight("```\(language)\n\(source)\n```", type, width)
                guard abs(view.height(width: width) - wanted) <= 1 else { fail("\(language): \(view.height(width: width)) at \(width), SwiftUI \(wanted)") }
            }
        }
        // Colors end at a limit, also inside a comment that goes on after it.
        let line = "a line of a long comment\n"
        for (language, opening, ending) in [("rust", "/* ", "*/\nlet x = 1;"), ("html", "<!-- ", "-->\n<br/>")] {
            let source = "let a = \"b\";\n" + opening + String(repeating: line, count: 700) + ending
            let grown = MarkdownCode("", language: language, type: type, highlighted: true)
            for end in (Array(stride(from: 14_000, to: source.count, by: 397)) + [16_383, 16_384, 16_385, source.count]).sorted() {
                let text = String(source.prefix(end))
                grown.take(text)
                guard grown.text.isEqual(to: MarkdownNative.code(text, language: language, type: type)) else { fail("\(language): not the colors of the SwiftUI block at \(end) characters") }
            }
        }
        // The name of the language arrives in pieces too.
        let named = MarkdownCodeView(frame: NSRect(x: 0, y: 0, width: 420, height: 80))
        for (name, source) in [("r", ""), ("rust", "let a = 3;\nlet b = 4;\nlet c = a * b;")] {
            let block = MarkdownCode(source, language: name, type: type, highlighted: true)
            named.show(block, gap: 0, lead: 0)
            named.setFrameSize(NSSize(width: 420, height: named.height(width: 420)))
            named.layoutSubtreeIfNeeded()
            let fresh = MarkdownCodeView(frame: named.frame)
            fresh.show(block, gap: 0, lead: 0)
            guard named.frame.height == fresh.height(width: 420) else { fail("Completing the language name clipped the code.") }
        }
        guard named.label.frame.width >= named.label.cell!.cellSize.width else { fail("The name of the language is cut off.") }
        print("code blocks: growing gives what making at once does")
    }

    /// Scroll bars that are always visible take room of their own, as in SwiftUI.
    static func verifyBars() {
        UserDefaults.standard.setVolatileDomain(["AppleShowScrollBars": "Always"], forName: UserDefaults.argumentDomain)
        guard NSScroller.preferredScrollerStyle == .legacy else { fail("The scroll bars are not always visible.") }
        verifyTables()
        let type = typography(14), long = "let long = [" + (0..<90).map(String.init).joined(separator: ", ") + "];\nshort"
        for (source, sideways) in [(long, true), ("short", false)] {
            let view = MarkdownCodeView(frame: NSRect(x: 0, y: 0, width: 420, height: 0))
            view.show(MarkdownCode(source, language: "rust", type: type, highlighted: true), gap: 0, lead: 0)
            let made = view.height(width: 420), wanted = laidHeight("```rust\n\(source)\n```", type, 420)
            guard abs(made - wanted) <= 1.5 else { fail("code: \(made) with a scroll bar, SwiftUI \(wanted)") }
            view.setFrameSize(NSSize(width: 420, height: made))
            view.layoutSubtreeIfNeeded()
            let clip = views(view, MarkdownSideways.self)[0].contentView, text = view.text.convert(view.text.bounds, to: clip)
            guard clip.documentRect.height <= clip.bounds.height, clip.bounds.contains(NSPoint(x: 20, y: text.maxY)),
                  sideways == (clip.documentRect.width > clip.bounds.width) else { fail("A scroll bar covers code: \(text) in \(clip.bounds)") }
        }
        print("scroll bars: always visible ones cover nothing")
    }

    static func fail(_ message: String) -> Never {
        print("native markdown: \(message)")
        exit(1)
    }

    static func typography(_ size: Int, _ style: HelixStyle = .instrument) -> HelixTypography {
        HelixStyle.current = style
        var type = HelixTypography()
        type.size = CGFloat(size)
        return type.themed(style)
    }

    static func answer(_ source: String, _ type: HelixTypography, _ width: CGFloat, native: Bool,
                       streaming: Bool = false) -> AnyView {
        AnyView(HelixMarkdown(text: source, citations: [], streaming: streaming, showsCopyButton: false)
            .environment(\.helixType, type).environment(\.helixNativeText, native).tint(.helixMint)
            .frame(width: width, alignment: .topLeading))
    }

    static func height(_ source: String, _ type: HelixTypography, _ width: CGFloat, native: Bool) -> CGFloat {
        let host = NSHostingController(rootView: answer(source, type, width, native: native))
        return host.sizeThatFits(in: CGSize(width: width, height: 100_000)).height
    }

    /// The answer in a window, so that its text views exist.
    static func hosted(_ source: String, _ type: HelixTypography, _ width: CGFloat, native: Bool = true,
                       streaming: Bool = false) -> (host: NSHostingView<AnyView>, window: NSWindow) {
        let host = NSHostingView(rootView: answer(source, type, width, native: native, streaming: streaming))
        host.frame = NSRect(origin: .zero, size: NSSize(width: width, height: 800))
        let window = window(host, host.frame.size)
        settle(host)
        return (host, window)
    }

    static func settle(_ host: NSHostingView<AnyView>) {
        host.layoutSubtreeIfNeeded()
        let height = host.fittingSize.height
        if height != host.frame.height { host.window?.setContentSize(NSSize(width: host.frame.width, height: height)) }
        host.layoutSubtreeIfNeeded()
    }

    static func views<T: NSView>(_ view: NSView, _: T.Type) -> [T] {
        (view as? T).map { [$0] } ?? view.subviews.flatMap { views($0, T.self) }
    }

    /// From the top of the answer down.
    static func texts(_ view: NSView) -> [MarkdownTextView] {
        views(view, MarkdownTextView.self).sorted { $0.convert(NSPoint.zero, to: view).y < $1.convert(NSPoint.zero, to: view).y }
    }

    static func verifyReveal() {
        // Run the real native edit and drawing code on a manual clock. No
        // display callbacks or changes to system accessibility preferences.
        let view = MarkdownTextView.make()
        guard let layout = view.textLayoutManager, let storage = view.textContentStorage else { fail("Missing TextKit 2.") }
        func ink(_ offset: Int) -> NSColor? {
            var result: NSColor?
            layout.enumerateRenderingAttributes(from: layout.documentRange.location, reverse: false) { _, attributes, range in
                let from = storage.offset(from: storage.documentRange.location, to: range.location)
                let to = storage.offset(from: storage.documentRange.location, to: range.endLocation)
                if (from..<to).contains(offset) { result = attributes[.foregroundColor] as? NSColor }
                return to <= offset
            }
            return result
        }

        let type = typography(14)
        let prefix = "let example = ", extra = "👩‍💻 Привет, мир!"
        let next = MarkdownNative.code(prefix + extra, language: "swift", type: type)
        let start = prefix.utf16.count, end = next.length - 1
        view.show(MarkdownNative.code(prefix, language: "swift", type: type))
        let selection = NSRange(location: 4, length: 7)
        view.setSelectedRange(selection)
        // The tokenizer can re-highlight even the selected word.
        view.grow(next, from: 0, reveal: .append, now: 0)
        let height = view.height(width: 120)
        guard ink(start) == .clear, ink(end) == .clear, ink(4) == nil,
              view.string == prefix + extra, view.copyText == "example" else {
            fail("New native text appeared at full opacity or lost its selectable layout.")
        }
        view.paint(at: 0.07)
        guard let half = ink(start), abs(half.alphaComponent - 0.5) < 0.001, ink(start + 4) == half,
              ink(end) == .clear, view.selectedRange() == selection, view.height(width: 120) == height,
              view.textStorage?.isEqual(to: next) == true else { fail("Revealing ink changed the glyph, selection or stored colors.") }
        view.show(next)
        guard ink(start) == nil, ink(end) == nil, view.copyText == "example" else { fail("Completion left a pending fade.") }

        // AppKit can cache each paragraph in its own view. A fresh bitmap
        // of the parent would hide a stale paragraph on screen.
        final class Paragraph: NSView {
            var redrawn = false
            override func setNeedsDisplay(_ rect: NSRect) {
                if rect.intersects(bounds) { redrawn = true }
                super.setNeedsDisplay(rect)
            }
        }
        let prose = MarkdownTextView.make()
        let page = window(prose, NSSize(width: 320, height: 100))
        defer { page.contentView = nil }
        let content = NSView(frame: prose.bounds), heading = Paragraph(frame: prose.bounds)
        prose.addSubview(content)
        content.addSubview(heading)
        prose.show(NSAttributedString(string: "Section 3\nThe next paragraph"), reveal: .first, now: 0)
        heading.redrawn = false
        prose.paint(at: 0.07)
        guard heading.redrawn else { fail("A paragraph kept the first translucent frame.") }
        heading.redrawn = false
        prose.paint(at: 0.5)
        guard heading.redrawn else { fail("The final frame left stale ink on screen.") }

        let motion = MarkdownPace.enabled(visible: true, reduceMotion: true, voiceOver: false)
        let more = MarkdownNative.code(next.string + " ещё", language: "swift", type: type)
        view.grow(more, from: start, reveal: motion ? .append : .none, now: 1)
        guard ink(more.length - 1) == nil, !MarkdownPace.enabled(visible: true, reduceMotion: false, voiceOver: true)
        else { fail("Reduced motion or VoiceOver delayed new text.") }

        var pace = MarkdownPace()
        let burst = String(repeating: extra, count: 12)
        pace.append(burst, after: 0, now: 0)
        guard let last = pace.spans.last, (0.12...0.22).contains(last.start) else { fail("An isolated burst was not paced.") }
        let early = pace.spans.prefix { $0.start <= 0.04 }.map(\.start)
        pace.append(burst + burst, after: burst.utf16.count, now: 0.04)
        guard pace.spans.prefix(early.count).map(\.start) == early,
              let caught = pace.spans.first(where: { NSMaxRange($0.range) >= burst.utf16.count }), caught.start < last.start,
              pace.retire(at: 0.04 + 0.22 + MarkdownReveal.duration) == NSRange(location: 0, length: burst.utf16.count * 2),
              pace.spans.isEmpty else { fail("Catching up replayed visible letters or left a typing queue.") }
        pace.append("👩", after: 0, now: 1)
        pace.append("👩‍💻Я", after: 2, now: 1.02)
        guard pace.spans.map(\.range) == [NSRange(location: 0, length: 5), NSRange(location: 5, length: 1)],
              pace.spans.first?.start == 1 else { fail("A packet split an emoji into separate fades.") }
        print("native ink: pacing, grapheme boundaries, selection, completion and accessibility ok")
    }

    static func verifyContents() {
        let type = typography(14)
        let update = MarkdownPieces().make("Progress", citations: [], commentary: true, streaming: false, answeredAt: 1, type: type)
        guard let first = update.first, case .native(let segment) = first.shown,
              let color = segment.text?.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor,
              color == MarkdownNative.color(.helixConversation) else { fail("Progress text differs from the conversation color.") }
        let source = "A [link](https://example.org/a) and `Sources/App.swift` here.\nSecond line.\n\n1. One\n2. Two\n\n```swift\nlet a = 1\n```"
        let view = hosted(source, type, 650)
        let found = texts(view.host)
        var links: [String] = []
        for text in found {
            let storage = text.textStorage!
            storage.enumerateAttribute(.link, in: NSRange(location: 0, length: storage.length)) { value, _, _ in
                if let url = value as? URL { links.append(url.absoluteString) }
            }
            guard text.textLayoutManager != nil else { fail("A view fell back to TextKit 1.") }
        }
        let parsed = HelixMarkdown.parse(source).flatMap { $0.content.runs.compactMap { $0.link?.absoluteString } }
        guard links == parsed, links.count >= 1 else { fail("Links differ: \(links) and \(parsed)") }
        guard found.first?.copyText == "A link and Sources/App.swift here.\nSecond line.\n1. One\n2. Two" else {
            fail("Copied text differs: \(found.first?.copyText.debugDescription ?? "none")")
        }
        guard let prose = found.first?.textStorage,
              let offset = prose.string.range(of: "Sources/App.swift")?.lowerBound.utf16Offset(in: prose.string),
              let fill = prose.attribute(.backgroundColor, at: offset, effectiveRange: nil) as? NSColor,
              fill == MarkdownNative.color(.helixTint) else { fail("Inline code used the wrong background.") }
        guard found.last?.string == "let a = 1" else { fail("Code differs.") }
        let recipe = "\t@echo \"Привет\"\n\t$(MAKE)\tcheck"
        let block = MarkdownCodeView(frame: .zero)
        block.show(MarkdownCode("all:\n" + recipe, language: "makefile", type: type, highlighted: true), gap: 0, lead: 0)
        block.text.setSelectedRange(NSRange(location: 5, length: recipe.utf16.count))
        guard block.text.copyText == recipe else { fail("Copying a selected Makefile recipe changed its tabs.") }

        // Growing text ends as if it had been laid out at once, and keeps a selection.
        let type16 = typography(16)
        let whole = samples.first { $0.0 == "document" }!.1
        let grown = hosted(String(whole.prefix(60)), type16, 650, streaming: true)
        guard let first = texts(grown.host).first else { fail("No native text.") }
        first.setSelectedRange(NSRange(location: 2, length: 7))
        for end in stride(from: 80, through: whole.count + 19, by: 20) {
            grown.host.rootView = answer(String(whole.prefix(end)), type16, 650, native: true, streaming: true)
            settle(grown.host)
        }
        grown.host.rootView = answer(whole, type16, 650, native: true)
        settle(grown.host)
        guard texts(grown.host).first === first, first.selectedRange() == NSRange(location: 2, length: 7) else {
            fail("The selection was lost while the answer grew: \(first.selectedRange()).")
        }
        let fresh = hosted(whole, type16, 650)
        guard abs(grown.host.fittingSize.height - fresh.host.fittingSize.height) < 0.5 else {
            fail("A grown answer is \(grown.host.fittingSize.height) pt tall, a fresh one \(fresh.host.fittingSize.height).")
        }
        // Another window width wraps elsewhere, also in views that already exist.
        let resized = hosted(whole, type16, 650)
        for width in [334, 688, 420] as [CGFloat] {
            resized.host.rootView = answer(whole, type16, width, native: true)
            resized.window.setContentSize(NSSize(width: width, height: resized.host.frame.height))
            settle(resized.host)
            RunLoop.current.run(until: .now)
            settle(resized.host)
            let expected = height(whole, type16, width, native: true)
            let views = texts(resized.host)
            guard abs(resized.host.fittingSize.height - expected) < 0.5,
                  views.allSatisfy({ $0.frame.height + 0.5 >= $0.height(width: $0.frame.width) }) else {
                fail("After a resize to \(width) the answer is \(resized.host.fittingSize.height) pt tall, not \(expected): \(views.map { ($0.frame.width, $0.frame.height, $0.height(width: $0.frame.width)) }) host \(resized.host.frame.size)")
            }
        }
        print("native markdown: links, copied text, growth, resize and selection ok")
    }

    // MARK: Geometry

    private final class Lines: @unchecked Sendable { var widths: [CGFloat] = [] }

    @available(macOS 15.0, *)
    private struct Record: TextRenderer {
        let lines: Lines
        func draw(layout: Text.Layout, in context: inout GraphicsContext) {
            lines.widths = layout.map { $0.typographicBounds.width }
        }
    }

    /// The line widths SwiftUI gives one block, drawn as `MarkdownSection` does.
    static func lineWidths(_ block: MarkdownBlock, _ type: HelixTypography, _ width: CGFloat) -> [CGFloat]? {
        guard #available(macOS 15.0, *), block.nesting.listDepth == 0, block.nesting.quoteIDs.isEmpty else { return nil }
        var size = type.size
        var heading = false
        if case .heading(let level) = block.kind { heading = true; size += [6, 4, 2, 1, 0, 0][min(5, max(0, level - 1))] }
        else if case .paragraph = block.kind {} else { return nil }
        let lines = Lines()
        let text = Text(type.styled(block.content, at: size))
            .font(heading ? type.heading(size) : type.body).lineSpacing(heading ? 3 : type.leading)
            .textRenderer(Record(lines: lines))
            .fixedSize(horizontal: false, vertical: true)
            .frame(width: width, alignment: .leading)
        let renderer = ImageRenderer(content: text)
        _ = renderer.cgImage
        return lines.widths
    }

    static func verifyGeometry(verbose: Bool) {
        var total = 0, exact = 0, near = 0
        var worst: [String: (CGFloat, String)] = [:]
        var blocks = 0, sameBreaks = 0, broken: [String: Int] = [:], widest: CGFloat = 0
        for style in HelixStyle.all {
            let sizes = style.id == "instrument" ? Array(HelixTypography.sizes) : [13, 14, 18, 22]
            for size in sizes {
                let type = typography(size, style)
                for width in widths {
                    for (name, source) in samples {
                        let a = height(source, type, width, native: false)
                        let b = height(source, type, width, native: true)
                        let delta = b - a
                        total += 1
                        if abs(delta) <= 0.5 { exact += 1 }
                        if abs(delta) <= 2 { near += 1 }
                        if abs(delta) > abs(worst[name]?.0 ?? 0) { worst[name] = (delta, "\(style.id) \(size) pt \(Int(width)): \(a) swiftui, \(b) native") }
                        if verbose && style.id == "instrument" && size == 14 && width == 650 { print("  \(name): swiftui \(a) native \(b)") }
                        let parsed = HelixMarkdown.parse(source)
                        if parsed.count == 1, MarkdownNative.draws(parsed[0], type: type), let expected = lineWidths(parsed[0], type, width),
                           let text = texts(hosted(source, type, width).host).first {
                            let got = text.lines(at: width).map(\.width)
                            blocks += 1
                            // A trailing space belongs to the line in one and not the other.
                            let off = zip(expected, got).map { abs($0 - $1) }.max() ?? 0
                            if expected.count == got.count && off < type.size * 0.45 {
                                sameBreaks += 1
                                widest = max(widest, off)
                            } else {
                                broken[name, default: 0] += 1
                                if verbose && broken[name] == 1 { print("  break \(name) \(style.id) \(size) \(Int(width)): \(expected.map { Int($0) }) \(got.map { Int($0) })") }
                            }
                        }
                    }
                }
            }
        }
        print("heights: \(total) cases, \(exact) within 0.5 pt, \(near) within 2 pt")
        for (name, value) in worst.sorted(by: { abs($0.value.0) > abs($1.value.0) }) where abs(value.0) > 0.5 {
            print(String(format: "  %@ %+.1f pt (%@)", name, value.0, value.1))
        }
        print("line breaks of single blocks: \(sameBreaks)/\(blocks) same, widest line differs by \(String(format: "%.2f", widest)) pt; different: \(broken)")
        guard near == total, sameBreaks == blocks else { fail("The native text no longer matches SwiftUI.") }
    }

    /// The first and last painted rows, so that text does not sit higher or lower.
    static func ink(_ source: String, _ type: HelixTypography, native: Bool) -> (top: Int, bottom: Int)? {
        let view = hosted(source, type, 650, native: native)
        RunLoop.current.run(until: .now)
        let bitmap = draw(view.host, view.host.bounds)
        var top: Int?, bottom = 0
        for y in 0..<bitmap.pixelsHigh {
            for x in 0..<bitmap.pixelsWide where (bitmap.colorAt(x: x, y: y)?.alphaComponent ?? 0) > 0.3 {
                if top == nil { top = y }
                bottom = y
                break
            }
        }
        let scale = CGFloat(bitmap.pixelsHigh) / view.host.bounds.height
        return top.map { (Int(CGFloat($0) / scale), Int(CGFloat(bottom) / scale)) }
    }

    static func verifyBaselines() {
        var off: [String] = []
        for style in HelixStyle.all {
            for size in [13, 14, 18] {
                let type = typography(size, style)
                for name in ["latin", "cyrillic", "h1", "h2", "h3", "document"] {
                    let source = samples.first { $0.0 == name }!.1
                    guard let a = ink(source, type, native: false), let b = ink(source, type, native: true) else { continue }
                    if abs(a.top - b.top) > 1 || abs(a.bottom - b.bottom) > 1 {
                        off.append("\(style.id) \(size) \(name): \(a) swiftui, \(b) native")
                    }
                }
            }
        }
        off.forEach { print("  " + $0) }
        guard off.isEmpty else { fail("Native text sits elsewhere in \(off.count) cases.") }
        print("baselines: ok")
    }

    // MARK: Cost

    private typealias Counts = @convention(c) (Int32, UnsafeMutableRawPointer, Int) -> Int32
    private static let selfcounts = unsafeBitCast(dlsym(UnsafeMutableRawPointer(bitPattern: -2), "thread_selfcounts")!, to: Counts.self)

    static func instructions() -> UInt64 {
        var values: (UInt64, UInt64) = (0, 0)
        _ = withUnsafeMutableBytes(of: &values) { selfcounts(1, $0.baseAddress!, $0.count) }
        return values.0
    }

    static func cost(_ work: () -> Void) -> (mi: Double, ms: Double) {
        let start = instructions(), began = DispatchTime.now().uptimeNanoseconds
        autoreleasepool { work() }
        return (Double(instructions() &- start) / 1e6, Double(DispatchTime.now().uptimeNanoseconds - began) / 1e6)
    }

    static func median(_ values: [(mi: Double, ms: Double)]) -> String {
        let mi = values.map(\.mi).sorted(), ms = values.map(\.ms).sorted()
        return String(format: "%8.2f M instr %7.2f ms (%.2f..%.2f)", mi[mi.count / 2], ms[ms.count / 2], ms[0], ms[ms.count - 1])
    }

    private static func window(_ view: NSView, _ size: NSSize, _ appearance: NSAppearance.Name = .aqua) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: appearance)
        window.contentView = view
        return window
    }

    private static func draw(_ view: NSView, _ rect: NSRect) -> NSBitmapImageRep {
        let bitmap = view.bitmapImageRepForCachingDisplay(in: rect)!
        view.cacheDisplay(in: rect, to: bitmap)
        return bitmap
    }

    static func bench() {
        let type = typography(14)
        let prose = samples.first { $0.0 == "document" }!.1, fence = samples.first { $0.0 == "fence" }!.1
        var source = ""
        var round = 0
        while MarkdownNative.ranges(HelixMarkdown.parse(source), type: type).count < 30 {
            round += 1
            source += (round % 3 == 0 ? fence : prose.replacingOccurrences(of: "Section 3", with: "Section \(round)")) + "\n\n"
        }
        source += "The last paragraph begins here"
        let words = (0..<100).map { $0 % 2 == 0 ? " слово\($0)" : " word\($0)" }
        let width: CGFloat = 688
        _ = hosted(prose, type, width)
        _ = hosted(prose, type, width, native: false)
        let blocks = HelixMarkdown.parse(source)
        print("\(MarkdownNative.ranges(blocks, type: type).count) segments, \(blocks.count) blocks, \(source.utf8.count) bytes")
        for native in [false, true] {
            let name = native ? "native " : "SwiftUI"
            var create: [(mi: Double, ms: Double)] = []
            for _ in 0..<7 { create.append(cost { _ = hosted(source, type, width, native: native) }) }
            print("\(name) create + layout    \(median(create))")
            let view = hosted(source, type, width, native: native, streaming: true)
            var updates: [(mi: Double, ms: Double)] = []
            var grown = source
            for word in words {
                grown += word
                updates.append(cost {
                    view.host.rootView = answer(grown, type, width, native: native, streaming: true)
                    settle(view.host)
                    RunLoop.current.run(until: .now)
                })
            }
            print("\(name) append (100)       \(median(updates))")
        }
    }

    // MARK: Pictures

    static func pictures(_ directory: URL) {
        let width: CGFloat = 688
        let names = ["document", "bullets", "fence", "tags", "cyrillic", "emoji", "code", "breaks", "quote"]
        let source = names.map { name in samples.first { $0.0 == name }!.1 }.joined(separator: "\n\n")
        for (label, appearance, style) in [("light", NSAppearance.Name.aqua, HelixStyle.instrument), ("dark", .darkAqua, .instrument),
                                           ("themed", .darkAqua, HelixStyle.all[2])] {
            let type = typography(14, style)
            NSApp.appearance = NSAppearance(named: appearance)
            let canvas = HelixStyle.current.colors.canvas
            let left = hosted(source, type, width, native: false), right = hosted(source, type, width)
            let height = ceil(max(left.host.fittingSize.height, right.host.fittingSize.height))
            var images: [NSBitmapImageRep] = []
            for view in [left, right] {
                view.window.appearance = NSAppearance(named: appearance)
                view.host.rootView = AnyView(answer(source, type, width, native: view.host === right.host)
                    .frame(width: width, height: height, alignment: .topLeading).background(canvas))
                view.window.setContentSize(NSSize(width: width, height: height))
                RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.5))
                view.host.layoutSubtreeIfNeeded()
                images.append(draw(view.host, view.host.bounds))
            }
            let a = images[0], b = images[1]
            let joined = NSImage(size: NSSize(width: width * 2 + 24, height: height), flipped: false) { _ in
                NSColor.systemRed.setFill()
                NSRect(x: width, y: 0, width: 24, height: height).fill()
                a.draw(in: NSRect(x: 0, y: 0, width: width, height: height))
                b.draw(in: NSRect(x: width + 24, y: 0, width: width, height: height))
                return true
            }
            let data = NSBitmapImageRep(data: joined.tiffRepresentation!)!.representation(using: .png, properties: [:])!
            try! data.write(to: directory.appendingPathComponent("native-\(label).png"))
            print("pictures: \(label) \(Int(height)) pt")
        }
    }
}
