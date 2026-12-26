import AppKit
import SwiftUI

/// Shared by the SwiftUI answer and the native list of its parts.
enum HelixCommentary {
    static let inset: CGFloat = 12
    static let width: CGFloat = 2
    static var accent: Color { .helixMint.opacity(0.55) }
}

/// The same renderer is used for a live answer and a reopened agent result.
struct HelixMarkdown: View {
    @Environment(\.helixType) private var type
    let text: String
    let citations: [HelixObject]
    var commentary = false
    var streaming = false
    var showsCopyButton = true
    var answeredAt: Int64 = 0

    var body: some View {
        // Activity clocks and unrelated streams can update the surrounding
        // chat many times per second. Only parse when this answer changes.
        MarkdownAnswer(text: text, sources: citations.enumerated().compactMap(MarkdownSource.init),
                       commentary: commentary, streaming: streaming, showsCopyButton: showsCopyButton,
                       answeredAt: answeredAt, type: type)
            .equatable()
            .padding(.leading, commentary ? HelixCommentary.inset : 0)
            .overlay(alignment: .leading) {
                if commentary {
                    Rectangle().fill(HelixCommentary.accent).frame(width: HelixCommentary.width)
                        .allowsHitTesting(false).accessibilityHidden(true)
                }
            }
    }
}

/// Read by the actions alone, so hovering never lays out the answer again.
@MainActor @Observable final class MarkdownHover {
    var inside = false
}

private struct MarkdownAnswer: View, Equatable {
    @State private var stream = MarkdownStream()
    @State private var flow = MarkdownFlow()
    @State private var memo = MarkdownNativeMemo()
    @Environment(\.helixNativeText) private var nativeText
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.helixWindowVisible) private var visible
    @State private var hover = MarkdownHover()
    let text: String
    let sources: [MarkdownSource]
    let commentary: Bool
    let streaming: Bool
    let showsCopyButton: Bool
    let answeredAt: Int64
    let type: HelixTypography

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.text == rhs.text && lhs.sources == rhs.sources && lhs.commentary == rhs.commentary &&
        lhs.streaming == rhs.streaming && lhs.showsCopyButton == rhs.showsCopyButton &&
        lhs.answeredAt == rhs.answeredAt && lhs.type == rhs.type
    }

    var body: some View {
        let parsed = streaming ? nil : MarkdownParsed.of(text, sources: sources)
        let blocks = parsed?.blocks ?? HelixPerf.time("parse", bytes: text.utf8.count) {
            stream.blocks(text, sources: sources, streaming: true)
        }
        let groups = groups(blocks, parsed: parsed)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(groups) { group in
                if let native = group.native {
                    MarkdownSegmentText(segment: native)
                } else if group.hosted {
                    MarkdownTextGroup(sections: group.sections)
                } else {
                    group.sections[0].equatable()
                }
            }
            let canCopy = showsCopyButton && !blocks.isEmpty && !commentary && !streaming
            let time = streaming || commentary || blocks.isEmpty ? 0 : answeredAt
            if canCopy || !sources.isEmpty || time > 0 {
                MarkdownActions(text: canCopy ? text : nil, sources: sources, hover: hover, answeredAt: time)
                    .padding(.top, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .onHover { hover.inside = $0 }
        .textSelection(.enabled)
    }

    private struct SectionGroup: Identifiable {
        let id: Int
        let hosted: Bool
        var sections: [MarkdownSection]
        var native: MarkdownSegment?
    }

    // A long list can create hundreds of native text-selection responders.
    // Group the overflow so a pointer hit test need only visit the group
    // under the cursor. Keep the leading page and interactive blocks inline.
    // Only extend the last run so streaming preserves IDs and selections.
    private func groups(_ blocks: [MarkdownBlock], parsed: MarkdownParsed?) -> [SectionGroup] {
        // VoiceOver keeps the SwiftUI text, one element for each block.
        if nativeText && !voiceOver {
            let segments = parsed?.segments(type: type, commentary: commentary, memo: memo)
                ?? memo.segments(blocks, type: type, commentary: commentary)
            return segments.map { segment in
                let index = segment.blocks.lowerBound
                if segment.text != nil { return SectionGroup(id: index, hosted: false, sections: [], native: segment) }
                let drawn = !streaming || index < blocks.count - 1
                let section = MarkdownSection(block: blocks[index], previous: index > 0 ? blocks[index - 1] : nil,
                                              type: type, commentary: commentary, drawn: drawn, reveals: [])
                return SectionGroup(id: index, hosted: false, sections: [section])
            }
        }
        let animate = visible && !reduceMotion && !voiceOver
        let reveals = flow.update(blocks, streaming: streaming)
        var groups: [SectionGroup] = []
        for (index, block) in blocks.enumerated() {
            let previous = index > 0 ? blocks[index - 1] : nil
            // A diagram appears once its source is complete.
            let drawn = !streaming || index < blocks.count - 1
            let section = MarkdownSection(block: block, previous: previous, type: type, commentary: commentary, drawn: drawn,
                                          reveals: animate ? reveals[index] ?? [] : [])
            let hosted: Bool
            switch block.kind {
            case .code, .table, .formula: hosted = false
            default: hosted = index >= 24
            }
            if hosted, let last = groups.indices.last, groups[last].hosted, groups[last].sections.count < 48 {
                groups[last].sections.append(section)
            } else {
                groups.append(SectionGroup(id: index, hosted: hosted, sections: [section]))
            }
        }
        return groups
    }
}

/// An answer as separate pieces for the chat's list, with what `MarkdownAnswer`
/// keeps between two updates of a stream.
@MainActor final class MarkdownPieces {
    struct Piece {
        enum Content {
            case native(MarkdownSegment)
            case code(MarkdownCode, gap: CGFloat, lead: CGFloat)
            case table(MarkdownGrid, gap: CGFloat, lead: CGFloat)
            case hosted(() -> AnyView)
        }
        let id: String
        var gap: CGFloat = 0
        /// The same content looks the same.
        let content: Int
        let height: CGFloat
        let shown: Content
    }

    let hover = MarkdownHover()
    /// Used on `queue` only.
    private let stream = MarkdownStream()
    private var memo = MarkdownNativeMemo()
    /// The code blocks by their place. One that grows keeps its colors.
    private var codes: [Int: MarkdownCode] = [:]
    private var grids: [Int: MarkdownGrid] = [:]
    private static let queue = DispatchQueue(label: "helix.markdown", qos: .userInteractive)

    /// Reads a text into blocks away from the main thread, one update after the other.
    private static func reader(_ stream: MarkdownStream, _ text: String, _ sources: [MarkdownSource], streaming: Bool) -> () -> [MarkdownBlock] {
        { streaming ? stream.blocks(text, sources: sources, streaming: true) : HelixMarkdown.parse(text, sources: sources) }
    }

    func read(_ text: String, citations: [HelixObject], streaming: Bool, then done: @escaping @MainActor ([MarkdownBlock]) -> Void) {
        let read = Self.reader(stream, text, citations.enumerated().compactMap(MarkdownSource.init), streaming: streaming)
        Self.queue.async {
            let blocks = read()
            DispatchQueue.main.async { MainActor.assumeIsolated { done(blocks) } }
        }
    }

    func make(_ text: String, citations: [HelixObject], commentary: Bool, streaming: Bool, answeredAt: Int64,
              type: HelixTypography, highlighted: Bool = true, blocks known: [MarkdownBlock]? = nil) -> [Piece] {
        let sources = citations.enumerated().compactMap(MarkdownSource.init)
        let parsed = streaming ? nil : MarkdownParsed.of(text, sources: sources, blocks: known)
        let blocks = parsed?.blocks ?? known ?? HelixPerf.time("parse", bytes: text.utf8.count) {
            Self.queue.sync(execute: Self.reader(stream, text, sources, streaming: true))
        }
        let segments = parsed?.segments(type: type, commentary: commentary, memo: memo)
            ?? memo.segments(blocks, type: type, commentary: commentary)
        var kept: [Int: MarkdownCode] = [:], keptGrids: [Int: MarkdownGrid] = [:]
        defer { (codes, grids) = (kept, keptGrids) }
        var pieces = segments.map { segment -> Piece in
            let index = segment.blocks.lowerBound
            if segment.text != nil {
                return Piece(id: "\(index)", content: segment.content, height: segment.height + segment.gap, shown: .native(segment))
            }
            // A diagram appears once its source is complete.
            let drawn = !streaming || index < blocks.count - 1
            let section = MarkdownSection(block: blocks[index], previous: index > 0 ? blocks[index - 1] : nil,
                                          type: type, commentary: commentary, drawn: drawn, reveals: [])
            var hasher = Hasher()
            hasher.combine(segment.content)
            let block = blocks[index], nesting = block.nesting
            let bare = nesting.quoteIDs.isEmpty && nesting.callout == nil && nesting.marker ?? "" == ""
            // The room a list gives its marker, as in `MarkdownSection`.
            let lead = nesting.listDepth == 0 ? 0 : CGFloat(min(max(nesting.listDepth - 1, 0), 4)) * (type.size + 7)
                + type.size * (0.35 + 0.66 * CGFloat(nesting.markerDigits)) + 7
            if case .table(let table) = block.kind, bare {
                let grid: MarkdownGrid
                if let known = grids[index], known.fits(type) {
                    grid = known
                    grid.take(table)
                } else {
                    grid = MarkdownGrid(table, type: type)
                }
                keptGrids[index] = grid
                return Piece(id: "\(index)", content: hasher.finalize(), height: segment.height, shown: .table(grid, gap: section.gap, lead: lead))
            }
            if case .code(let language) = block.kind {
                let source = block.text
                // Only a diagram looks different once it is complete.
                let diagram = drawn && MarkdownFigure.diagram(language, source) != nil
                hasher.combine(diagram)
                if !diagram, MarkdownCodeView.draws, bare {
                    let code: MarkdownCode
                    if let known = codes[index], known.fits(language, type, highlighted) {
                        code = known
                        code.take(source)
                    } else {
                        code = MarkdownCode(source, language: language, type: type, highlighted: highlighted)
                    }
                    kept[index] = code
                    return Piece(id: "\(index)", content: hasher.finalize(), height: segment.height,
                                 shown: .code(code, gap: section.gap, lead: lead))
                }
            }
            return Piece(id: "\(index)", content: hasher.finalize(), height: segment.height,
                         shown: .hosted {
                             HelixPerf.hosting(String(String(describing: section.block.kind).prefix { $0 != "(" }))
                             return AnyView(section.equatable().textSelection(.enabled))
                         })
        }
        let canCopy = !blocks.isEmpty && !commentary && !streaming
        let time = streaming || commentary || blocks.isEmpty ? 0 : answeredAt
        if canCopy || !sources.isEmpty || time > 0 {
            var hasher = Hasher()
            hasher.combine(canCopy ? text : nil)
            hasher.combine(commentary)
            hasher.combine(time)
            for source in sources { hasher.combine(source.url); hasher.combine(source.title); hasher.combine(source.number) }
            let actions = MarkdownActions(text: canCopy ? text : nil, sources: sources, hover: hover, answeredAt: time)
            pieces.append(Piece(id: "actions", gap: 4, content: hasher.finalize(), height: 24,
                                shown: .hosted {
                                    HelixPerf.hosting("actions")
                                    return AnyView(actions.textSelection(.enabled))
                                }))
        }
        return pieces
    }
}

/// An independent hit-test tree with the original SwiftUI text, links
/// and selection. Size from the actual width, without lazy height estimates.
private struct MarkdownTextGroup: NSViewControllerRepresentable {
    let sections: [MarkdownSection]

    struct Content: View {
        let sections: [MarkdownSection]
        let environment: EnvironmentValues

        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(sections.indices, id: \.self) { sections[$0].equatable() }
            }
            .textSelection(.enabled)
            .environment(\.self, environment)
        }
    }

    func makeNSViewController(context: Context) -> NSHostingController<Content> {
        let host = NSHostingController(rootView: Content(sections: sections, environment: context.environment))
        host.sizingOptions = []
        host.safeAreaRegions = []
        if #available(macOS 26.0, *) {
            host.view.layer?.preferredDynamicRange = .standard
        }
        return host
    }

    func updateNSViewController(_ host: NSHostingController<Content>, context: Context) {
        host.rootView = Content(sections: sections, environment: context.environment)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsViewController host: NSHostingController<Content>,
                      context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        return host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude))
    }
}

/// A native segment with the room above it, which its quote bars cross.
private struct MarkdownSegmentText: View {
    let segment: MarkdownSegment

    var body: some View {
        if let text = segment.text {
            MarkdownNativeText(text: text)
                .padding(.top, segment.gap)
                .overlay(alignment: .topLeading) {
                    if segment.continuedQuotes > 0 {
                        HStack(spacing: 11) {
                            ForEach(0..<segment.continuedQuotes, id: \.self) { _ in
                                Rectangle().fill(Color.helixControl.opacity(0.55)).frame(width: 3, height: segment.gap)
                            }
                        }
                        .accessibilityHidden(true)
                    }
                }
        }
    }
}

private struct MarkdownSection: View, Equatable {
    let block: MarkdownBlock
    let type: HelixTypography
    let commentary: Bool
    let drawn: Bool
    let reveals: [MarkdownReveal]
    fileprivate let gap: CGFloat
    let continuedQuotes: Int

    init(block: MarkdownBlock, previous: MarkdownBlock?, type: HelixTypography, commentary: Bool, drawn: Bool,
         reveals: [MarkdownReveal]) {
        self.block = block
        self.reveals = reveals
        self.type = type
        self.commentary = commentary
        self.drawn = drawn
        gap = block.gap(after: previous, type: type)
        continuedQuotes = block.continuedQuotes(from: previous)
    }

    var body: some View {
        let nesting = block.nesting
        let quotes = min(nesting.quoteIDs.count, 3)
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            if nesting.listDepth > 0 {
                marker
                    .foregroundStyle(Color.helixOutput)
                    .frame(minWidth: type.size * (0.35 + 0.66 * CGFloat(nesting.markerDigits)), alignment: .trailing)
                    .fixedSize()
            }
            VStack(alignment: .leading, spacing: type.leading) {
                if nesting.titled, let callout = nesting.callout { MarkdownCallout.Title(callout: callout) }
                if !nesting.titled || !block.content.characters.isEmpty { content }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, CGFloat(min(max(nesting.listDepth - 1, 0), 4)) * (type.size + 7))
        .padding(.leading, CGFloat(quotes) * 14)
        .padding(.top, gap)
        .overlay(alignment: .leading) {
            if quotes > 0 {
                HStack(spacing: 11) {
                    ForEach(0..<quotes, id: \.self) { depth in
                        let callout = depth == quotes - 1 ? nesting.callout : nil
                        Rectangle().fill(callout?.color ?? .helixControl.opacity(0.55)).frame(width: 3)
                            .padding(.top, depth < continuedQuotes ? 0 : gap)
                    }
                }
                .accessibilityHidden(true)
            }
        }
    }

    @ViewBuilder private var marker: some View {
        let value = block.nesting.marker ?? ""
        if value == "☑" || value == "☐" {
            Image(systemName: value == "☑" ? "checkmark.square" : "square")
                .font(.system(size: type.size))
                .accessibilityLabel(value == "☑" ? "Completed" : "Incomplete")
        } else {
            Text(verbatim: value).font(type.body).monospacedDigit()
        }
    }

    private var ink: Color {
        commentary ? .helixOutput : .helixConversation
    }

    @ViewBuilder private var content: some View {
        switch block.kind {
        case .paragraph:
            let color: Color = commentary || block.nesting.quoteIDs.isEmpty || block.nesting.callout != nil ? ink : .helixOutput
            MarkdownInk(content: type.styled(block.content, at: type.size), ink: color, reveals: reveals)
                .font(type.body).lineSpacing(type.leading)
                .foregroundStyle(color)
                .fixedSize(horizontal: false, vertical: true)
        case .heading(let level):
            let size = type.size + [6, 4, 2, 1, 0, 0][min(5, max(0, level - 1))]
            MarkdownInk(content: type.styled(block.content, at: size), ink: ink, reveals: reveals)
                .font(type.heading(size)).lineSpacing(3)
                .foregroundStyle(ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
        case .table(let table):
            MarkdownTableView(table: table)
        case .divider:
            Rectangle().fill(Color.helixPanelLine).frame(height: 1).padding(.vertical, 3)
                .accessibilityHidden(true)
        case .code(let language):
            if drawn, let diagram = MarkdownFigure.diagram(language, block.text) {
                MarkdownFigure(diagram: diagram, source: block.text, commentary: commentary)
            } else {
                HelixCodeBlock(language: language, source: block.text, reveals: reveals)
            }
        case .formula(let source):
            MarkdownFormula(source: source, commentary: commentary)
        }
    }
}

private struct MarkdownActions: View {
    let text: String?
    let sources: [MarkdownSource]
    let hover: MarkdownHover
    let answeredAt: Int64
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                if !sources.isEmpty {
                    Button { expanded.toggle() } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "globe")
                            Text(sources.count == 1 ? "1 source" : "\(sources.count) sources")
                            Image(systemName: expanded ? "chevron.down" : "chevron.right")
                                .font(.system(size: 9, weight: .medium))
                        }
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Color.helixOutput)
                        .frame(minHeight: 24).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint(expanded ? "Hide sources" : "Show sources")
                }
                if answeredAt > 0 {
                    let date = Date(timeIntervalSince1970: Double(answeredAt))
                    Text(date, style: .time)
                        .font(.system(size: 11.5)).monospacedDigit()
                        .foregroundStyle(Color.helixMuted)
                        .textSelection(.disabled)
                        .help(HelixFormat.date(answeredAt))
                }
                if let text {
                    // The glyph, not its hover box, lines up with the text.
                    HelixCopyButton(text: text, label: "Copy response", visible: hover.inside)
                        .padding(.leading, sources.isEmpty && answeredAt == 0 ? -5 : 0)
                }
            }
            if expanded {
                ForEach(sources, id: \.number) { source in
                    Link(destination: source.url) {
                        HStack(spacing: 7) {
                            Text("\(source.number)").monospacedDigit()
                                .foregroundStyle(Color.helixOutput).frame(minWidth: 20)
                            Text(verbatim: source.title).lineLimit(2).multilineTextAlignment(.leading)
                            if let host = source.url.host, host != source.title {
                                Text(verbatim: host).lineLimit(1).foregroundStyle(Color.helixOutput)
                            }
                            Image(systemName: "arrow.up.right").font(.caption)
                        }
                        .font(.callout).frame(minHeight: 22)
                    }
                    .help(source.url.absoluteString)
                    .contextMenu {
                        Button("Copy Link") { HelixFormat.copy(source.url.absoluteString) }
                        Button("Open in Default Browser") { NSWorkspace.shared.open(source.url) }
                    }
                }
            }
        }
    }
}

struct HelixCodeBlock: View {
    @Environment(\.helixType) private var type
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.helixNativeText) private var nativeText
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var wrap = false
    let language: String
    let source: String
    let reveals: [MarkdownReveal]

    var body: some View {
        // Highlight once for both ways of fitting.
        let code = CodeText(language: language, source: source, reveals: reveals, type: type,
                            highlighted: contrast != .increased, native: nativeText && !voiceOver)
        ViewThatFits(in: .horizontal) {
            panel(overflow: false) { code.view(wraps: false).fixedSize() }
            panel(overflow: true) {
                if wrap {
                    code.view(wraps: true).fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView(.horizontal) { code.view(wraps: false).fixedSize() }
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .background(Color.helixPanel, in: HelixShape(12))
        .overlay(HelixShape(12).strokeBorder(Color.helixFrame, lineWidth: HelixStyle.current.frame / 2))
        .overlay { HelixFrameMark() }
    }

    @MainActor private struct CodeText {
        private let attributed: NSAttributedString?
        private let ink: AttributedString
        private let reveals: [MarkdownReveal]
        private let type: HelixTypography

        init(language: String, source: String, reveals: [MarkdownReveal], type: HelixTypography, highlighted: Bool,
             native: Bool) {
            attributed = native ? MarkdownNative.code(source, language: language, type: type, highlighted: highlighted) : nil
            ink = native ? AttributedString() : highlighted ? MarkdownSyntax.highlight(source, language: language)
                : AttributedString(source)
            self.reveals = reveals
            self.type = type
        }

        @ViewBuilder func view(wraps: Bool) -> some View {
            Group {
                if let attributed {
                    MarkdownNativeText(text: attributed, wraps: wraps)
                } else {
                    MarkdownInk(content: ink, ink: .helixConversation, reveals: reveals)
                        .font(type.code(type.monoSize))
                        .foregroundStyle(Color.helixConversation)
                        .lineSpacing(4)
                        .textSelection(.enabled)
                }
            }
            .padding(.horizontal, 14).padding(.top, 2).padding(.bottom, 14)
        }
    }

    private func panel(overflow: Bool, @ViewBuilder code: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 4) {
                Text(verbatim: language.isEmpty ? "Code" : language)
                    .font(.system(size: 12, weight: .medium)).lineLimit(1)
                Spacer()
                if overflow {
                    HelixIconButton(wrap ? "arrow.left.and.right" : "return",
                                    wrap ? "Scroll long lines" : "Wrap long lines", size: 24) {
                        wrap.toggle()
                    }
                }
                HelixCopyButton(text: source, label: "Copy code")
            }
            .foregroundStyle(Color.helixOutput)
            .padding(.leading, 14).padding(.trailing, 8).frame(height: 34)
            code()
        }
    }
}

struct HelixCopyButton: View {
    let text: String
    let label: String
    /// Keyboard focus and VoiceOver reach a button that shows only on hover.
    var visible = true
    var size: CGFloat = 24
    @FocusState private var focused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var copied = false

    var body: some View {
        HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : label, size: size) {
            HelixFormat.copy(text)
            copied = true
        }
        .foregroundStyle(Color.helixOutput)
        .focused($focused)
        .opacity(visible || focused || voiceOver || copied ? 1 : 0)
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }
}
