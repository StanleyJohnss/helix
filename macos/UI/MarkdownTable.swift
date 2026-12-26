import AppKit
import SwiftUI

struct MarkdownTableView: View {
    let table: MarkdownBlock.Table
    @Environment(\.helixType) private var type

    var body: some View {
        let columns = TableColumns(table: table, type: type)
        let baseline = 9 + type.tableFont(header: true).ascender
        ViewThatFits(in: .horizontal) {
            rows(columns)
            VStack(alignment: .leading, spacing: 4) {
                ScrollView(.horizontal) {
                    rows(columns).frame(width: columns.preferred)
                }
                .fixedSize(horizontal: false, vertical: true)
                Label("Scroll horizontally", systemImage: "arrow.left.and.right")
                    .font(.caption).foregroundStyle(Color.helixOutput)
            }
        }
        // Lazy rows do not supply a baseline. An empty continuation marker
        // would otherwise hang below the table and add another line.
        .alignmentGuide(.firstTextBaseline) { min($0.height, baseline) }
        .contextMenu {
            Button("Copy Table") { HelixFormat.copy(table.text(separator: "\t")) }
            Button("Copy as CSV") { HelixFormat.copy(table.text(separator: ",")) }
        }
    }

    private func rows(_ columns: TableColumns) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(table.rows.indices, id: \.self) { i in
                TableRowLayout(columns: columns) {
                    ForEach(table.columns.indices, id: \.self) { j in
                        let align = table.columns[j]
                        let text = table.rows[i][j] ?? AttributedString()
                        Text(type.styled(text, at: type.tableSize))
                            .font(Font(type.tableFont(header: i == 0)))
                            .foregroundStyle(Color.helixConversation)
                            .lineSpacing(3.5)
                            .multilineTextAlignment(align == .right ? .trailing : align == .center ? .center : .leading)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: align == .right ? .trailing : align == .center ? .center : .leading)
                            // Label the cell separately from its selectable AppKit
                            // text. A direct label override can recurse on scroll.
                            .accessibilityElement(children: .combine)
                            .accessibilityAddTraits(i == 0 ? .isHeader : .isStaticText)
                            .accessibilityLabel(accessible(text, row: i, column: j))
                    }
                }
                .padding(.vertical, 9)
                .overlay(alignment: .bottom) {
                    if i != table.rows.count - 1 {
                        Rectangle().fill(i == 0 ? Color.helixPanelLine : Color.helixLine)
                            .frame(height: i == 0 ? 1 : 0.5)
                    }
                }
            }
        }
        .frame(minWidth: columns.minimum)
    }

    private func accessible(_ text: AttributedString, row: Int, column: Int) -> String {
        let value = String(text.characters)
        guard row > 0, let heading = table.rows[0][column] else { return value }
        return "\(String(heading.characters)), \(value)"
    }
}

extension MarkdownBlock.Table {
    /// Tabs paste into cells in Numbers and Excel.
    func text(separator: String) -> String {
        rows.map { row in
            columns.indices.map { column in
                let value = row[column].map { String($0.characters) } ?? ""
                if separator == "\t" { return value.replacingOccurrences(of: "\n", with: " ") }
                return value.contains(where: { ",\"\n".contains($0) }) ? "\"\(value.replacingOccurrences(of: "\"", with: "\"\""))\"" : value
            }.joined(separator: separator)
        }.joined(separator: "\n")
    }
}

/// Measure the columns once per table. Resolve them from the current layout
/// proposal so the first frame already has the correct height and wrapping.
struct TableColumns {
    /// The rows that decide the widths.
    static let sampled = 48
    static let least: CGFloat = 30

    let spacing: CGFloat = 18
    let preferred: CGFloat
    let minimum: CGFloat
    private let natural: [CGFloat]
    private let floors: [CGFloat]

    init(table: MarkdownBlock.Table, type: HelixTypography) {
        var widths = Array(repeating: Self.least, count: table.columns.count)
        for i in table.rows.indices.prefix(Self.sampled) {
            for (j, cell) in table.rows[i] { widths[j] = max(widths[j], Self.natural(cell, header: i == 0, type: type)) }
        }
        self.init(natural: widths, type: type)
    }

    /// The width that one cell asks for.
    static func natural(_ cell: AttributedString, header: Bool, type: HelixTypography) -> CGFloat {
        let sample = String(cell.characters.prefix(96)) as NSString
        return min(300, ceil(sample.size(withAttributes: [.font: type.tableFont(header: header)]).width) + 4)
    }

    init(natural widths: [CGFloat], type: HelixTypography) {
        natural = widths
        floors = widths.map { min(type.tableSize * 6.5, $0) }
        let gaps = CGFloat(max(0, widths.count - 1)) * spacing
        preferred = widths.reduce(0, +) + gaps
        minimum = floors.reduce(0, +) + gaps
    }

    func widths(for proposal: CGFloat?) -> [CGFloat] {
        guard let width = proposal, width.isFinite, width > minimum else { return floors }
        if width >= preferred {
            return natural.map { $0 + (width - preferred) / CGFloat(natural.count) }
        }
        let ratio = (width - minimum) / (preferred - minimum)
        return natural.indices.map { floors[$0] + ratio * (natural[$0] - floors[$0]) }
    }
}

private struct TableRowLayout: Layout {
    let columns: TableColumns

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let widths = columns.widths(for: proposal.width)
        let height = zip(subviews, widths).map { view, width in
            view.sizeThatFits(.init(width: width, height: nil)).height
        }.max() ?? 0
        let gaps = CGFloat(max(0, widths.count - 1)) * columns.spacing
        return CGSize(width: widths.reduce(0, +) + gaps, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        for (view, width) in zip(subviews, columns.widths(for: bounds.width)) {
            view.place(at: CGPoint(x: x, y: bounds.minY), proposal: .init(width: width, height: nil))
            x += width + columns.spacing
        }
    }
}
