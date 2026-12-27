import AppKit
import SwiftUI

/// The message a rewind returns the chat to.
struct HelixRewindTarget: Identifiable {
    let thread: String
    let event: Int64
    var id: String { "\(thread)-\(event)" }
}

/// What an undo could not put back, kept on the session because the chat it
/// came from may be gone.
struct HelixRewindReport {
    let conflicts: [String]
    let kept: String?
}

/// "Rewind…" on a message that started a turn.
@MainActor enum HelixRewindAction {
    /// Only the first message of a root turn can be rewound to.
    static func handler(session: HelixSession, row: HelixRow) -> (() -> Void)? {
        guard row.id.hasPrefix("prompt-"), !session.runs.contains(where: { $0.flag("scheduled") }) else { return nil }
        let event = row.record.number("id")
        return { [weak session] in
            guard let session, let thread = session.threadID, session.connected else { return }
            session.rewindTarget = HelixRewindTarget(thread: thread, event: event)
        }
    }
}

/// Shown on hover. Keyboard focus and VoiceOver reach it while hidden.
struct HelixRewindButton: View {
    @Environment(\.helixType) private var type
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    let visible: Bool
    let action: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        Button("Rewind…", action: action)
            .buttonStyle(.plain)
            .font(type.regular(11.5)).foregroundStyle(Color.helixMuted)
            .focused($focused)
            .opacity(visible || focused || voiceOver ? 1 : 0)
            .help("Return the chat to before this message")
            .accessibilityIdentifier("helix.chat.rewind")
            .accessibilityHint("Opens a preview before you rewind.")
    }
}

struct HelixRewindSheet: View {
    @Environment(\.helixType) private var type
    @Environment(\.dismiss) private var dismiss
    @ObservedObject var session: HelixSession
    let target: HelixRewindTarget
    @State private var preview: HelixObject?
    @State private var result: HelixObject?
    @State private var restore = false
    @State private var working = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(result == nil ? "Rewind this chat?" : "Rewound").font(type.heading(18))
                .accessibilityAddTraits(.isHeader)
            if let result {
                report(result)
            } else if let preview {
                ScrollView { details(preview).frame(maxWidth: .infinity, alignment: .leading) }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(maxHeight: 380)
            } else if error == nil {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 60)
                    .accessibilityLabel("Loading rewind preview")
            }
            if let error {
                Text(verbatim: error).font(.callout).foregroundStyle(Color.helixBad)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if working && preview != nil {
                    ProgressView().helixStatus("rewind.applying", "Rewinding chat").controlSize(.small)
                }
                Spacer()
                if result != nil {
                    Button("Done") { dismiss() }.buttonStyle(.helixPrimary).keyboardShortcut(.defaultAction)
                        .accessibilityIdentifier("helix.rewind.done")
                        .background(HelixEscapeKey(enabled: true) { dismiss() })
                } else {
                    Button("Cancel") { dismiss() }.buttonStyle(.helixSoft).keyboardShortcut(.cancelAction)
                        .accessibilityIdentifier("helix.rewind.cancel")
                        .disabled(working)
                    Button("Rewind") { apply() }.buttonStyle(.helixPrimary)
                        .accessibilityIdentifier("helix.rewind.apply")
                        .accessibilityHint("Applies the changes listed in the preview.")
                        .disabled(working || preview == nil || preview?["blocked"] is String || !session.connected)
                }
            }
        }
        .foregroundStyle(Color.helixConversation)
        .padding(20)
        .frame(width: 460)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.dialog.rewind")
        .accessibilityAddTraits(.isModal)
        .interactiveDismissDisabled(working && preview != nil)
        .task { await load() }
    }

    private func details(_ preview: HelixObject) -> some View {
        let turns = preview.number("turns")
        let files = preview.rows("files")
        let note = preview.string("files_note")
        let effects = preview.rows("effects")
        return VStack(alignment: .leading, spacing: 10) {
            if let blocked = preview["blocked"] as? String {
                Label(blocked, systemImage: "exclamationmark.triangle").foregroundStyle(Color.helixAmber)
            }
            text("\(turns) \(turns == 1 ? "turn moves" : "turns move") to a separate chat marked “(before rewind)”. This chat returns to the state before the message.")
            Toggle("Also restore project files", isOn: $restore)
                .toggleStyle(.checkbox).disabled(files.isEmpty || working)
            if !note.isEmpty {
                text(note).foregroundStyle(Color.helixMuted)
            } else if files.isEmpty {
                text("No files differ from the state before the message.").foregroundStyle(Color.helixMuted)
            }
            if !files.isEmpty {
                text((restore ? "These files change" : "Files that would change")
                     + ". The difference includes edits made by you and others since then.")
                    .foregroundStyle(Color.helixMuted)
                LazyVStack(alignment: .leading, spacing: 3) {
                    ForEach(files.indices, id: \.self) { index in
                        HStack(spacing: 8) {
                            Text(verbatim: files[index].string("path")).font(.callout.monospaced())
                                .lineLimit(1).truncationMode(.middle)
                            Spacer(minLength: 4)
                            Text(Self.meaning(files[index].string("change"))).font(type.regular(11))
                                .foregroundStyle(Color.helixMuted).fixedSize()
                        }
                    }
                }
                .opacity(restore ? 1 : 0.6)
            }
            Text("Cannot be undone").font(type.medium(13))
            ForEach(effects.indices, id: \.self) { index in
                let effect = effects[index]
                text("• \(effect.number("count")) × \(effect.string("kind")) (\(effect.string("outcome")))")
            }
            text("Sent mail, web actions, changes to files outside the project folder, background processes and Git history stay as they are.")
                .foregroundStyle(Color.helixMuted)
        }
        .font(type.regular(13))
    }

    private static func meaning(_ change: String) -> String {
        switch change {
        case "modified": "Returns to earlier content"
        case "deleted": "Will be removed"
        case "recreated": "Will be brought back"
        default: change
        }
    }

    private func report(_ result: HelixObject) -> some View {
        let restored = result.strings("files").count
        let conflicts = result.strings("conflicts")
        let errors = (result["errors"] as? [Any] ?? []).map(Self.describe)
        return ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                text("The later turns are in a separate chat.")
                if restore { text("\(restored) \(restored == 1 ? "file" : "files") restored.") }
                if !conflicts.isEmpty {
                    Text("Conflicts, check these files").font(type.medium(13)).foregroundStyle(Color.helixAmber)
                    ForEach(conflicts, id: \.self) { Text(verbatim: $0).font(.callout.monospaced()) }
                }
                if !errors.isEmpty {
                    Text("Errors").font(type.medium(13)).foregroundStyle(Color.helixBad)
                    ForEach(errors.indices, id: \.self) { Text(verbatim: errors[$0]).font(.callout) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .textSelection(.enabled)
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: 300)
        .font(type.regular(13))
    }

    private static func describe(_ error: Any) -> String {
        guard let object = error as? HelixObject else { return "\(error)" }
        return [object.string("path").isEmpty ? object.string("file") : object.string("path"), object.string("error")].filter { !$0.isEmpty }.joined(separator: ": ")
    }

    private func text(_ value: String) -> some View {
        Text(verbatim: value).fixedSize(horizontal: false, vertical: true)
    }

    private func load() async {
        do {
            let value = try await session.transport.send("rewind.preview", ["thread": target.thread, "event": target.event])
            preview = value as? HelixObject
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func apply() {
        working = true
        error = nil
        let files = restore
        Task {
            do {
                let value = try await session.transport.send("rewind.apply", [
                    "thread": target.thread, "event": target.event, "files": files
                ]) as? HelixObject ?? [:]
                session.reload()
                if value.strings("conflicts").isEmpty && (value["errors"] as? [Any] ?? []).isEmpty {
                    dismiss()
                } else {
                    result = value
                }
            } catch {
                self.error = error.localizedDescription
                session.reload()
            }
            working = false
        }
    }
}

/// Says that the chat on screen was rewound, with a way back.
struct HelixRewindBanner: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    @AppStorage("helix.dismissedRewinds") private var dismissed = ""
    @State private var working = false

    var body: some View {
        VStack(spacing: 0) {
            if session.current, !session.composingNewChat, let rewind = session.snapshot["rewind"] as? HelixObject,
               !dismissed.split(separator: ",").contains(Substring(rewind.recordID + "@" + threadID)) {
                banner(rewind)
            }
        }
        .alert("Rewind undone", isPresented: Binding(
            get: { session.rewindReport != nil }, set: { if !$0 { session.rewindReport = nil } }
        ), presenting: session.rewindReport) { report in
            if let kept = report.kept {
                Button("Open Newer Turns") { session.show(.chat(kept)) }
            }
            Button("OK", role: .cancel) {}
        } message: { report in
            let conflicts = report.conflicts.isEmpty ? ""
                : "These files have conflicts and need checking:\n" + report.conflicts.joined(separator: "\n")
            let kept = report.kept == nil ? "" : "Turns made after the rewind were kept in a separate chat."
            Text(verbatim: [conflicts, kept].filter { !$0.isEmpty }.joined(separator: "\n\n"))
        }
    }

    private func banner(_ rewind: HelixObject) -> some View {
        let turns = rewind.number("turns")
        let noun = turns == 1 ? "turn" : "turns"
        let branch = rewind.string("branch") == threadID
        let conflicts = (rewind["conflicts"] as? [Any])?.count ?? 0
        let title = branch ? "\(turns) \(noun) set aside by a rewind" : "Rewound \(turns) \(noun)"
        return HStack(spacing: 8) {
            HelixGlyph(.reset).foregroundStyle(Color.helixMuted)
            Text(verbatim: title).lineLimit(1)
            if conflicts > 0 {
                Text("\(conflicts) file \(conflicts == 1 ? "conflict" : "conflicts")")
                    .foregroundStyle(Color.helixAmber).fixedSize()
            }
            Spacer(minLength: 4)
            if working {
                ProgressView().helixStatus("rewind.undoing", "Undoing rewind").controlSize(.mini)
            }
            Button("Undo") { undo(rewind.recordID) }.buttonStyle(.helixSoft)
                .disabled(working || !session.connected)
            HelixIconButton("xmark", "Dismiss", id: "rewind.dismiss",
                            hint: "Closes the rewind notice.", size: 22) {
                dismissed += (dismissed.isEmpty ? "" : ",") + rewind.recordID + "@" + threadID
            }
        }
        .font(type.regular(12.5))
        .foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 11).padding(.vertical, 4)
        .background(Color.helixSurface, in: HelixShape(12, .continuous))
        .overlay(HelixShape(12, .continuous).strokeBorder(Color.helixLine))
        .frame(maxWidth: 744)
        .padding(.horizontal, 20).padding(.top, 4)
    }

    private func undo(_ id: String) {
        working = true
        Task {
            do {
                let value = try await session.transport.send("rewind.undo", ["id": id]) as? HelixObject ?? [:]
                let thread = value.string("thread")
                if !thread.isEmpty && thread != session.threadID { session.show(.chat(thread)) }
                session.reload()
                let report = HelixRewindReport(conflicts: value.strings("conflicts"), kept: value["kept"] as? String)
                if !report.conflicts.isEmpty || report.kept != nil { session.rewindReport = report }
            } catch {
                session.failure = error.localizedDescription
                session.reload()
            }
            working = false
        }
    }
}
