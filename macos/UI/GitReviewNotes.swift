import SwiftUI

/// Notes point at the exact excerpt that was visible when they were written.
/// A refresh can move a line or replace a patch without moving a comment.
struct HelixDiffSource: Hashable {
    let root: String
    let label: String
    let revision: String

    struct Key: Hashable {
        let source: HelixDiffSource
        let path: String
        let offset: Int
    }

    struct Point: Equatable {
        let key: Key
        let path: String
        let location: String
        let label: String
        let quote: String
    }

    func point(in file: HelixPatch.File, at index: Int) -> Point? {
        let line = file.lines[index]
        guard let number = line.hunk else { return nil }
        let hunk = file.hunks[number]
        let key = Key(source: self, path: file.path.name, offset: line.offset)
        let before = line.kind == .removed || (line.kind == .hunk && hunk.new.isEmpty)
        let path = before && !file.path.from.isEmpty ? file.path.from : file.path.name
        let range: String
        if line.kind == .hunk {
            let span = before ? hunk.old : hunk.new
            guard let last = span.last else { return nil }
            range = span.count == 1 ? "\(last)" : "\(span.lowerBound)-\(last)"
        } else {
            guard let n = line.new ?? line.old else { return nil }
            range = String(n)
        }
        let side = before ? "old" : "new"
        let place = "\(path) · \(side) \(range)"
        let start = hunk.header + 1
        let end = number + 1 < file.hunks.count ? file.hunks[number + 1].header : file.lines.count
        let rows = line.kind == .hunk ? start..<min(end, start + 12) : max(start, index - 2)..<min(end, index + 3)
        var parts = ["\(label) · \(place)", String(file.lines[hunk.header].text.prefix(240))]
        if rows.lowerBound > start { parts.append("…") }
        for i in rows {
            let row = file.lines[i]
            let limit = i == index ? 1_000 : 180
            let text = row.text.prefix(limit)
            let focus = line.kind == .hunk ? "" : (i == index ? "→ " : "  ")
            parts.append(focus + row.prefix + text + (text.endIndex < row.text.endIndex ? "…" : ""))
            if row.noNewline { parts.append("\\ No newline at end of file") }
        }
        if rows.upperBound < end { parts.append("…") }
        return Point(key: key, path: (root as NSString).appendingPathComponent(path),
                     location: "line=" + range, label: place, quote: parts.joined(separator: "\n"))
    }
}

struct HelixDiffScope: Hashable {
    let account: String
    let project: String
    let folder: String
    let thread: String?
    let worktree: HelixWorktree?
    private let primary: Bool

    @MainActor init(_ session: HelixSession, project: String, folder: String) {
        account = session.provider.string("account")
        self.project = project
        self.folder = folder
        let linked = (session.project?.recordID ?? "") == project
        thread = linked ? session.threadID : nil
        primary = linked && session.project?.string("path") == folder
        worktree = primary ? session.worktree : nil
    }

    /// The selected folder stays a project path. The service resolves the
    /// checkout and rejects a stale binding, including one just created.
    var request: HelixObject {
        var args: HelixObject = ["project": project, "folder": folder]
        if let thread { args["thread"] = thread }
        if primary { args["worktree"] = worktree?.id as Any? ?? NSNull() }
        return args
    }
}

@MainActor extension HelixSession {
    func reviewNotes(_ scope: HelixDiffScope) -> HelixDiffNotes {
        if let saved = diffNotes[scope] { return saved }
        let notes = HelixDiffNotes(scope)
        diffNotes[scope] = notes
        return notes
    }
}

@MainActor final class HelixDiffNotes: ObservableObject {
    struct Item: Identifiable, Equatable {
        let point: HelixDiffSource.Point
        var text: String
        var included = true
        var id: HelixDiffSource.Key { point.key }
    }

    let scope: HelixDiffScope
    @Published var items: [Item] = []
    @Published private(set) var sending = false
    @Published var error: String?

    init(_ scope: HelixDiffScope) { self.scope = scope }

    var selected: [Item] { items.filter { $0.included && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } }

    func text(at point: HelixDiffSource.Point) -> Binding<String> {
        Binding {
            self.items.first { $0.id == point.key }?.text ?? ""
        } set: { text in
            if let i = self.items.firstIndex(where: { $0.id == point.key }) {
                self.items[i].text = text
            } else if !text.isEmpty {
                self.items.append(Item(point: point, text: text))
            }
        }
    }

    /// Existing message context keeps the owner's words separate from quoted
    /// source and sends these notes without touching text or files being typed.
    func send(_ session: HelixSession) async {
        guard !sending, session.connected,
              scope == HelixDiffScope(session, project: scope.project, folder: scope.folder) else { return }
        let chosen = selected
        guard !chosen.isEmpty else { return }
        var places: [HelixContext] = []
        for item in chosen {
            let point = item.point
            guard item.text.count <= HelixContext.quoteLimit else {
                error = "Shorten the note on \(point.label) to \(HelixContext.quoteLimit) characters."
                return
            }
            let place = HelixContext(path: point.path, title: (point.path as NSString).lastPathComponent,
                                     at: point.location, quote: point.quote, comment: item.text)
            guard let next = HelixContext.adding(place, to: places) else {
                error = "These notes exceed one message. Select fewer notes and send the rest separately."
                return
            }
            places = next
        }
        error = nil
        if scope.thread == nil, !scope.project.isEmpty { session.newChat(in: scope.project) }
        guard let id = session.threadID, (session.project?.recordID ?? "") == scope.project,
              scope.thread == nil || scope.thread == id, session.current,
              !session.otherAccount, session.provider.string("account") == scope.account else {
            error = "Open a chat in this project with the connected account to send your notes."
            return
        }
        // Opening a project from the sidebar can switch away from this
        // panel. Move its notes to the new chat before suspending so that a
        // failed send can be retried there, even after another chat switch.
        let target = session.reviewNotes(HelixDiffScope(session, project: scope.project, folder: scope.folder))
        if target !== self {
            guard !target.sending, !target.items.contains(where: { saved in items.contains { $0.id == saved.id } }) else {
                session.failure = "This chat already has notes on these lines. The project notes haven’t been sent."
                return
            }
            target.items.append(contentsOf: items)
            items = []
        }
        target.error = nil
        target.sending = true
        defer { target.sending = false }
        do {
            if try await session.submit(id, places: places) {
                target.items.removeAll { chosen.contains($0) }
                if session.narrow && session.threadID == id { session.closePanel() }
            } else {
                target.error = "The chat isn’t ready. Your notes are still in Changes."
            }
        } catch {
            target.error = error.localizedDescription
        }
        if target !== self, session.threadID == id, let error = target.error { session.failure = error }
    }
}

@MainActor struct HelixDiffNoteBar: View {
    @EnvironmentObject private var notes: HelixDiffNotes
    @ObservedObject var session: HelixSession
    @State private var reviewing = false

    var body: some View {
        if !notes.items.isEmpty {
            Divider()
            VStack(alignment: .leading, spacing: 5) {
                if let error = notes.error {
                    Text(verbatim: error).font(.caption).foregroundStyle(Color.helixBad).textSelection(.enabled)
                }
                HStack {
                    Button { reviewing = true } label: {
                        HStack(spacing: 5) {
                            HelixGlyph(.chat, size: 15)
                            Text(notes.items.count == 1 ? "1 note" : "\(notes.items.count) notes")
                            HelixGlyph(.chevu, size: 12)
                        }
                    }
                    .buttonStyle(.plain).foregroundStyle(Color.helixAccentText)
                    .help("Edit notes and choose which to send")
                    .accessibilityIdentifier("helix.git.reviewNotes")
                    .popover(isPresented: $reviewing, arrowEdge: .top) { list.helixDismissiblePopover() }
                    Spacer(minLength: 4)
                    if notes.sending {
                        ProgressView().helixStatus("git.sending", "Sending review notes").controlSize(.small)
                    }
                    Button("Send to Chat") { Task { await notes.send(session) } }
                        .buttonStyle(.helixPrimary).controlSize(.small)
                        .help(notes.scope.thread == nil ? "Send the selected notes in a new project chat" : "Send the selected notes to Astra in this chat")
                        .disabled(!session.connected || notes.sending || notes.selected.isEmpty)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
        }
    }

    private var list: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Ask Astra").font(.headline)
                ForEach($notes.items) { $item in
                    Divider()
                    HStack(alignment: .top, spacing: 6) {
                        Toggle(isOn: $item.included) {
                            Text(verbatim: item.point.label).font(.callout.weight(.medium)).lineLimit(2).truncationMode(.middle)
                        }
                        .toggleStyle(.checkbox)
                        Spacer(minLength: 4)
                        HelixIconButton("trash", "Remove note", id: "git.removeNote.\(item.id.path).\(item.id.offset)",
                                        hint: "Removes this note from the review draft.", size: 22) {
                            let key = item.id
                            notes.items.removeAll { $0.id == key }
                        }
                    }
                    Text(verbatim: item.point.key.source.label).font(.caption).foregroundStyle(Color.helixMuted)
                    TextField("Ask Astra about this change…", text: $item.text, axis: .vertical)
                        .accessibilityIdentifier("helix.git.note.\(item.id.path).\(item.id.offset)")
                        .accessibilityLabel("Review note for " + item.point.label)
                        .textFieldStyle(.plain).lineLimit(1...5)
                        .padding(8).background(Color.helixWell, in: HelixShape(7, .continuous))
                }
            }
            .disabled(notes.sending).padding(14)
        }
        .frame(width: 340, height: min(380, 60 + CGFloat(notes.items.count) * 124))
        .background(Color.helixPopover)
    }
}
