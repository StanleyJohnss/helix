import AppKit
import SwiftUI

/// The same renderer is used for a live answer and a reopened agent result.
struct HelixMarkdown: View {
    @Environment(\.helixType) private var type
    let text: String
    let citations: [HelixObject]
    var commentary = false
    var streaming = false

    var body: some View {
        // Activity clocks and unrelated streams can update the surrounding
        // chat many times per second. Only parse when this answer changes.
        MarkdownAnswer(text: text, sources: citations.enumerated().compactMap(MarkdownSource.init),
                       commentary: commentary, streaming: streaming, type: type)
            .equatable()
    }
}

private struct MarkdownAnswer: View, Equatable {
    let text: String
    let sources: [MarkdownSource]
    let commentary: Bool
    let streaming: Bool
    let type: HelixTypography

    var body: some View {
        let blocks = HelixMarkdown.parse(text, sources: sources)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(blocks.indices, id: \.self) { index in
                let block = blocks[index]
                blockView(block)
                    .padding(.top, index == 0 ? 0 : spacing(before: block, after: blocks[index - 1]))
            }
            ForEach(sources, id: \.number) { source in
                Link(destination: source.url) {
                    HStack(spacing: 7) {
                        Text("\(source.number)").monospacedDigit()
                        Text(verbatim: source.title).lineLimit(1)
                        Text(verbatim: source.url.host ?? "").lineLimit(1).foregroundStyle(Color.helixOutput)
                        Image(systemName: "arrow.up.right").font(.caption)
                    }
                    .font(.callout)
                }
                .help(source.url.absoluteString)
                .contextMenu {
                    Button("Copy Link") { HelixFormat.copy(source.url.absoluteString) }
                    Button("Open in Default Browser") { NSWorkspace.shared.open(source.url) }
                }
                .padding(.top, source.number == sources.first?.number ? 12 : 5)
            }
            if !blocks.isEmpty && !commentary && !streaming {
                HelixCopyButton(text: text, label: "Copy response").padding(.top, 6)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .textSelection(.enabled)
    }

    private func spacing(before block: MarkdownBlock, after last: MarkdownBlock) -> CGFloat {
        if case .heading = block.kind { return 20 }
        if case .heading = last.kind { return 9 }
        if block.nesting.listDepth > 0 && last.nesting.listDepth > 0 { return 5 }
        if block.nesting.quotes > 0 && last.nesting.quotes > 0 { return 4 }
        return 12
    }

    private func blockView(_ block: MarkdownBlock) -> some View {
        let nesting = block.nesting
        return HStack(alignment: .firstTextBaseline, spacing: 7) {
            if nesting.listDepth > 0 {
                Text(verbatim: nesting.marker ?? "")
                    .font(type.medium(type.size)).monospacedDigit()
                    .foregroundStyle(Color.helixOutput)
                    .frame(minWidth: nesting.markerWidth, alignment: .trailing)
                    .fixedSize()
            }
            content(block)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, CGFloat(min(max(nesting.listDepth - 1, 0), 4)) * 20)
        .padding(.leading, CGFloat(min(nesting.quotes, 3)) * 12)
        .overlay(alignment: .leading) {
            if nesting.quotes > 0 {
                HStack(spacing: 10) {
                    ForEach(0..<min(nesting.quotes, 3), id: \.self) { _ in
                        Capsule().fill(Color.helixControl.opacity(0.62)).frame(width: 2)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func content(_ block: MarkdownBlock) -> some View {
        switch block.kind {
        case .paragraph:
            Text(type.styled(block.content, at: type.size))
                .font(type.body).lineSpacing(type.leading)
                .foregroundStyle(commentary || block.nesting.quotes > 0 ? Color.helixOutput : Color.helixConversation)
                .fixedSize(horizontal: false, vertical: true)
        case .heading(let level):
            let size = type.size + [7, 4, 2, 1, 0, 0][min(5, max(0, level - 1))]
            Text(type.styled(block.content, at: size))
                .font(type.heading(size)).lineSpacing(3)
                .foregroundStyle(Color.helixConversation)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
        case .table(let table):
            MarkdownTableView(table: table)
        case .divider:
            Rectangle().fill(Color.helixPanelLine).frame(height: 1).padding(.vertical, 3)
                .accessibilityHidden(true)
        case .code(let language):
            HelixCodeBlock(language: language, source: block.text)
        }
    }
}

struct HelixCodeBlock: View {
    @Environment(\.helixType) private var type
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
                    .font(.system(size: type.monoSize, design: .monospaced))
                    .lineSpacing(3.5)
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
