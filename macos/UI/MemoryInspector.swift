import SwiftUI

/// Keep notes out of polling snapshots. Request just the version on screen.
@MainActor private struct MemoryReader {
    let transport: Transport
    let thread: String
    let run: String

    func fetch(_ fields: HelixObject) async throws -> HelixObject {
        var args = fields
        args["thread"] = thread
        args["run"] = run
        let result = try await transport.send("memory.history", args)
        try Task.checkCancellation()
        guard let page = result as? HelixObject, page.string("thread") == thread,
              page.string("run") == run else { throw CocoaError(.coderReadCorrupt) }
        return page
    }
}

@MainActor struct HelixMemoryInspector: View {
    @ObservedObject var session: HelixSession
    let page: HelixMemoryPage
    @ObservedObject private var drafts = HelixNoteDrafts.shared

    var body: some View {
        let context = session.snapshot.object("context_state")
        let latest = context.number("revision")
        let history = page == .history
        VStack(spacing: 0) {
            if !session.connected {
                HelixEmptyPage("Waiting for the Helix service", icon: "wifi.slash")
            } else if let thread = session.threadID, session.current, !session.composingNewChat,
                      let run = context["run"] as? String, latest > 0 || drafts.open[thread] != nil {
                let reader = MemoryReader(transport: session.transport, thread: thread, run: run)
                let version = if case let .version(value) = page { value } else { latest }
                ScrollViewReader { proxy in
                    HelixFadingScroll {
                        VStack(alignment: .leading, spacing: 20) {
                            Color.clear.frame(height: 0).id("top")
                            if !history, version == latest, let draft = drafts.open[thread] {
                                HelixNoteEditor(draft: draft) {
                                    Task {
                                        await draft.save(session, thread: thread, run: run)
                                        drafts.settle(thread, session)
                                    }
                                } close: { drafts.open[thread] = nil }
                                .onChange(of: latest, initial: true) { drafts.settle(thread, session) }
                            } else if !history {
                                MemoryNote(reader: reader, version: version, latest: latest) {
                                    session.inspector = .memory(.current)
                                } edit: { drafts.open[thread] = HelixNoteDraft($0) } undo: {
                                    _ = try await session.transport.send("memory.undo", [
                                        "thread": thread, "run": run, "base": version
                                    ])
                                    session.reload()
                                }
                                .id(version)
                            }
                            if latest > 0 { MemoryChanges(reader: reader, latest: latest, shown: history ? nil : version) { picked in
                                session.inspector = .memory(picked == latest ? .current : .version(picked))
                            }
                            .id(latest) }
                        }
                        .padding(.horizontal, 16).padding(.bottom, 24)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .onChange(of: version) { proxy.scrollTo("top", anchor: .top) }
                }
            } else {
                HelixEmptyPage("No working notes", icon: "doc.text",
                               detail: "Helix saves a version when it updates this chat’s notes or context.",
                               action: writable(context).map { thread in
                                   ("Write Notes", { drafts.open[thread] = HelixNoteDraft("") })
                               })
            }
        }
    }

    /// The chat whose first notes the user can write.
    private func writable(_ context: HelixObject) -> String? {
        session.current && !session.composingNewChat && context["run"] is String ? session.threadID : nil
    }
}

@MainActor private struct MemoryNote: View {
    let reader: MemoryReader
    let version: Int64
    let latest: Int64
    let showCurrent: () -> Void
    let edit: (String) -> Void
    let undo: () async throws -> Void
    @State private var note: String?
    /// The user wrote this version.
    @State private var mine = false
    @State private var undoing = false
    @State private var failure: String?
    @State private var retry = 0
    @State private var source = false
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text("Working notes").font(.system(size: 12, weight: .semibold)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 4)
                Text("Version \(version)").font(.system(size: 11.5)).monospacedDigit()
                    .foregroundStyle(Color.helixMuted).lineLimit(1)
                if version != latest {
                    Button("Show Latest", action: showCurrent).buttonStyle(.link).font(.system(size: 11.5))
                }
                if let note, version == latest {
                    if mine {
                        HelixIconButton("arrow.counterclockwise", "Undo your edit", id: "memory.undo",
                                        hint: "Restores the notes from before your edit.", size: 24) {
                            undoing = true
                            failure = nil
                            Task {
                                do { try await undo() } catch { failure = error.localizedDescription }
                                undoing = false
                            }
                        }
                        .disabled(undoing)
                    }
                    HelixIconButton("pencil", "Edit notes", id: "memory.edit",
                                    hint: "Opens the working notes editor.", size: 24) { edit(note) }
                }
                if let note, !note.isEmpty {
                    HelixCopyButton(text: note, label: "Copy notes")
                    HelixIconButton(source ? "eye" : "chevron.left.forwardslash.chevron.right",
                                    source ? "Preview Markdown" : "Show Markdown source", id: "memory.source",
                                    hint: "Switches between formatted notes and Markdown.", size: 24) {
                        source.toggle()
                    }
                }
            }
            .frame(minHeight: 24)
            if note != nil, let failure { Text(failure).foregroundStyle(.secondary) }
            if let note {
                if note.isEmpty {
                    Text("This version has no notes.").foregroundStyle(.secondary)
                } else if source {
                    Text(verbatim: note).font(type.code(type.monoSize))
                        .lineSpacing(3).textSelection(.enabled)
                } else {
                    HelixMarkdown(text: note, citations: [], showsCopyButton: false)
                }
            } else if let failure {
                Text(failure).foregroundStyle(.secondary)
                Button("Retry") { retry += 1 }
            } else {
                ProgressView().helixStatus("memory.loading", "Loading notes").controlSize(.small)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: retry) {
            failure = nil
            do {
                let data = try await reader.fetch(["revision": version])
                guard data.number("revision") == version, let value = data["note"] as? String else {
                    throw CocoaError(.coderReadCorrupt)
                }
                mine = data.string("operation") == "user"
                note = value
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}

@MainActor private struct MemoryChanges: View {
    let reader: MemoryReader
    let latest: Int64
    /// The version whose notes are on screen.
    let shown: Int64?
    let select: (Int64) -> Void
    @State private var versions: [HelixObject] = []
    @State private var before: Int64?
    @State private var next: Int64?
    @State private var failure: String?
    @State private var retry = 0
    @State private var loading = true
    @State private var hovered: Int64?

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 1) {
            Text("Versions").font(.system(size: 12, weight: .semibold))
                .accessibilityAddTraits(.isHeader)
                .padding(.bottom, 5)
            ForEach(versions.indices, id: \.self) { index in
                change(versions[index])
            }
            if let failure {
                Text(failure).foregroundStyle(.secondary).padding(.vertical, 12)
                Button("Retry") { retry += 1 }
            } else if loading {
                ProgressView().helixStatus("memory.history", "Loading note versions").controlSize(.small).padding(.vertical, 12)
            } else if let next {
                Button("Show Earlier Versions") { before = next }
                    .buttonStyle(.link).padding(.vertical, 10)
            }
            Text("Helix keeps every version.")
                .font(.system(size: 11.5)).foregroundStyle(Color.helixMuted)
                .padding(.top, 5)
        }
        .task(id: "\(before ?? 0)/\(retry)") {
            failure = nil
            loading = true
            defer { loading = false }
            do {
                let data = try await reader.fetch(before.map { ["before": $0] } ?? [:])
                if let before {
                    versions.removeAll { $0.number("revision") < before }
                } else {
                    versions.removeAll()
                }
                versions.append(contentsOf: data.rows("revisions"))
                next = (data["next"] as? NSNumber)?.int64Value
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }

    private func change(_ row: HelixObject) -> some View {
        let version = row.number("revision")
        let (name, icon) = action(row)
        let hidden = row.number("hidden_count"), kept = row.number("excerpt_count")
        var parts = ["Version \(version)"]
        if hidden > 0 { parts.append("\(hidden) hidden") }
        if kept > 0 { parts.append("\(kept) kept") }
        let detail = parts.joined(separator: ", ")
        return Button {
            hovered = nil
            select(version)
        } label: {
            HStack(spacing: 12) {
                HelixGlyph(icon).foregroundStyle(Color.helixMuted)
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(.system(size: 13, weight: .medium)).lineLimit(1)
                    Text(detail).font(.system(size: 12)).foregroundStyle(Color.helixMuted).lineLimit(1)
                }
                Spacer(minLength: 4)
                Text(HelixFormat.date(row.number("changed")))
                    .font(.system(size: 11.5)).monospacedDigit().foregroundStyle(Color.helixMuted).lineLimit(1)
            }
            .padding(.horizontal, 10).frame(minHeight: 42)
            .background(shown == version ? Color.helixSelection : hovered == version ? .helixHover : .clear,
                        in: HelixShape(10, .continuous))
            .helixSelectionMark(shown == version)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.horizontal, -10)
        .accessibilityAddTraits(shown == version ? .isSelected : [])
        .accessibilityIdentifier("helix.memory.revision.\(version)")
        .accessibilityHint("Shows this version of the working notes.")
        .onHover { inside in
            if inside { hovered = version }
            else if hovered == version { hovered = nil }
        }
        .onDisappear { if hovered == version { hovered = nil } }
    }

    private func action(_ row: HelixObject) -> (String, HelixIcon) {
        switch row.string("operation") {
        case "compact", "auto": return ("Compacted", .archive)
        case "user": return ("Edited by you", .edit)
        case "files": return ("Edited in workspace", .edit)
        case "undo", "restore":
            let version = row.number("restored_from")
            return (version > 0 ? "Restored version \(version)" : "Reset to original", .reset)
        default: return ("Edited notes", .memory)
        }
    }
}

/// A tab of the panel with nothing in it yet.
struct HelixEmptyPage: View {
    let title: String
    let icon: String
    let detail: String?
    let action: (title: String, run: () -> Void)?

    init(_ title: String, icon: String, detail: String? = nil, action: (title: String, run: () -> Void)? = nil) {
        self.title = title
        self.icon = icon
        self.detail = detail
        self.action = action
    }

    var body: some View {
        VStack(spacing: 6) {
            Image(systemName: icon).font(.title2).foregroundStyle(Color.helixMuted).accessibilityHidden(true)
            Text(title).font(.system(size: 13, weight: .medium)).foregroundStyle(Color.helixOutput)
            if let detail { Text(detail).font(.system(size: 12)).foregroundStyle(Color.helixMuted) }
            if let action { Button(action.title, action: action.run).buttonStyle(.helixSoft).padding(.top, 8) }
        }
        .multilineTextAlignment(.center)
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
