import AppKit
import SwiftUI

struct HelixWebSource: Identifiable {
    let url: URL
    let title: String
    let host: String
    var id: URL { url }

    static func links(_ data: HelixObject) -> [Self] {
        let action = data.object("action")
        var raw = data.rows("sources")
        if raw.isEmpty { raw = action.rows("sources") }
        if raw.isEmpty { raw = [data, action] }
        var seen = Set<URL>()
        return raw.compactMap { source in
            guard let url = HelixFormat.webURL(source.string("url")), seen.insert(url).inserted,
                  let domain = url.host else { return nil }
            let host = domain.hasPrefix("www.") ? String(domain.dropFirst(4)) : domain
            let label = source.string("title").trimmingCharacters(in: .whitespacesAndNewlines)
            return Self(url: url, title: label.isEmpty ? host : label, host: host)
        }
    }
}

struct HelixSourceGrid: View {
    @Environment(\.helixType) private var type
    let operation: HelixOperation

    var body: some View {
        let sources = HelixWebSource.links(operation.data)
        if sources.isEmpty {
            Text(operation.status == "running" ? "Waiting for sources…" : "No source links returned.")
                .font(type.regular(12))
                .foregroundStyle(Color.helixMuted)
                .padding(.leading, 24)
        } else {
            LazyVGrid(
                columns: [GridItem(.adaptive(minimum: 145, maximum: 160), spacing: 8, alignment: .leading)],
                alignment: .leading, spacing: 11
            ) {
                ForEach(sources) { source in HelixSourceChip(source: source) }
            }
            .frame(maxWidth: 664, alignment: .leading)
            .padding(.bottom, 3)
        }
    }
}

private struct HelixSourceChip: View {
    @Environment(\.helixType) private var type
    let source: HelixWebSource
    @State private var icon: CGImage?
    @State private var hover = false
    @FocusState private var focus: Bool

    private var domainInitial: Character? {
        let parts = source.host.split(separator: ".")
        if parts.count >= 3, ["docs", "doc", "developer"].contains(parts[0]) { return parts[1].first }
        return source.host.first
    }

    private var domainColor: Color {
        let colors: [UInt32] = [0x1E38B2, 0x195C52, 0x473BCE, 0x85364E, 0x69470A, 0x21252E, 0x136496]
        let index = source.host.utf8.reduce(0) { ($0 * 31 + Int($1)) % colors.count }
        let rgb = colors[index]
        return Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                     blue: Double(rgb & 255) / 255)
    }

    var body: some View {
        Link(destination: source.url) {
            HStack(spacing: 8) {
                if let icon = icon ?? HelixSourceIcons.shared.cachedImage(for: source.url) {
                    Image(decorative: icon, scale: 2)
                        .resizable().interpolation(.high).scaledToFit()
                        .frame(width: 18, height: 18)
                        .clipShape(RoundedRectangle(cornerRadius: 3))
                } else if let first = domainInitial, first.isLetter {
                    Text(first.uppercased()).font(.system(size: 11, weight: .bold))
                        .lineLimit(1)
                        .foregroundStyle(.white)
                        .frame(width: 18, height: 18)
                        .background(domainColor, in: RoundedRectangle(cornerRadius: 3))
                } else {
                    Image(systemName: "globe").accessibilityHidden(true).font(.system(size: 10)).frame(width: 18, height: 18)
                }
                Text(verbatim: source.title)
                    .font(type.regular(12))
                    .lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 0)
            }
            .foregroundStyle(hover || focus ? Color.helixConversation : .helixChipText)
            .padding(.leading, 4).padding(.trailing, 4)
            .frame(maxWidth: .infinity, minHeight: 24, maxHeight: 24)
            .background(hover || focus ? Color.helixPanelLine : .helixChip, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .task(id: source.url) {
            let image = await HelixSourceIcons.shared.image(for: source.url)
            if !Task.isCancelled { icon = image }
        }
        .focused($focus)
        .focusEffectDisabled()
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .accessibilityLabel(source.title + ", " + source.host)
        .help(source.title + "\n" + source.url.absoluteString)
        .accessibilityIdentifier("helix.source.\(source.host)\(source.url.path)")
        .accessibilityHint("Opens the source. Use the shortcut menu to copy the link.")
        .contextMenu {
            Button("Copy Link") { HelixFormat.copy(source.url.absoluteString) }
            Button("Open in Default Browser") { NSWorkspace.shared.open(source.url) }
        }
    }
}
