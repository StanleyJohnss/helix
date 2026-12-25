import AppKit
import SwiftUI

/// Seeded fuzzing of what a reply goes through before it is drawn. Run it with
/// `fuzz-markdown.sh`; a crash or a case over the time limit names its seed.
private struct Rng {
    var state: UInt64

    mutating func below(_ n: Int) -> Int {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return Int((z ^ (z >> 31)) % UInt64(max(n, 1)))
    }

    mutating func pick(_ list: [String]) -> String { list[below(list.count)] }
}

private let markdown = [
    "# ", "## ", "> ", ">> ", "- ", "* ", "1. ", "999999999. ", "  ", "    ", "\n", "\n", "\n\n", " ", "\t", "|", "| --- |", ":-:", "---", "===",
    "```", "~~~", "```mermaid\n", "```swift\n", "```sql\n", "`", "``", "**", "*", "_", "__", "~~", "[", "]", "(", ")", "![", "](", "]:",
    "https://example.invalid/a", "helix-doc:///tmp/a.md#page=2", "file:///tmp/a%00b", "/tmp/a/b.swift:12-9", "~/x/y.z", "<br>", "<sub>",
    "</sup>", "<kbd>", "<!--", "-->", "<", ">", "&amp;", "&#x110000;", "\\", "\\\\", "$", "$$", "\\(", "\\)", "\\[", "\\]", "[!NOTE]",
    "[!caution]", "[ ] ", "[x] ", "[^1]", "word", "слово", "漢字", "👨‍👩‍👧", "\u{301}", "\r\n", "\r", "\0", "\u{FEFF}", "\u{202E}", "\u{2028}",
    "\u{F0000}", "\u{F0001}", "a", " and ", ". ", "5", ":", ";", "{", "}", "^", "&", "#", "%", "!", "\"", "'", "=",
]
private let math = [
    "\\frac", "\\sqrt", "\\left", "\\right", "\\begin{", "\\end{", "matrix}", "pmatrix}", "cases}", "array}", "aligned}", "\\\\", "&", "^", "_",
    "{", "}", "[", "]", "(", ")", "|", ".", "'", "\\sum", "\\lim", "\\text{", "\\mathbb{", "\\operatorname*", "\\overset", "\\big",
    "\\tag{", "\\color{", "\\binom", "\\hat", "\\", " ", "x", "1.5", "-", "=", "<", "*", ",", "\n", "é", "\u{301}", "\0",
]
private let diagrams = [
    "graph TD", "flowchart LR", "graph BT;", "stateDiagram-v2", "stateDiagram", "sequenceDiagram", "pie title T", "pie", "xychart-beta",
    "\n", "\n", "\n", " ", ";", "A", "B", "C1", "[*]", "-->", "---", "==>", "-.->", "<-->", "--o ", "--x ", "-- text --", "|label|", "&", ":",
    ":::big", "((", "))", "([", "])", "[", "]", "(", ")", "{", "}", "{{", "}}", ">", "[/", "\\]", "\"", "<br/>", "subgraph", "end", "state ",
    " as ", "as x", "direction LR", "note ", "note over ", "participant ", "actor ", "create ", "->>", "-->>", "-)", "loop", "alt",
    "else", "activate", "title ", "x-axis [a, b]", "y-axis \"v\" 0 --> 1", "bar [1, 2]", "line [", "1e999", "nan", "-1", "0", "7.5", "%%",
    "---", ",", "ü", "漢",
]
private let languages = ["swift", "python", "sh", "json", "sql", "html", "css", "ruby", "php", "dockerfile", "diff", "text", ""]

private func build(_ rng: inout Rng, _ words: [String], _ most: Int) -> String {
    var text = ""
    for _ in 0..<rng.below(most) {
        // Long runs of one thing find nesting limits and slow patterns.
        let piece = rng.pick(words)
        if rng.below(300) == 0 { text += String(repeating: piece, count: rng.below(1500)) } else { text += piece }
    }
    return text
}

@main @MainActor private struct MarkdownFuzz {
    static var slowest: [String: (Double, UInt64)] = [:]

    static let trace = ProcessInfo.processInfo.environment["HELIX_FUZZ_TRACE"] != nil

    static func timed(_ name: String, _ seed: UInt64, _ input: @autoclosure () -> String = "", _ work: () -> Void) {
        if trace { print("\(seed) \(name) \(input().prefix(600).debugDescription)"); fflush(stdout) }
        let began = DispatchTime.now().uptimeNanoseconds
        work()
        let ms = Double(DispatchTime.now().uptimeNanoseconds - began) / 1e6
        if ms > slowest[name]?.0 ?? 0 { slowest[name] = (ms, seed) }
    }

    static func diagram(_ source: String, _ seed: UInt64) {
        var parsed: MarkdownDiagram?
        timed("diagram", seed, source) { parsed = MarkdownDiagram.parse(source) }
        if case .flow(let flow) = parsed {
            timed("layout", seed) {
                _ = FlowLayout(flow, sideways: flow.sideways,
                               measure: { CGSize(width: 8 * min($0.label.count, 40) + 20, height: 30) },
                               label: { CGSize(width: 7 * min($0.count, 40), height: 14) })
            }
        }
    }

    static func reply(_ rng: inout Rng, _ seed: UInt64) {
        var text = build(&rng, markdown, 120)
        if rng.below(4) == 0 { text += "\n\n```mermaid\n" + build(&rng, diagrams, 80) + "\n```\n" }
        if rng.below(4) == 0 { text += "\n$$" + build(&rng, math, 60) + "$$\n" }
        // Long enough for the streaming memo to keep a stable prefix.
        if rng.below(100) == 0 { text = String(repeating: text + "\n\nparagraph\n\n", count: 2 + rng.below(30)) }
        var sources: [MarkdownSource] = []
        let length = text.unicodeScalars.count
        for index in 0..<(rng.below(3) == 0 ? rng.below(4) : 0) {
            let offsets = [-1, 0, 1, rng.below(400), length, .max, .min]
            let item: HelixObject = ["url": "https://example.invalid/\(index)", "title": "t",
                                     "start_index": NSNumber(value: offsets[rng.below(7)]),
                                     "end_index": NSNumber(value: offsets[rng.below(7)])]
            if let source = MarkdownSource((index, item)) { sources.append(source) }
        }
        if trace { try? text.write(toFile: CommandLine.arguments[1] + ".md", atomically: false, encoding: .utf8) }
        let streaming = rng.below(3) == 0
        var blocks: [MarkdownBlock] = []
        timed("parse", seed, text) { blocks = HelixMarkdown.parse(text, sources: sources, streaming: streaming) }
        if rng.below(3) == 0 {
            // A reply that arrives in pieces, cut between any two scalars.
            let stream = MarkdownStream(), flow = MarkdownFlow()
            var shown = String.UnicodeScalarView(), rest = text.unicodeScalars[...]
            var time = Date(timeIntervalSince1970: 0)
            let step = 1 + text.unicodeScalars.count / (2 + rng.below(20))
            timed("stream", seed) {
                while !rest.isEmpty {
                    let count = 1 + rng.below(step * 2)
                    shown.append(contentsOf: rest.prefix(count))
                    rest = rest.dropFirst(count)
                    time += Double(rng.below(40)) / 100
                    let blocks = stream.blocks(String(shown), sources: sources, streaming: true)
                    for (index, fades) in flow.update(blocks, streaming: !rest.isEmpty, now: time) {
                        precondition(fades.reduce(0) { $0 + $1.count } <= blocks[index].content.characters.count,
                                     "more fading characters than the block has, seed \(seed)")
                    }
                }
            }
        }
        for block in blocks {
            if case .code(let language) = block.kind {
                if language == "mermaid" { diagram(block.text, seed) }
                timed("highlight", seed, language + ": " + block.text) { _ = MarkdownSyntax.highlight(block.text, language: language) }
            }
            if case .formula(let source) = block.kind { timed("math", seed, source) { _ = MarkdownMath.parse(source).inline() } }
            for run in block.content.runs {
                if let url = run.link, let address = HelixDocumentAddress(url: url) {
                    _ = address.url
                    _ = HelixLocation(address.location).label
                }
            }
        }
    }

    static func run(_ seed: UInt64) {
        var rng = Rng(state: seed)
        switch rng.below(10) {
        case 0: diagram(build(&rng, diagrams, 150), seed)
        case 1: diagram(rng.pick(["graph TD\n", "stateDiagram\n", "sequenceDiagram\n", "xychart\n", "pie\n"]) + build(&rng, diagrams, 100), seed)
        case 2: let source = build(&rng, math, 150); timed("math", seed, source) { _ = MarkdownMath.parse(source).inline() }
        case 3:
            var source = build(&rng, markdown + diagrams + math, 100)
            // One long line of one kind of character, as logs and minified files have.
            if rng.below(20) == 0 { source = String(repeating: rng.pick(["a", "a.", " ", "\"", "\\", "-", "/*", "<", "word ", "@"]), count: 20_000) + source }
            let language = rng.pick(languages)
            timed("highlight", seed, language + ": " + source) { _ = MarkdownSyntax.highlight(source, language: language) }
        case 4:
            let source = rng.pick(["graph TD\nA-- x", "graph TD\nA", "xychart\nbar [1]\ny-axis ", "sequenceDiagram\nA->>B: "])
                + String(repeating: rng.pick([" ", "-", "=", "|", "[", "(", "\"", ";", "& A ", "x"]), count: rng.below(32_000)) + rng.pick(["", "y", "-->B"])
            diagram(source, seed)
        default: reply(&rng, seed)
        }
    }

    static func main() {
        let environment = ProcessInfo.processInfo.environment
        let start = environment["HELIX_FUZZ_START"].flatMap(UInt64.init) ?? 0
        let count = environment["HELIX_FUZZ_SEEDS"].flatMap(UInt64.init) ?? 20_000
        let progress = CommandLine.arguments[1]
        let file = open(progress, O_CREAT | O_WRONLY | O_TRUNC, 0o600)
        let began = Date()
        let lock = NSLock()
        nonisolated(unsafe) var current: (UInt64, Date) = (start, Date())
        Thread.detachNewThread {
            while true {
                Thread.sleep(forTimeInterval: 1)
                let (seed, since) = lock.withLock { current }
                if Date().timeIntervalSince(since) > 20 {
                    print("markdown: seed \(seed) still runs after 20 s")
                    fflush(stdout)
                    _exit(3)
                }
            }
        }
        for seed in start..<(start + count) {
            lock.withLock { current = (seed, Date()) }
            var bytes = Array("\(seed)\n".utf8)
            _ = pwrite(file, &bytes, bytes.count, 0)
            autoreleasepool { run(seed) }
        }
        let worst = slowest.sorted { $0.key < $1.key }
            .map { "\($0.key) \(String(format: "%.0f", $0.value.0)) ms (seed \($0.value.1))" }.joined(separator: ", ")
        print("markdown: \(count) seeds from \(start) in \(Int(Date().timeIntervalSince(began))) s; slowest: \(worst)")
    }
}
