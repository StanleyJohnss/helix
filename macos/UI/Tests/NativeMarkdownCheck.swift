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
        verifyContents()
        verifyGeometry(verbose: arguments.contains("--verbose"))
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

    static func swiftUI(_ source: String, _ type: HelixTypography, _ width: CGFloat) -> CGFloat {
        let view = HelixMarkdown(text: source, citations: [], showsCopyButton: false).environment(\.helixType, type)
        let host = NSHostingController(rootView: view.frame(width: width))
        return host.sizeThatFits(in: CGSize(width: width, height: 100_000)).height
    }

    static func native(_ source: String, _ type: HelixTypography, _ width: CGFloat) -> MarkdownNativeView {
        let view = MarkdownNativeView()
        view.show(MarkdownNative.segments(HelixMarkdown.parse(source), type: type), type: type)
        view.fit(width: width)
        return view
    }

    static func views<T: NSView>(_ view: NSView, _: T.Type) -> [T] {
        (view as? T).map { [$0] } ?? view.subviews.flatMap { views($0, T.self) }
    }

    static func verifyContents() {
        let type = typography(14)
        let source = "A [link](https://example.org/a) and `Sources/App.swift` here.\nSecond line.\n\n1. One\n2. Two\n\n```swift\nlet a = 1\n```"
        let view = native(source, type, 650)
        let texts = views(view, MarkdownTextView.self)
        var links: [String] = []
        for text in texts {
            let storage = text.textStorage!
            storage.enumerateAttribute(.link, in: NSRange(location: 0, length: storage.length)) { value, _, _ in
                if let url = value as? URL { links.append(url.absoluteString) }
            }
            guard text.textLayoutManager != nil else { fail("A view fell back to TextKit 1.") }
        }
        let parsed = HelixMarkdown.parse(source).flatMap { $0.content.runs.compactMap { $0.link?.absoluteString } }
        guard links == parsed, links.count >= 1 else { fail("Links differ: \(links) and \(parsed)") }
        guard texts.first?.copyText == "A link and Sources/App.swift here.\nSecond line.\n\t1.\tOne\n\t2.\tTwo" else {
            fail("Copied text differs: \(texts.first?.copyText.debugDescription ?? "none")")
        }
        guard texts.last?.string == "let a = 1" else { fail("Code differs.") }
        // Growing text ends as if it had been laid out at once.
        let type16 = typography(16)
        let whole = samples.first { $0.0 == "document" }!.1
        let grown = MarkdownNativeView()
        for end in stride(from: 20, through: whole.count + 19, by: 20).map({ $0 }) {
            grown.show(MarkdownNative.segments(HelixMarkdown.parse(String(whole.prefix(end)), streaming: true), type: type16), type: type16)
            grown.fit(width: 650)
        }
        grown.show(MarkdownNative.segments(HelixMarkdown.parse(whole), type: type16), type: type16)
        let fresh = native(whole, type16, 650)
        guard abs(grown.fit(width: 650) - fresh.frame.height) < 0.5 else {
            fail("A grown answer is \(grown.frame.height) pt tall, a fresh one \(fresh.frame.height).")
        }
        print("native markdown: links, copied text and growth ok")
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
                        let a = swiftUI(source, type, width)
                        let view = native(source, type, width)
                        let b = view.frame.height
                        let delta = b - a
                        total += 1
                        if abs(delta) <= 0.5 { exact += 1 }
                        if abs(delta) <= 2 { near += 1 }
                        if abs(delta) > abs(worst[name]?.0 ?? 0) { worst[name] = (delta, "\(style.id) \(size) pt \(Int(width)): \(a) swiftui, \(b) native") }
                        if verbose && style.id == "instrument" && size == 14 && width == 650 { print("  \(name): swiftui \(a) native \(b)") }
                        for (segment, text) in zip(MarkdownNative.segments(HelixMarkdown.parse(source), type: type).filter { if case .text = $0.content { true } else { false } },
                                                   views(view, MarkdownTextView.self)) where segment.blocks.count == 1 {
                            let block = HelixMarkdown.parse(source)[segment.blocks.lowerBound]
                            guard let expected = lineWidths(block, type, width) else { continue }
                            let got = text.lines.map(\.width)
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
        var count = 0
        var round = 0
        while count < 30 {
            round += 1
            source += (round % 3 == 0 ? fence : prose.replacingOccurrences(of: "Section 3", with: "Section \(round)")) + "\n\n"
            count = MarkdownNative.segments(HelixMarkdown.parse(source), type: type).count
        }
        let tail = "The last paragraph begins here"
        source += fence + "\n\n" + tail
        let words = (0..<100).map { $0 % 2 == 0 ? " слово\($0)" : " word\($0)" }
        let width: CGFloat = 688, viewport = NSSize(width: 688, height: 800)
        var blocks: [MarkdownBlock] = [], segments: [MarkdownSegment] = []
        // Warm the fonts and the text system first.
        _ = native(source, type, width)
        _ = swiftUI(prose, type, width)
        var parse: [(mi: Double, ms: Double)] = [], convert = parse, create = parse, draws = parse, firstScreen = parse
        for _ in 0..<7 {
            parse.append(cost { blocks = HelixMarkdown.parse(source) })
            convert.append(cost { segments = MarkdownNative.segments(blocks, type: type) })
            let view = MarkdownNativeView()
            create.append(cost { view.show(segments, type: type); view.fit(width: width) })
            _ = window(view, viewport)
            draws.append(cost { _ = draw(view, NSRect(x: 0, y: max(0, view.frame.height - 800), width: width, height: 800)) })
            // Only the segments of the last 1,200 pt, as a virtualised list would.
            var height: CGFloat = 0, from = segments.count
            while from > 0, height < 1200 {
                from -= 1
                height += (view.subviews[from].frame.height) + segments[from].gap
            }
            let last = MarkdownNativeView()
            firstScreen.append(cost { last.show(Array(segments[from...]), type: type); last.fit(width: width) })
        }
        let view = native(source, type, width)
        print("\(segments.count) segments, \(blocks.count) blocks, \(source.utf8.count) bytes, \(Int(view.frame.height)) pt")
        print("parse                      \(median(parse))")
        print("native convert             \(median(convert))")
        print("native create + layout     \(median(create))")
        print("native 1,200 pt from end   \(median(firstScreen))")
        print("native draw 800 pt         \(median(draws))")

        guard let text = view.subviews.last as? MarkdownTextView else { fail("No last text segment.") }
        _ = window(view, viewport)
        var appends: [(mi: Double, ms: Double)] = [], painted = appends
        var grown = tail
        let last = segments.last!.blocks
        for word in words {
            grown += word
            // Only the last segment: its blocks are what a stream parses again.
            let pieces = HelixMarkdown.parse(grown, streaming: true)
            appends.append(cost {
                let next = MarkdownNative.segments(Array(blocks[last.lowerBound..<blocks.count - 1]) + pieces, type: type)
                guard case .text(let value) = next.last!.content else { return }
                text.show(value)
                text.fit(width: width)
            })
            painted.append(cost { _ = draw(text, text.bounds) })
        }
        print("native append (100)        \(median(appends))")
        print("native redraw of segment   \(median(painted))")

        let style = { (value: String) in
            AnyView(HelixMarkdown(text: value, citations: [], streaming: true, showsCopyButton: false)
                .environment(\.helixType, type).frame(width: width, alignment: .leading))
        }
        var hosted: [(mi: Double, ms: Double)] = []
        var host = NSHostingView(rootView: style(""))
        var keep: NSWindow?
        for _ in 0..<7 {
            hosted.append(cost {
                host = NSHostingView(rootView: style(source))
                host.frame = NSRect(origin: .zero, size: host.fittingSize)
                keep = window(host, host.frame.size)
                host.layoutSubtreeIfNeeded()
            })
        }
        print("SwiftUI create + layout    \(median(hosted))")
        var updates: [(mi: Double, ms: Double)] = []
        grown = source
        for word in words {
            grown += word
            updates.append(cost {
                host.rootView = style(grown)
                host.layoutSubtreeIfNeeded()
                RunLoop.current.run(until: .now)
            })
        }
        print("SwiftUI append (100)       \(median(updates))")
        _ = keep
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
            let height = ceil(max(swiftUI(source, type, width), native(source, type, width).frame.height))
            let host = NSHostingView(rootView: HelixMarkdown(text: source, citations: [], showsCopyButton: false)
                .environment(\.helixType, type).tint(.helixMint).frame(width: width, height: height, alignment: .topLeading)
                .background(canvas))
            host.frame = NSRect(x: 0, y: 0, width: width, height: height)
            let first = window(host, host.frame.size, appearance)
            let view = native(source, type, width)
            let back = Backdrop(frame: NSRect(x: 0, y: 0, width: width, height: height))
            back.color = NSColor(canvas)
            back.addSubview(view)
            let second = window(back, back.frame.size, appearance)
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.5))
            host.layoutSubtreeIfNeeded()
            let a = draw(host, host.bounds), b = draw(back, back.bounds)
            let joined = NSImage(size: NSSize(width: width * 2 + 24, height: height), flipped: false) { _ in
                NSColor.systemRed.setFill()
                NSRect(x: width, y: 0, width: 24, height: height).fill()
                a.draw(in: NSRect(x: 0, y: 0, width: width, height: height))
                b.draw(in: NSRect(x: width + 24, y: 0, width: width, height: height))
                return true
            }
            let data = NSBitmapImageRep(data: joined.tiffRepresentation!)!.representation(using: .png, properties: [:])!
            try! data.write(to: directory.appendingPathComponent("native-\(label).png"))
            _ = (first, second)
            print("pictures: \(label) \(Int(height)) pt")
        }
    }

    private final class Backdrop: NSView {
        var color = NSColor.white
        override var isFlipped: Bool { true }
        override func draw(_ dirtyRect: NSRect) { color.setFill(); dirtyRect.fill() }
    }
}
