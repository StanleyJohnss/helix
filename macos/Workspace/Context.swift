import SwiftUI

/// A file that went with a message. Old messages kept only its name.
struct HelixSentFile: Equatable {
    let name: String
    let path: String?

    static func list(_ files: [String], paths: [String]) -> [HelixSentFile] {
        files.indices.map { index in
            let file = files[index]
            let path = paths.indices.contains(index) ? paths[index] : file
            return HelixSentFile(name: (file as NSString).lastPathComponent, path: path.hasPrefix("/") ? path : nil)
        }
    }
}

/// A place the user points at in a message: a chip in the composer and the
/// transcript, sent to the service as `context`.
struct HelixContext: Codable, Equatable, Identifiable {
    var key = UUID().uuidString
    var path: String?
    var url: String?
    var title = ""
    var at = ""
    var quote: String?
    var comment: String?
    var commentID: String?
    /// A picture of a selected area. It travels with the files, not the context.
    var image: String?

    var id: String { key }

    static let limit = 32
    static let bytes = 128 * 1024
    static let quoteLimit = 4000

    init(path: String? = nil, url: String? = nil, title: String, at: String, quote: String? = nil,
         comment: String? = nil, commentID: String? = nil, image: String? = nil) {
        self.path = path
        self.url = url
        self.title = String(title.prefix(300))
        self.at = String(at.prefix(1000))
        self.quote = quote.flatMap { $0.isEmpty ? nil : String($0.prefix(Self.quoteLimit)) }
        self.comment = comment.flatMap { $0.isEmpty ? nil : String($0.prefix(Self.quoteLimit)) }
        self.commentID = commentID
        self.image = image
    }

    /// From the service or a stored message.
    init?(_ object: [String: Any]) {
        let path = object["path"] as? String, url = object["url"] as? String
        guard path != nil || url != nil else { return nil }
        self.init(path: path, url: url, title: object["title"] as? String ?? "", at: object["at"] as? String ?? "",
                  quote: object["quote"] as? String, comment: object["comment"] as? String,
                  commentID: object["id"] as? String)
    }

    var wire: [String: Any] {
        var value: [String: Any] = ["title": title, "at": at]
        value["path"] = path
        value["url"] = url
        value["quote"] = quote
        value["comment"] = comment
        value["id"] = commentID
        return value
    }

    /// Nil when the addition would break the service's limits.
    static func adding(_ item: HelixContext, to list: [HelixContext]) -> [HelixContext]? {
        if list.contains(where: { $0.path == item.path && $0.url == item.url && $0.at == item.at
            && $0.quote == item.quote && $0.comment == item.comment }) { return list }
        let next = list + [item]
        guard next.count <= limit,
              let data = try? JSONSerialization.data(withJSONObject: next.map(\.wire)), data.count <= bytes else { return nil }
        return next
    }

    var place: String {
        let label = HelixLocation(at).label
        return label.isEmpty && url != nil ? URL(string: url!)?.host ?? "" : label
    }

    var words: String {
        let source = comment ?? quote ?? HelixLocation(at).text ?? ""
        let words = source.split(whereSeparator: \.isWhitespace).prefix(6).joined(separator: " ")
        return words.count > 48 ? String(words.prefix(48)) + "…" : words
    }

    var name: String {
        if !title.isEmpty { return title }
        return path.map { ($0 as NSString).lastPathComponent } ?? url ?? "Selection"
    }

    var icon: String { path.map(HelixDocumentKind.icon) ?? "globe" }
}

struct HelixContextChip: View {
    let item: HelixContext
    let open: () -> Void
    var remove: (() -> Void)?

    private var summary: String { [item.name, item.place, item.words].filter { !$0.isEmpty }.joined(separator: ", ") }

    var body: some View {
        HStack(spacing: 4) {
            Button(action: open) {
                HStack(spacing: 6) {
                    HelixGlyph(item.icon, size: 13).foregroundStyle(Color.helixMuted)
                    Text(verbatim: item.name).lineLimit(1).truncationMode(.middle).frame(maxWidth: 150).fixedSize()
                    if !item.place.isEmpty {
                        Text(verbatim: item.place).foregroundStyle(Color.helixMuted).lineLimit(1).fixedSize()
                    }
                    if !item.words.isEmpty {
                        Text(verbatim: "“\(item.words)”").foregroundStyle(Color.helixMuted).lineLimit(1)
                            .frame(maxWidth: 140, alignment: .leading)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help([item.quote, item.comment].compactMap { $0 }.joined(separator: "\n\n"))
            .accessibilityLabel("Open " + summary)
            if let remove { HelixIconButton("xmark", "Remove " + item.name, id: "context.remove.\(item.id)",
                                            hint: "Removes this reference from the draft.",
                                            size: 22, glyphSize: 11, action: remove) }
        }
        .font(.system(size: 12))
        .foregroundStyle(Color.helixConversation)
        .padding(.leading, 9).padding(.trailing, remove == nil ? 9 : 3)
        .frame(height: 28)
        .background(Color.helixTint, in: HelixShape(8))
    }
}
