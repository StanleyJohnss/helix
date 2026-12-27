import Foundation
import SwiftUI

struct MarkdownSource: Equatable {
    let number: Int
    let url: URL
    var start: Int
    var end: Int

    init?(_ item: (offset: Int, element: HelixObject)) {
        guard let url = HelixFormat.webURL(item.element.string("url")) else { return nil }
        self.url = url
        number = item.offset + 1
        start = Int(item.element.number("start_index"))
        end = Int(item.element.number("end_index"))
    }
}

/// ChatGPT can send the same citation both as an internal reference in
/// prose and as a URL annotation. Only the annotation contains a usable link.
enum MarkdownCitations {
    private static let marker = try! NSRegularExpression(
        pattern: #"\uE200cite(?:\uE202turn[0-9]+[A-Za-z]+[0-9]+)+\uE201"#)
    private static let pending = try! NSRegularExpression(
        pattern: #"\uE200(?:c|ci|cit|cite(?:\uE202[A-Za-z0-9]*)*)?\z"#)

    static func clean(_ text: String, sources: [MarkdownSource] = [], streaming: Bool = false)
        -> (text: String, sources: [MarkdownSource]) {
        guard text.unicodeScalars.contains("\u{E200}") else { return (text, sources) }
        let whole = NSRange(text.startIndex..., in: text)
        var matches = marker.matches(in: text, range: whole)
        if streaming, let tail = pending.firstMatch(in: text, range: whole) { matches.append(tail) }
        guard !matches.isEmpty else { return (text, sources) }

        let code = codeRanges(in: text)
        var result = "", cursor = text.startIndex
        var cuts: [Range<Int>] = []
        var offset = 0
        for match in matches {
            guard let range = Range(match.range, in: text), !code.contains(where: { $0.overlaps(range) }) else { continue }
            var before = text[cursor..<range.lowerBound]
            let next = text[range.upperBound...].first
            if before.last == " ", next == nil || next?.isWhitespace == true || next?.isPunctuation == true {
                before = before.dropLast()
            }
            result += before
            offset += before.unicodeScalars.count
            let end = offset + text[before.endIndex..<range.upperBound].unicodeScalars.count
            cuts.append(offset..<end)
            offset = end
            cursor = range.upperBound
        }
        result += text[cursor...]
        // Positions in saved annotations count scalars in the original reply.
        func adjusted(_ index: Int) -> Int {
            guard index > 0 else { return index }
            return cuts.reduce(index) { $0 - max(0, min(index, $1.upperBound) - $1.lowerBound) }
        }
        return (result, sources.map { source in
            var link = source
            link.start = adjusted(link.start)
            link.end = adjusted(link.end)
            return link
        })
    }

    private static func codeRanges(in text: String) -> [Range<String.Index>] {
        guard text.contains("`") || text.contains("~~~") || text.contains("    ") || text.contains("\t") else { return [] }
        // Keep examples in code literal, including nested and indented fences.
        let text = text.replacingOccurrences(of: "\0", with: " ")
        let lines = MarkdownLines(text)
        let options = AttributedString.MarkdownParsingOptions(appliesSourcePositionAttributes: true)
        let parsed = try? AttributedString(markdown: text, options: options)
        return parsed?.runs.compactMap { run -> Range<String.Index>? in
            guard let position = run.markdownSourcePosition else { return nil }
            if case .codeBlock = run.presentationIntent?.components.first?.kind { return lines.range(position) }
            return run.inlinePresentationIntent?.contains(.code) == true ? lines.range(position) : nil
        } ?? []
    }
}

/// A response-local memo, never shared across messages. Only reuse text
/// before a complete top-level boundary. A later reference definition can
/// change an earlier link, so it and all source-indexed replies parse whole.
final class MarkdownStream {
    private var previous = ""
    private var stableBytes = 0
    private var stable: [MarkdownBlock] = []

    func blocks(_ source: String, sources: [MarkdownSource], streaming: Bool) -> [MarkdownBlock] {
        let appendable = streaming && sources.isEmpty && !source.contains("]:")
        if !appendable || !source.utf8.starts(with: previous.utf8) {
            previous = ""
            stableBytes = 0
            stable = []
        }
        guard appendable else {
            return HelixMarkdown.parse(source, sources: sources, streaming: streaming)
        }
        previous = source
        let start = source.utf8.index(source.startIndex, offsetBy: stableBytes)
        let tail = String(source[start...])
        guard tail.utf8.count >= 768 else {
            return stable + HelixMarkdown.parse(tail, streaming: true)
        }
        var boundary = (bytes: 0, count: 0)
        let remaining = HelixMarkdown.parse(tail, streaming: true) { boundary = ($0, $1) }
        let result = stable + remaining
        if boundary.bytes > 0 {
            stableBytes += boundary.bytes
            stable.append(contentsOf: remaining.prefix(boundary.count))
        }
        return result
    }
}

/// Foundation understands GFM tables, escaped delimiters, nesting and unfinished
/// code fences. SwiftUI's Text renders inline attributes but ignores block layout.
struct MarkdownBlock: Equatable {
    struct Table: Equatable {
        typealias Alignment = PresentationIntent.TableColumn.Alignment

        let columns: [Alignment]
        // An empty cell produces no attributed run. Keep the original indices.
        var rows: [[Int: AttributedString]] = [[:]]

        mutating func place(_ cell: AttributedString, row: Int, column: Int) {
            while rows.count <= row { rows.append([:]) }
            rows[row][column] = cell
        }
    }

    struct Nesting: Equatable {
        var quoteIDs: [Int] = []
        var listDepth = 0
        var marker: String?
        var orderedListID: Int?
        var markerDigits = 1
        var callout: MarkdownCallout?
        var titled = false
    }

    enum Kind: Equatable {
        case paragraph
        case image(URL)
        case heading(Int)
        case code(String)
        case divider
        case table(Table)
        case formula(String)
    }

    let kind: Kind
    let content: AttributedString
    var nesting: Nesting

    var text: String { String(content.characters) }

    /// Roughly, before anything is laid out.
    var height: CGFloat {
        switch kind {
        case .paragraph: Self.height(text) + 10
        case .image: 240
        case .heading: 52
        case .code: CGFloat(text.utf8.count { $0 == 10 }) * 19 + 80
        case .table(let table): CGFloat(table.rows.count) * 38 + 16
        case .formula: 60
        case .divider: 24
        }
    }

    /// About how tall a text is.
    static func height(_ text: String) -> CGFloat {
        var lines = 0, length = 0
        for byte in text.utf8 {
            if byte == 10 { lines += 1 + length / 96; length = 0 } else { length += 1 }
        }
        return CGFloat(lines + 1 + length / 96) * 21
    }

    func sum(into hasher: inout Hasher) {
        hasher.combine(content)
        hasher.combine(nesting.quoteIDs.count)
        hasher.combine(nesting.listDepth)
        hasher.combine(nesting.marker)
        hasher.combine(nesting.markerDigits)
        hasher.combine(nesting.titled)
        hasher.combine(nesting.callout.map { "\($0)" })
        switch kind {
        case .paragraph, .divider: break
        case .image(let url): hasher.combine(url)
        case .heading(let level): hasher.combine(level)
        case .code(let language): hasher.combine(language)
        case .formula(let source): hasher.combine(source)
        case .table(let table):
            // A trailing colon can realign a streamed column without changing
            // any cell text. Empty rows affect the layout too.
            hasher.combine(table.columns)
            hasher.combine(table.rows)
        }
    }
}

/// The parser gives up on the offsets of a line that continues a list item or
/// a quote without its indent, and its column can then point past the end of
/// the source. Foundation traps when it converts such a position.
struct MarkdownLines {
    private let source: String
    private var starts = [0]

    init(_ source: String) {
        self.source = source
        var offset = 0, previous: UInt8 = 0
        for byte in source.utf8 {
            offset += 1
            if byte == 10 {
                if previous == 13 { starts[starts.count - 1] = offset } else { starts.append(offset) }
            } else if byte == 13 {
                starts.append(offset)
            }
            previous = byte
        }
    }

    func range(_ position: AttributedString.MarkdownSourcePosition) -> Range<String.Index>? {
        guard starts.indices.contains(position.startLine - 1), starts.indices.contains(position.endLine - 1),
              starts[position.startLine - 1] + position.startColumn <= source.utf8.count,
              starts[position.endLine - 1] + position.endColumn <= source.utf8.count else { return nil }
        return Range<String.Index>(position, in: source)
    }
}

extension HelixMarkdown {
    static func parse(_ original: String, sources: [MarkdownSource] = [], streaming: Bool = false,
                      checkpoint: ((_ utf8Offset: Int, _ blockCount: Int) -> Void)? = nil) -> [MarkdownBlock] {
        let (cleaned, sources) = MarkdownCitations.clean(original, sources: sources, streaming: streaming)
        // A checkpoint must point into the original stream, before any removals.
        let checkpoint = cleaned.utf8.count == original.utf8.count ? checkpoint : nil
        // The parser draws a NUL as U+FFFD and then reports source positions
        // past the end, which traps when they are resolved. Replace it first.
        let replaced = cleaned.utf8.contains(0)
        let readable = replaced ? String(String.UnicodeScalarView(
            cleaned.unicodeScalars.map { $0 == "\0" ? "\u{FFFD}" : $0 })) : cleaned
        let (raw, formulas) = MarkdownMath.extract(readable, streaming: streaming)
        var source = raw
        let tasks = source.contains("[ ] ") || source.contains("[x] ") || source.contains("[X] ")
        let options = AttributedString.MarkdownParsingOptions(
            allowsExtendedAttributes: false, interpretedSyntax: .full,
            failurePolicy: .returnPartiallyParsedIfPossible,
            appliesSourcePositionAttributes: !sources.isEmpty || tasks || checkpoint != nil || streaming && (source.last == "`" || source.last == "~")
        )
        guard var parsed = try? AttributedString(markdown: source, options: options) else {
            return [MarkdownBlock(kind: .paragraph, content: AttributedString(cleaned), nesting: .init())]
        }
        if streaming, let preview = MarkdownTail.preview(source, parsed: parsed, options: options) {
            (source, parsed) = preview
        }
        let lines = tasks || checkpoint != nil || !sources.isEmpty ? MarkdownLines(source) : MarkdownLines("")
        var references = MarkdownReferences(source: source, lines: lines, sources: sources, parsed: parsed)
        var result: [MarkdownBlock] = []
        var formula = 0
        var listed = Set<Int>()
        var markerDigits: [Int: Int] = [:]
        var table: (id: Int, nesting: MarkdownBlock.Nesting, data: MarkdownBlock.Table)?
        var boundary: (start: String.Index, count: Int)?

        func finishTable() {
            guard let current = table else { return }
            result.append(MarkdownBlock(kind: .table(current.data), content: AttributedString(), nesting: current.nesting))
            table = nil
        }

        for (intent, range) in parsed.runs[\.presentationIntent] {
            let components = intent?.components ?? []
            var nesting = MarkdownBlock.Nesting()
            var ordinal: Int?
            var column: Int?
            var row = 0
            var tableID: Int?
            var columns: [PresentationIntent.TableColumn] = []
            var kind = MarkdownBlock.Kind.paragraph
            for part in components {
                switch part.kind {
                case .header(let level): kind = .heading(level)
                case .codeBlock(let language): kind = .code(String((language ?? "").prefix(50)))
                case .thematicBreak: kind = .divider
                case .blockQuote: nesting.quoteIDs.append(part.identity)
                case .listItem(let value):
                    nesting.listDepth += 1
                    if listed.insert(part.identity).inserted && nesting.listDepth == 1 { ordinal = value }
                case .orderedList where nesting.listDepth == 1:
                    nesting.orderedListID = part.identity
                    if let ordinal {
                        nesting.marker = "\(ordinal)."
                        markerDigits[part.identity] = max(String(ordinal).count, markerDigits[part.identity] ?? 0)
                    }
                case .unorderedList where ordinal != nil && nesting.listDepth == 1:
                    nesting.marker = "•"
                case .tableCell(let index): column = index
                case .tableRow(let index): row = index
                case .table(let definition):
                    tableID = part.identity
                    columns = definition
                default: break
                }
            }
            if tableID != table?.id { finishTable() }

            // A plain top-level paragraph starting on a fresh line after a
            // blank line cannot still be part of the preceding list or fence.
            if checkpoint != nil, components.count == 1, case .paragraph = kind,
               let position = parsed[range].runs.first?.markdownSourcePosition,
               let raw = lines.range(position),
               source[raw].first?.isLetter == true, source[..<raw.lowerBound].hasSuffix("\n\n") {
                boundary = (raw.lowerBound, result.count)
            }
            var inline = references.consume(range, in: parsed)
            if !formulas.isEmpty, let display = MarkdownMath.insert(formulas, next: &formula, in: &inline), case .paragraph = kind {
                kind = .formula(display)
            }
            if let tableID, let column, columns.indices.contains(column), row >= 0 {
                if table == nil {
                    let definition = MarkdownBlock.Table(columns: columns.map(\.alignment))
                    table = (tableID, nesting, definition)
                }
                inline.imageURL = nil
                table?.data.place(inline, row: row, column: column)
                continue
            }
            // The parser adds a final line break to each code block. Keep all
            // intentional leading, trailing and internal blank lines.
            if case .code = kind, inline.characters.last == "\n" { inline.characters.removeLast() }
            if case .paragraph = kind, nesting.marker == "•", inline.runs.first?.inlinePresentationIntent == nil {
                let prefix = String(inline.characters.prefix(4))
                // Escaped brackets, entities and inline markup can all render as
                // "[x] ". Only a literal task marker can change the list symbol.
                if prefix == "[ ] " || prefix.lowercased() == "[x] ",
                   let position = parsed[range].runs.first?.markdownSourcePosition,
                   let raw = lines.range(position), source[raw].hasPrefix(prefix) {
                    nesting.marker = prefix == "[ ] " ? "☐" : "☑"
                    inline.characters.removeFirst(4)
                }
            }
            // Keep URLs out of attributed text. A preview is a separate hosted
            // block, not an attachment loaded by the system text renderer.
            if case .paragraph = kind, inline.runs.contains(where: { $0.imageURL != nil }) {
                var start = inline.startIndex
                func prose(until end: AttributedString.Index) {
                    var text = AttributedString(inline[start..<end])
                    text.imageURL = nil
                    while text.characters.first?.isWhitespace == true { text.characters.removeFirst() }
                    while text.characters.last?.isWhitespace == true { text.characters.removeLast() }
                    guard !text.characters.isEmpty else { return }
                    result.append(MarkdownBlock(kind: .paragraph, content: text, nesting: nesting))
                    nesting.marker = nil
                }
                for (url, range) in inline.runs[\.imageURL] {
                    guard let url, let local = HelixDocumentAddress.markdown(url) else { continue }
                    prose(until: range.lowerBound)
                    let alt = String(inline[range].characters)
                    let title = alt == "\u{fffc}" ? local.lastPathComponent : alt
                    result.append(MarkdownBlock(kind: .image(local), content: AttributedString(title), nesting: nesting))
                    nesting.marker = nil
                    start = range.upperBound
                }
                prose(until: inline.endIndex)
            } else {
                inline.imageURL = nil
                result.append(MarkdownBlock(kind: kind, content: inline, nesting: nesting))
            }
        }
        finishTable()
        // Resolve just the last safe boundary. Recounting the scalars before
        // every paragraph is quadratic. A formula and its placeholder, like
        // a NUL and its replacement, have the same number of scalars.
        if let checkpoint, let boundary {
            let before = source[..<boundary.start]
            if formulas.isEmpty && !replaced {
                checkpoint(before.utf8.count, boundary.count)
            } else {
                let end = original.unicodeScalars.prefix(before.unicodeScalars.count).endIndex
                checkpoint(original.utf8.distance(from: original.startIndex, to: end), boundary.count)
            }
        }
        MarkdownCallout.mark(&result)
        for i in result.indices {
            if let id = result[i].nesting.orderedListID, let digits = markerDigits[id] {
                result[i].nesting.markerDigits = digits
            }
        }
        return result
    }
}

/// Provider positions count Unicode scalars in the source, before Markdown
/// removes syntax. Resolve them against parser spans so adding a citation can
/// never change a table, break a link, or alter copied code.
private struct MarkdownReferences {
    private struct Mark {
        let end: String.Index
        let number: Int
        let url: URL
    }

    private var placements: [(index: AttributedString.Index, mark: Mark)] = []

    init(source: String, lines: MarkdownLines, sources: [MarkdownSource], parsed: AttributedString) {
        guard !sources.isEmpty else { return }
        let scalars = source.unicodeScalars
        var marks = sources.compactMap { link -> Mark? in
            guard link.start >= 0, link.end > 0, link.end >= link.start,
                  var limit = scalars.index(scalars.startIndex, offsetBy: link.end, limitedBy: scalars.endIndex)
                  else { return nil }
            // Keep the original whitespace between a citation and the next word.
            while limit > scalars.startIndex, scalars[scalars.index(before: limit)].properties.isWhitespace {
                scalars.formIndex(before: &limit)
            }
            return Mark(end: limit, number: link.number, url: link.url)
        }.sorted { ($0.end, $0.number) < ($1.end, $1.number) }

        // A closing ** or ](url) has no visible characters. Walk backwards
        // to put its citation just after the preceding visible span.
        for run in parsed.runs.reversed() {
            if marks.isEmpty { break }
            guard let position = run.markdownSourcePosition,
                  let raw = lines.range(position) else { continue }
            while let mark = marks.last, mark.end > raw.lowerBound {
                marks.removeLast()
                switch run.presentationIntent?.components.first?.kind {
                case .codeBlock, .thematicBreak: continue
                default: break
                }
                var index = run.range.upperBound
                if mark.end < raw.upperBound, source[raw] == String(parsed[run.range].characters) {
                    let offset = source[raw.lowerBound..<mark.end].count
                    index = parsed.characters.index(run.range.lowerBound, offsetBy: offset,
                                                    limitedBy: run.range.upperBound) ?? index
                }
                placements.append((index, mark))
            }
        }
    }

    mutating func consume(_ range: Range<AttributedString.Index>, in parsed: AttributedString) -> AttributedString {
        var inline = AttributedString()
        var cursor = range.lowerBound
        while let next = placements.last, next.index <= range.upperBound {
            placements.removeLast()
            guard next.index >= cursor else { continue }
            inline.append(AttributedString(parsed[cursor..<next.index]))
            var reference = AttributedString("\u{202f}[\(next.mark.number)]")
            reference.link = next.mark.url
            reference.font = .system(size: 11, weight: .medium)
            reference.baselineOffset = 2
            inline.append(reference)
            cursor = next.index
        }
        inline.append(AttributedString(parsed[cursor..<range.upperBound]))
        let block = inline.runs.first?.presentationIntent?.components.first?.kind
        inline.presentationIntent = nil
        inline.markdownSourcePosition = nil
        if case .codeBlock = block { return inline }
        var result = AttributedString()
        var tags = MarkdownTag.Open()
        var start = inline.startIndex
        for run in inline.runs {
            if let url = run.link, HelixFormat.webURL(url.absoluteString) == nil {
                inline[run.range].link = HelixDocumentAddress.markdown(url)
            } else if run.link == nil, run.imageURL == nil, run.inlinePresentationIntent?.contains(.inlineHTML) != true {
                Self.fileLinks(in: &inline, run: run)
            }
            // Foundation folds soft breaks to spaces. Restore the author's
            // line breaks after resolving citations against the original text.
            // No HTML is rendered, including tags inside code examples.
            guard let intent = run.inlinePresentationIntent else { continue }
            if intent.contains(.inlineHTML), let tag = MarkdownTag(String(inline[run.range].characters)) {
                result.append(tags.apply(to: AttributedString(inline[start..<run.range.lowerBound])))
                tags.toggle(tag)
                start = run.range.upperBound
                continue
            }
            if intent.contains(.softBreak) || (intent.contains(.inlineHTML) &&
                ["<br>", "<br/>", "<br />"].contains(String(inline[run.range].characters).lowercased())) {
                result.append(tags.apply(to: AttributedString(inline[start..<run.range.lowerBound])))
                result.append(AttributedString("\n"))
                start = run.range.upperBound
            }
        }
        if start == inline.startIndex { return inline }
        result.append(tags.apply(to: AttributedString(inline[start..<inline.endIndex])))
        return result
    }

    // Treat a URL as a single token so a web address ending in /file.rs:2
    // cannot also acquire a local link. Leave sentence punctuation outside.
    private static let boundaries = Set(#"{}[]<>()"'`,;!?“”‘’«»…"#)

    private static func fileLinks(in inline: inout AttributedString, run: AttributedString.Runs.Run) {
        let part = inline[run.range]
        if run.inlinePresentationIntent?.contains(.code) == true {
            inline[run.range].link = HelixDocumentAddress.reference(String(part.characters), code: true)
            return
        }
        let text = String(part.characters)
        guard text.contains("/") || text.contains(":") || text.contains("#") else { return }
        for var word in part.characters.split(whereSeparator: { $0.isWhitespace || boundaries.contains($0) }) {
            while word.last == "." || word.last == ":" { word = word.dropLast() }
            guard word.contains("/") || word.contains(":") || word.contains("#"),
                  let url = HelixDocumentAddress.reference(String(word), code: false) else { continue }
            inline[word.startIndex..<word.endIndex].link = url
        }
    }
}
