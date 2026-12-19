import AppKit
import SwiftUI

/// Size a column to its contents, give longer prose more of the available
/// width and scroll the table independently when even the minimums won't fit.
struct MarkdownTableView: View {
    let table: MarkdownBlock.Table
    @Environment(\.helixType) private var type
    @State private var available: CGFloat = 0

    var body: some View {
        let widths = columnWidths()
        let overflow = available > 0 && widths.reduce(0, +) > available + 0.5
        VStack(alignment: .leading, spacing: 4) {
            grid(widths)
            if overflow {
                Label("Scroll horizontally", systemImage: "arrow.left.and.right")
                    .font(.caption).foregroundStyle(Color.helixOutput)
            }
        }
        .onGeometryChange(for: CGFloat.self, of: { $0.size.width }, action: { available = $0 })
    }

    private func grid(_ widths: [CGFloat]) -> some View {
        ScrollView(.horizontal, showsIndicators: true) {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(table.rows.indices, id: \.self) { i in
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        ForEach(table.columns.indices, id: \.self) { j in
                            let align = table.columns[j]
                            let text = table.rows[i][j] ?? AttributedString()
                            Text(type.styled(text, at: type.tableSize))
                                .font(Font(type.tableFont(header: i == 0)))
                                .foregroundStyle(Color.helixConversation)
                                .lineSpacing(3.5)
                                .multilineTextAlignment(align == .right ? .trailing : align == .center ? .center : .leading)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.horizontal, 10)
                                .frame(width: widths[j], alignment: align == .right ? .trailing : align == .center ? .center : .leading)
                                .accessibilityAddTraits(i == 0 ? .isHeader : [])
                                .accessibilityLabel(accessible(text, row: i, column: j))
                        }
                    }
                    .padding(.vertical, 8)
                    .background(i == 0 ? Color.helixPanel : Color.clear)
                    .overlay(alignment: .bottom) {
                        Rectangle().fill(i == 0 ? Color.helixPanelLine : Color.helixLine).frame(height: 1)
                    }
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func accessible(_ text: AttributedString, row: Int, column: Int) -> String {
        let value = String(text.characters)
        guard row > 0, let heading = table.rows[0][column] else { return value }
        return "\(String(heading.characters)), \(value)"
    }

    private func columnWidths() -> [CGFloat] {
        var natural = Array(repeating: CGFloat(48), count: table.columns.count)
        for i in table.rows.indices.prefix(48) {
            let font = type.tableFont(header: i == 0)
            for (j, cell) in table.rows[i] {
                let sample = String(cell.characters.prefix(96)) as NSString
                let size = ceil(sample.size(withAttributes: [.font: font]).width) + 24
                natural[j] = min(300, max(natural[j], size))
            }
        }
        let minimum = natural.map { min(99, $0) }
        let floor = minimum.reduce(0, +)
        let total = natural.reduce(0, +)
        if available < floor { return natural }
        if available >= total { return natural.map { $0 + (available - total) / CGFloat(natural.count) } }
        let ratio = (available - floor) / (total - floor)
        return natural.indices.map { minimum[$0] + ratio * (natural[$0] - minimum[$0]) }
    }
}
