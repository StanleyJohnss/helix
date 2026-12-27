import SwiftUI

/// The same line counts in the conversation, the task diff and Git's file list.
struct HelixDiffStats: View {
    @Environment(\.helixType) private var type
    @Environment(\.colorSchemeContrast) private var contrast
    let change: HelixObject

    var label: String {
        if change.flag("binary") { return "Binary file" }
        let added = change.number("added"), removed = change.number("removed")
        return "\(added) \(added == 1 ? "line" : "lines") added, \(removed) \(removed == 1 ? "line" : "lines") removed"
    }

    var body: some View {
        HStack(spacing: 5) {
            if change.flag("binary") {
                Text("Binary").foregroundStyle(Color.helixMuted)
            } else {
                Text(verbatim: "+\(change.number("added"))")
                    .foregroundStyle(contrast == .increased ? Color.helixConversation : HelixStyle.current.colors.syntaxString)
                Text(verbatim: "−\(change.number("removed"))")
                    .foregroundStyle(contrast == .increased ? Color.helixConversation : HelixStyle.current.colors.syntaxRemoved)
            }
        }
        .font(type.code(11.5)).fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

@MainActor struct HelixEditCard: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let turn: HelixTurnEdits

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    heading
                    Spacer(minLength: 4)
                    actions
                }
                VStack(alignment: .leading, spacing: 8) {
                    heading
                    actions
                }
            }
            .padding(.horizontal, 6).padding(.vertical, 4)
            Divider().padding(.horizontal, 6).padding(.vertical, 5)
            ForEach(turn.preview.indices, id: \.self) { index in
                let file = turn.preview[index]
                HelixEditedFile(file: file) { show(file.string("path")) }
                    .questionControl("turn-file-" + file.string("path"))
            }
            if turn.more > 0 {
                let title = turn.more == 1 ? "Show 1 more file" : "Show \(turn.more) more files"
                Button { show() } label: {
                    HStack(spacing: 5) {
                        Text(verbatim: title)
                        HelixGlyph(.chevr, size: 12)
                    }
                    .font(type.medium(12)).foregroundStyle(Color.helixMuted)
                    .padding(.horizontal, 6).frame(height: 26).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(title)
            }
        }
        .padding(8)
        .background(Color.helixSurface, in: HelixShape(12, .continuous))
        .overlay(HelixShape(12, .continuous).strokeBorder(Color.helixComposerLine))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(turn.title)
    }

    private var heading: some View {
        HStack(spacing: 8) {
            Image(systemName: "plusminus").font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Color.helixOutput)
                .frame(width: 23, height: 23)
                .background(Color.helixTint, in: HelixShape(6, .continuous))
                .accessibilityHidden(true)
            let title = Text(turn.title).font(type.medium(13)).foregroundStyle(Color.helixConversation)
                .accessibilityHidden(true)
            let stats = HelixDiffStats(change: turn.summary)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { title; stats }
                VStack(alignment: .leading, spacing: 3) { title; stats }
            }
        }
    }

    private var actions: some View {
        HStack(spacing: 6) {
            HelixUndoTurn(session: session, turn: turn).questionControl("turn-undo")
            Button("View changes") { show() }.buttonStyle(.helixSoft)
        }
        .fixedSize()
    }

    private func show(_ path: String? = nil) {
        guard session.current, session.threadID == turn.thread else { return }
        HelixBrowserBroker.shared.openChanges(session: session, run: turn.id, path: path)
    }
}

private struct HelixEditedFile: View {
    @Environment(\.helixType) private var type
    let file: HelixObject
    /// A card is only a preview. The panel also shows status and selection.
    var selected: Bool?
    let choose: () -> Void
    @State private var hover = false

    var body: some View {
        let path = file.string("path"), from = file.string("from")
        let name = (path as NSString).lastPathComponent
        let parent = String(path.dropLast(name.count))
        let stats = HelixDiffStats(change: file)
        Button(action: choose) {
            HStack(spacing: 7) {
                HStack(spacing: 0) {
                    if !parent.isEmpty {
                        Text(verbatim: parent).truncationMode(.head).foregroundStyle(Color.helixMuted)
                    }
                    Text(verbatim: name).truncationMode(.middle).foregroundStyle(Color.helixConversation)
                        .layoutPriority(1)
                }
                .font(type.code(12)).lineLimit(1)
                Spacer(minLength: 0)
                if selected != nil {
                    Text(file.string("status").capitalized)
                        .font(.caption).foregroundStyle(Color.helixMuted).fixedSize()
                }
                stats
            }
            .padding(.horizontal, 6).frame(minHeight: 26)
            .background(selected == true ? Color.helixTint : hover ? Color.helixHover : .clear, in: HelixShape(6))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(from.isEmpty ? path : "\(from) → \(path)")
        .accessibilityLabel("\(file.string("status").capitalized) \(path), \(stats.label)")
        .accessibilityHint("Show the diff for this file")
        .accessibilityAddTraits(selected == true ? .isSelected : [])
    }
}

extension Notification.Name {
    static let helixTurnFilesChanged = Notification.Name("HelixTurnFilesChanged")
}

/// An undo changes the recorded files only. Rewind still moves chat history.
@MainActor private struct HelixUndoTurn: View {
    @ObservedObject var session: HelixSession
    let turn: HelixTurnEdits

    var body: some View {
        let key = "turn.undo-" + turn.id
        if turn.undone {
            Label("Undone", systemImage: "checkmark").font(.callout).foregroundStyle(Color.helixMuted)
        } else {
            Button {
                guard session.current, session.threadID == turn.thread,
                      session.run(id: turn.id)?.string("cwd") == turn.root else { return }
                session.request("turn.undo", turn.request, key: key) { value in
                    if let issue = turn.problem(after: value as? HelixObject ?? [:]) {
                        session.turnUndoProblem = issue
                    }
                    NotificationCenter.default.post(name: .helixTurnFilesChanged, object: turn.root)
                }
            } label: {
                HStack(spacing: 5) {
                    Text("Undo")
                    if session.working.contains(key) {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "arrow.uturn.backward").font(.system(size: 11))
                    }
                }
            }
            .buttonStyle(.helixSoft)
            .disabled(!session.connected || session.working.contains(key) || session.active != nil)
            .help(session.active == nil ? "Undo this task’s file edits in \(turn.root)" : "Wait for this task to finish before undoing file edits")
            .accessibilityLabel("Undo file edits")
        }
    }
}

@MainActor struct HelixTaskChanges: View {
    let session: HelixSession
    let turns: [HelixTurnEdits]
    let run: String?
    let path: String?
    @State private var choice: String?

    var body: some View {
        let target = choice ?? run ?? turns.first?.id
        if let turn = turns.first(where: { $0.id == target }) {
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    if turns.count == 1 {
                        Text(HelixFormat.date(turn.started)).font(.callout)
                            .foregroundStyle(Color.helixConversation).lineLimit(1)
                    } else {
                        Picker("Task", selection: Binding(get: { turn.id }, set: { choice = $0 })) {
                            ForEach(turns) { item in
                                Text(HelixFormat.date(item.started)).tag(item.id)
                            }
                        }
                        .labelsHidden().lineLimit(1).truncationMode(.middle)
                        .accessibilityLabel("Task")
                    }
                    Spacer(minLength: 0)
                    HelixUndoTurn(session: session, turn: turn).questionControl("task-undo")
                }
                .padding(.horizontal, 12).padding(.vertical, 7)
                Text(verbatim: turn.root).font(.caption).foregroundStyle(Color.helixMuted)
                    .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(turn.root)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12).padding(.bottom, 7)
                Divider()
                HelixTaskFiles(session: session, turn: turn, path: turn.id == run ? path : nil)
                    .id(turn.id)
            }
        } else if target != nil {
            HelixEmptyPage("Task no longer available", icon: "doc.text.magnifyingglass",
                           detail: "Open the task’s chat to see its edits.")
        } else {
            HelixEmptyPage("No task edits yet", icon: "checkmark.circle",
                           detail: "Files edited by a task in this chat appear here when it finishes.")
        }
    }
}

@MainActor private struct HelixTaskFiles: View {
    let session: HelixSession
    let turn: HelixTurnEdits
    let path: String?
    @State private var files: [HelixObject]?
    @State private var selected: String?
    @State private var error: String?
    @State private var retry = 0

    var body: some View {
        let list = files ?? turn.summary.rows("files")
        let current = selected ?? path ?? list.first?.string("path")
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(turn.title).font(.callout.weight(.medium))
                HelixDiffStats(change: turn.summary)
                Spacer(minLength: 0)
                if files == nil, turn.more > 0, error == nil { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 12).padding(.top, 8)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(list.indices, id: \.self) { index in
                        let file = list[index]
                        HelixEditedFile(file: file, selected: file.string("path") == current) {
                            selected = file.string("path")
                        }
                    }
                }
                .padding(.horizontal, 6)
            }
            .frame(maxHeight: min(190, CGFloat(list.count) * 26))
            .padding(.vertical, 6)
            if let error {
                HStack {
                    Text(verbatim: error).foregroundStyle(Color.helixBad).textSelection(.enabled)
                    Button("Retry") { retry += 1 }.buttonStyle(.helixSoft)
                }
                .padding(10)
            }
            Divider()
            if let file = list.first(where: { $0.string("path") == current }) {
                diff(file).id(current)
            } else if files != nil || turn.more == 0 {
                HelixEmptyPage("File no longer available", icon: "doc")
            } else {
                Spacer()
            }
        }
        .task(id: retry) {
            guard turn.more > 0 else { return }
            error = nil
            do {
                let raw = try await session.transport.send("turn.changes", turn.request)
                try Task.checkCancellation()
                guard let result = raw as? HelixObject, result.string("root") == turn.root else {
                    throw CocoaError(.coderReadCorrupt)
                }
                files = result.rows("files")
            } catch {
                if !Task.isCancelled { self.error = error.localizedDescription }
            }
        }
    }

    @ViewBuilder private func diff(_ file: HelixObject) -> some View {
        let path = file.string("path"), from = file.string("from")
        let source = HelixDiffSource(root: turn.root, label: "Task · " + HelixFormat.date(turn.started), revision: turn.id)
        Text(verbatim: from.isEmpty ? path : "\(from) → \(path)")
            .font(.caption.monospaced()).foregroundStyle(Color.helixMuted).textSelection(.enabled)
            .lineLimit(1).truncationMode(.middle).padding(.horizontal, 12).padding(.vertical, 6)
        if file.flag("binary") {
            HelixEmptyPage("Binary file", icon: "doc", detail: "There’s no text diff for this file.")
        } else {
            HelixWorkingDiff(session: session, source: source, path: path, from: from) {
                var args = turn.request
                args["path"] = path
                let result = try await session.transport.send("turn.diff", args)
                guard let reply = result as? HelixObject else { throw CocoaError(.coderReadCorrupt) }
                return reply.string("diff")
            }
        }
    }
}
