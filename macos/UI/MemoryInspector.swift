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
    @State private var openedHistory = false

    var body: some View {
        let context = session.snapshot.object("context_state")
        let latest = context.number("revision")
        let history = page == .history
        VStack(spacing: 0) {
            Picker("Working memory", selection: Binding(
                get: { history },
                set: { session.inspector = .memory($0 ? .history : .current) }
            )) {
                Text("memory.md").tag(false)
                Text("Version history").tag(true)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(14)

            if !session.connected {
                empty("Waiting for the Helix service", icon: "wifi.slash")
            } else if let thread = session.threadID, session.current, !session.composingNewChat,
                      let run = context["run"] as? String, latest > 0 {
                let reader = MemoryReader(transport: session.transport, thread: thread, run: run)
                ZStack(alignment: .top) {
                    // Retain the reading position when returning from an old version.
                    if openedHistory || history {
                        MemoryVersions(reader: reader, latest: latest) { version in
                            session.inspector = .memory(version == latest ? .current : .version(version))
                        }
                        .id(latest)
                        .opacity(history ? 1 : 0)
                        .accessibilityHidden(!history)
                        .allowsHitTesting(history)
                        .disabled(!history)
                        .onAppear { openedHistory = true }
                    }
                    if !history {
                        let version = if case let .version(value) = page { value } else { latest }
                        MemoryNote(reader: reader, version: version, latest: latest) {
                            session.inspector = .memory(.current)
                        }
                        .id(version)
                    }
                }
            } else {
                empty(history ? "No versions yet" : "No working notes yet",
                      icon: history ? "clock.arrow.circlepath" : "doc.text",
                      detail: "Helix saves a version when it updates this chat’s notes or context.")
            }
        }
    }

    private func empty(_ title: String, icon: String, detail: String? = nil) -> some View {
        VStack(spacing: 9) {
            Image(systemName: icon).font(.title).foregroundStyle(.secondary)
            Text(title).font(.headline)
            if let detail { Text(detail).foregroundStyle(.secondary) }
        }
        .multilineTextAlignment(.center)
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

@MainActor private struct MemoryNote: View {
    let reader: MemoryReader
    let version: Int64
    let latest: Int64
    let showCurrent: () -> Void
    @State private var note: String?
    @State private var failure: String?
    @State private var retry = 0
    @State private var source = false
    @Environment(\.helixType) private var type

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 6) {
                    Text("Version \(version)").fontWeight(.medium)
                    if version == latest {
                        Text("· Current").foregroundStyle(.secondary)
                    } else {
                        Button("Show Latest", action: showCurrent).buttonStyle(.link)
                    }
                    Spacer()
                    if let note, !note.isEmpty {
                        HelixCopyButton(text: note, label: "Copy notes")
                        HelixIconButton(source ? "eye" : "chevron.left.forwardslash.chevron.right",
                                        source ? "Preview Markdown" : "Show Markdown source", size: 24) {
                            source.toggle()
                        }
                    }
                }
                .font(.callout)
                if let note {
                    if note.isEmpty {
                        Text("This version has no notes.").foregroundStyle(.secondary)
                    } else if source {
                        Text(verbatim: note).font(.system(size: type.monoSize, design: .monospaced))
                            .lineSpacing(3).textSelection(.enabled)
                    } else {
                        HelixMarkdown(text: note, citations: [], showsCopyButton: false)
                    }
                } else if let failure {
                    Text(failure).foregroundStyle(.secondary)
                    Button("Retry") { retry += 1 }
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 18).padding(.bottom, 20)
        }
        .task(id: retry) {
            failure = nil
            do {
                let data = try await reader.fetch(["revision": version])
                guard data.number("revision") == version, let value = data["note"] as? String else {
                    throw CocoaError(.coderReadCorrupt)
                }
                note = value
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}

@MainActor private struct MemoryVersions: View {
    let reader: MemoryReader
    let latest: Int64
    let select: (Int64) -> Void
    @State private var versions: [HelixObject] = []
    @State private var before: Int64?
    @State private var next: Int64?
    @State private var failure: String?
    @State private var retry = 0
    @State private var loading = true
    @State private var hovered: Int64?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(versions.indices, id: \.self) { index in
                    let row = versions[index]
                    let version = row.number("revision")
                    Button {
                        hovered = nil
                        select(version)
                    } label: {
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(spacing: 5) {
                                    Text("Version \(version)").fontWeight(.medium)
                                    if version == latest { Text("· Current").foregroundStyle(.secondary) }
                                }
                                Text("\(action(row)) · \(HelixFormat.date(row.number("changed")))")
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.right").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        }
                        .padding(.horizontal, 8).padding(.vertical, 10)
                        .background(hovered == version ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 8))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .onHover { inside in
                        if inside { hovered = version }
                        else if hovered == version { hovered = nil }
                    }
                    .onDisappear { if hovered == version { hovered = nil } }
                    Divider().padding(.horizontal, 8)
                }
                if let failure {
                    Text(failure).foregroundStyle(.secondary).padding(.vertical, 12)
                    Button("Retry") { retry += 1 }
                } else if loading {
                    ProgressView().controlSize(.small).padding(.vertical, 12)
                } else if let next {
                    Button("Show Earlier Versions") { before = next }
                        .buttonStyle(.link).padding(.vertical, 14)
                }
            }
            .padding(.horizontal, 10).padding(.bottom, 20)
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

    private func action(_ row: HelixObject) -> String {
        switch row.string("operation") {
        case "compact": return "Compacted"
        case "files": return "Edited in workspace"
        case "undo", "restore":
            let version = row.number("restored_from")
            return version > 0 ? "Restored version \(version)" : "Reset to original"
        default: return "Edited"
        }
    }
}
