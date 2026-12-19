import Foundation
import SwiftUI

struct MarkdownSource: Equatable {
    let number: Int
    let url: URL
    let title: String
    let start: Int
    let end: Int

    init?(_ item: (offset: Int, element: HelixObject)) {
        guard let url = HelixFormat.webURL(item.element.string("url")) else { return nil }
        self.url = url
        number = item.offset + 1
        title = item.element.string("title", url.host ?? "Source")
        start = Int(item.element.number("start_index"))
        end = Int(item.element.number("end_index"))
    }
}

/// Foundation understands GFM tables, escaped delimiters, nesting and unfinished
/// code fences. SwiftUI's Text renders inline attributes but ignores block layout.
struct MarkdownBlock {
    struct Table {
        typealias Alignment = PresentationIntent.TableColumn.Alignment

        let columns: [Alignment]
        // An empty cell produces no attributed run. Keep the original indices.
        var rows: [[Int: AttributedString]] = [[:]]

        mutating func place(_ cell: AttributedString, row: Int, column: Int) {
            while rows.count <= row { rows.append([:]) }
            rows[row][column] = cell
        }
    }

    struct Nesting {
        var quotes = 0
        var listDepth = 0
        var marker: String?
        var orderedListID: Int?
        var markerWidth: CGFloat = 14
    }

    enum Kind {
        case paragraph
        case heading(Int)
        case code(String)
        case divider
        case table(Table)
    }

    let kind: Kind
    let content: AttributedString
    var nesting: Nesting

    var text: String { String(content.characters) }
}

extension HelixMarkdown {
    static func parse(_ source: String, sources: [MarkdownSource] = []) -> [MarkdownBlock] {
        let options = AttributedString.MarkdownParsingOptions(
            allowsExtendedAttributes: false, interpretedSyntax: .full,
            failurePolicy: .returnPartiallyParsedIfPossible,
            appliesSourcePositionAttributes: !sources.isEmpty
        )
        guard let parsed = try? AttributedString(markdown: source, options: options) else {
            return [MarkdownBlock(kind: .paragraph, content: AttributedString(source), nesting: .init())]
        }
        var references = MarkdownReferences(source: source, sources: sources, parsed: parsed)
        var result: [MarkdownBlock] = []
        var listed = Set<Int>()
        var markerWidths: [Int: CGFloat] = [:]
        var table: (id: Int, nesting: MarkdownBlock.Nesting, data: MarkdownBlock.Table)?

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
                case .blockQuote: nesting.quotes += 1
                case .listItem(let value):
                    nesting.listDepth += 1
                    if listed.insert(part.identity).inserted && nesting.listDepth == 1 { ordinal = value }
                case .orderedList where nesting.listDepth == 1:
                    nesting.orderedListID = part.identity
                    if let ordinal {
                        nesting.marker = "\(ordinal)."
                        let width = 5 + 9 * CGFloat(String(ordinal).count)
                        markerWidths[part.identity] = max(width, markerWidths[part.identity] ?? 0)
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

            var inline = references.consume(range, in: parsed)
            if let tableID, let column, columns.indices.contains(column), row >= 0 {
                if table == nil {
                    let definition = MarkdownBlock.Table(columns: columns.map(\.alignment))
                    table = (tableID, nesting, definition)
                }
                table?.data.place(inline, row: row, column: column)
                continue
            }
            // The parser adds a final line break to each code block. Keep all
            // intentional leading, trailing and internal blank lines.
            if case .code = kind, inline.characters.last == "\n" { inline.characters.removeLast() }
            if case .paragraph = kind, nesting.marker == "•", inline.runs.first?.inlinePresentationIntent == nil {
                let prefix = String(inline.characters.prefix(4))
                if prefix == "[ ] " || prefix.lowercased() == "[x] " {
                    nesting.marker = prefix == "[ ] " ? "☐" : "☑"
                    inline.characters.removeFirst(4)
                }
            }
            result.append(MarkdownBlock(kind: kind, content: inline, nesting: nesting))
        }
        finishTable()
        for i in result.indices {
            if let id = result[i].nesting.orderedListID, let width = markerWidths[id] {
                result[i].nesting.markerWidth = width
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

    init(source: String, sources: [MarkdownSource], parsed: AttributedString) {
        guard !sources.isEmpty else { return }
        let scalars = source.unicodeScalars
        var marks = sources.compactMap { link -> Mark? in
            guard link.start >= 0, link.end > 0, link.end >= link.start,
                  let limit = scalars.index(scalars.startIndex, offsetBy: link.end, limitedBy: scalars.endIndex)
                  else { return nil }
            return Mark(end: limit, number: link.number, url: link.url)
        }.sorted { ($0.end, $0.number) < ($1.end, $1.number) }

        // A closing ** or ](url) has no visible characters. Walk backwards
        // to put its citation just after the preceding visible span.
        for run in parsed.runs.reversed() {
            if marks.isEmpty { break }
            guard let position = run.markdownSourcePosition,
                  let raw = Range<String.Index>(position, in: source) else { continue }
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
        inline.presentationIntent = nil
        inline.markdownSourcePosition = nil
        // Keep image alt text. Opening anything is an explicit HTTP(S) click.
        inline.imageURL = nil
        for run in inline.runs {
            if let url = run.link, HelixFormat.webURL(url.absoluteString) == nil {
                inline[run.range].link = nil
            }
            if run.inlinePresentationIntent?.contains(.code) == true {
                inline[run.range].backgroundColor = .helixTint
            }
        }
        return inline
    }
}
