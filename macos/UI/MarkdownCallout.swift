import SwiftUI

/// `> [!NOTE]` and its relatives, as on GitHub.
enum MarkdownCallout: String, CaseIterable {
    case note, tip, important, warning, caution

    var color: Color {
        switch self {
        case .note: .helixAzure
        case .tip: .helixMint
        case .important: .helixIris
        case .warning: .helixAmber
        case .caution: .helixBad
        }
    }

    var icon: String {
        switch self {
        case .note: "info.circle"
        case .tip: "lightbulb"
        case .important: "exclamationmark.bubble"
        case .warning: "exclamationmark.triangle"
        case .caution: "exclamationmark.octagon"
        }
    }

    /// The mark is the first line of a quote. It becomes a title and colors
    /// every block of that quote.
    static func mark(_ blocks: inout [MarkdownBlock]) {
        var found: [Int: MarkdownCallout] = [:], seen = Set<Int>()
        for i in blocks.indices {
            guard let quote = blocks[i].nesting.quoteIDs.last else { continue }
            if seen.insert(quote).inserted, case .paragraph = blocks[i].kind, blocks[i].nesting.listDepth == 0 {
                let line = String(blocks[i].content.characters.prefix { $0 != "\n" }).trimmingCharacters(in: .whitespaces)
                if line.hasPrefix("[!"), line.hasSuffix("]"), let kind = MarkdownCallout(rawValue: line.dropFirst(2).dropLast().lowercased()) {
                    found[quote] = kind
                    var content = blocks[i].content
                    let end = content.characters.firstIndex(of: "\n").map { content.characters.index(after: $0) } ?? content.endIndex
                    content.removeSubrange(content.startIndex..<end)
                    blocks[i] = MarkdownBlock(kind: .paragraph, content: content, nesting: blocks[i].nesting)
                    blocks[i].nesting.titled = true
                }
            }
            blocks[i].nesting.callout = found[quote]
        }
    }

    struct Title: View {
        let callout: MarkdownCallout
        @Environment(\.helixType) private var type

        var body: some View {
            Label(callout.rawValue.capitalized, systemImage: callout.icon)
                .font(type.body.weight(.semibold)).foregroundStyle(callout.color)
                .labelStyle(.titleAndIcon)
        }
    }
}

/// The few HTML tags people use inside a line. Others stay visible as text.
struct MarkdownTag {
    enum Name: String { case sub, sup, u, ins, mark, kbd, b, strong, i, em, s, del, small }
    let name: Name?
    let closes: Bool

    init?(_ source: String) {
        if source.hasPrefix("<!--") { name = nil; closes = false; return }
        let text = source.trimmingCharacters(in: CharacterSet(charactersIn: "<> ")).lowercased()
        guard let name = Name(rawValue: text.hasPrefix("/") ? String(text.dropFirst()) : text) else { return nil }
        self.name = name
        closes = text.hasPrefix("/")
    }

    struct Open {
        private var names: [Name] = []

        mutating func toggle(_ tag: MarkdownTag) {
            guard let name = tag.name else { return }
            if tag.closes { if let i = names.lastIndex(of: name) { names.remove(at: i) } } else if names.count < 16 { names.append(name) }
        }

        func apply(to text: AttributedString) -> AttributedString {
            var text = text
            for name in names {
                switch name {
                case .sub: text.font = .system(size: 10.5); text.baselineOffset = -3
                case .sup: text.font = .system(size: 10.5); text.baselineOffset = 5
                case .u, .ins: text.underlineStyle = .single
                case .mark: text.backgroundColor = .helixAmber.opacity(0.3)
                case .small: text.font = .system(size: 11.5)
                case .kbd: Self.add(.code, to: &text)
                case .b, .strong: Self.add(.stronglyEmphasized, to: &text)
                case .i, .em: Self.add(.emphasized, to: &text)
                case .s, .del: Self.add(.strikethrough, to: &text)
                }
            }
            return text
        }

        private static func add(_ intent: InlinePresentationIntent, to text: inout AttributedString) {
            for run in text.runs { text[run.range].inlinePresentationIntent = (run.inlinePresentationIntent ?? []).union(intent) }
        }
    }
}
