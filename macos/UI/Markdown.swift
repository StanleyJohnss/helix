import AppKit
import SwiftUI

/// Provider offsets count Unicode code points in the original text. Insert
/// references before interpreting Markdown, so emphasis does not shift them.
struct HelixMarkdown: View {
    let text: String
    let citations: [HelixObject]

    struct Part {
        let language: String?
        let text: String
    }

    static func referenced(_ source: String, _ citations: [HelixObject]) -> String {
        guard !citations.isEmpty else { return source }
        let scalars = source.unicodeScalars
        let count = scalars.count
        var positions: [Int: [String]] = [:]
        for (i, link) in citations.enumerated() {
            let start = Int(link.number("start_index")), end = Int(link.number("end_index"))
            guard start >= 0, end >= start, end <= count, end > 0,
                  let url = HelixFormat.webURL(link.string("url")) else { continue }
            let address = url.absoluteString.replacingOccurrences(of: "(", with: "%28")
                .replacingOccurrences(of: ")", with: "%29")
            positions[end, default: []].append(" [\(i + 1)](\(address))")
        }
        var result = ""
        for (offset, ch) in scalars.enumerated() {
            result.unicodeScalars.append(ch)
            if let links = positions[offset + 1] { result += links.joined() }
        }
        return result
    }

    static func parse(_ source: String) -> [Part] {
        var parts: [Part] = []
        var language: String?
        var lines: [String] = []
        func flush() {
            guard !lines.isEmpty else { return }
            var text = lines.joined(separator: "\n")
            if language == nil { text = text.trimmingCharacters(in: .newlines) }
            if !text.isEmpty { parts.append(Part(language: language, text: text)) }
            lines = []
        }
        for line in source.components(separatedBy: "\n") {
            if line.hasPrefix("```") {
                flush()
                language = language == nil ? String(line.dropFirst(3).prefix(50)).trimmingCharacters(in: .whitespaces) : nil
            } else {
                lines.append(line)
            }
        }
        flush()
        return parts
    }

    private func inline(_ string: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: string, options: options)) ?? AttributedString(string)
    }

    var body: some View {
        let parts = Self.parse(Self.referenced(text, citations))
        VStack(alignment: .leading, spacing: 11) {
            ForEach(parts.indices, id: \.self) { i in
                if let language = parts[i].language {
                    HelixCodeBlock(language: language, source: parts[i].text)
                } else {
                    Text(inline(parts[i].text)).font(.system(size: 14))
                        .foregroundStyle(Color.helixConversation)
                        .textSelection(.enabled).lineSpacing(5.5)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !citations.isEmpty {
                ForEach(citations.indices, id: \.self) { i in
                    let item = citations[i]
                    if let url = HelixFormat.webURL(item.string("url")) {
                        Link(destination: url) {
                            HStack(spacing: 7) {
                                Text("\(i + 1)").monospacedDigit()
                                Text(item.string("title", url.host ?? "Source")).lineLimit(1)
                                Text(url.host ?? "").lineLimit(1).foregroundStyle(.secondary)
                                Image(systemName: "arrow.up.right").font(.caption)
                            }
                            .font(.callout)
                        }
                        .help(url.absoluteString)
                        .contextMenu {
                            Button("Copy Link") { HelixFormat.copy(url.absoluteString) }
                            Button("Open in Default Browser") { NSWorkspace.shared.open(url) }
                        }
                    }
                }
            }
            HelixCopyButton(text: text, label: "Copy response")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct HelixCodeBlock: View {
    let language: String
    let source: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(language.isEmpty ? "Code" : language)
                    .font(.system(size: 12, weight: .medium))
                Spacer()
                HelixCopyButton(text: source, label: "Copy code")
            }
            .foregroundStyle(.secondary)
            ScrollView(.horizontal, showsIndicators: true) {
                Text(verbatim: source)
                    .font(.system(size: 13, design: .monospaced))
                    .lineSpacing(2)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: true, vertical: true)
                    .padding(.bottom, 4)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 9)
        .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 12))
    }
}

private struct HelixCopyButton: View {
    let text: String
    let label: String
    @State private var copied = false

    var body: some View {
        HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : label, size: 24) {
            HelixFormat.copy(text)
            copied = true
        }
        .foregroundStyle(.secondary)
        .task(id: copied) {
            if copied {
                try? await Task.sleep(for: .seconds(1.5))
                copied = false
            }
        }
    }
}
