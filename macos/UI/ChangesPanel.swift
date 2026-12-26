import AppKit
import SwiftUI

/// Review of a project's working copy. The service owns the diff; this view
/// only lists it and asks the service to apply, discard or refresh.
@MainActor final class HelixChangesModel: ObservableObject {
    struct File: Identifiable {
        let path: String
        let status: String
        let conflict: Bool
        let runsCode: Bool
        let applicable: Bool
        let diff: String?
        let note: String?
        let digest: String
        var id: String { path }
    }

    @Published var loading = false
    @Published var loaded = false
    @Published var copy = false
    @Published var trusted = false
    @Published var original = ""
    @Published var files: [File] = []
    @Published var truncated = false
    @Published var checked: Set<String> = []
    @Published var selection: String?
    @Published var message: String?
    @Published var error: String?
    @Published var skipped: [(path: String, reason: String)] = []

    let project: String
    private let session: HelixSession
    let folder: String
    private var target: HelixObject { ["project": project, "folder": folder] }

    init(session: HelixSession, project: String, folder: String) {
        self.session = session
        self.project = project
        self.folder = folder
    }

    /// Helix created this project's folder, so tasks edit it directly and the
    /// service refuses to compare it.
    var stored: Bool {
        let root = Transport.root.resolvingSymlinksInPath().path + "/"
        return URL(fileURLWithPath: folder).resolvingSymlinksInPath().path.hasPrefix(root)
    }

    func refresh() async {
        guard !stored else { error = nil; return }
        loading = true
        defer { loading = false }
        do {
            let value = try await session.transport.send("project.changes", target)
            guard let result = value as? HelixObject else { return }
            copy = result.flag("copy")
            trusted = result.flag("trusted")
            original = result.string("original")
            truncated = result.flag("truncated")
            let old = files
            files = result.rows("files").map {
                File(path: $0.string("path"), status: $0.string("status"), conflict: $0.flag("conflict"),
                     runsCode: $0.flag("runs_code"), applicable: $0.flag("applicable"),
                     diff: $0["diff"] as? String, note: $0["note"] as? String, digest: $0.string("digest"))
            }
            let known = Set(files.map(\.path))
            // Nothing starts checked. A check survives a refresh only while the
            // file still has the digest the owner saw when checking it.
            let previous = Dictionary(uniqueKeysWithValues: old.map { ($0.path, $0.digest) })
            checked = Set(files.filter { $0.applicable && checked.contains($0.path) && previous[$0.path] == $0.digest }.map(\.path))
            if let selection, !known.contains(selection) { self.selection = nil }
            if selection == nil { selection = files.first?.path }
            loaded = true
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// Sends the digest received with the diff on screen, so the service applies
    /// exactly the version that was reviewed.
    func apply() async {
        let chosen = files.filter { checked.contains($0.path) }
        guard !chosen.isEmpty else { return }
        loading = true
        message = nil
        let payload: [HelixObject] = chosen.map { ["path": $0.path, "digest": $0.digest] }
        do {
            let value = try await session.transport.send("project.apply", target.merging(["files": payload]) { _, value in value })
            let result = value as? HelixObject ?? [:]
            let applied = result.strings("applied")
            skipped = result.rows("skipped").map { ($0.string("path"), $0.string("reason")) }
            message = applied.isEmpty ? nil : "Applied \(applied.count) \(applied.count == 1 ? "file" : "files") to the original folder."
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        loading = false
        await refresh()
    }

    func discard() async {
        loading = true
        do {
            _ = try await session.transport.send("project.discard", target)
            skipped = []
            message = "Working copy replaced with a fresh copy of the original."
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        loading = false
        await refresh()
    }

    /// Drops one file's changes from the working copy, only if it still is the
    /// version on screen.
    func discard(_ file: File) async {
        loading = true
        message = nil
        var failed: String?
        do {
            let payload: [HelixObject] = [["path": file.path, "digest": file.digest]]
            let value = try await session.transport.send("project.discard", target.merging(["files": payload]) { _, value in value })
            let result = value as? HelixObject ?? [:]
            let discarded = result.strings("discarded")
            skipped = result.rows("skipped").map { ($0.string("path"), $0.string("reason")) }
            message = discarded.isEmpty ? nil : "Discarded changes to \(discarded.joined(separator: ", "))."
        } catch {
            failed = error.localizedDescription
        }
        loading = false
        await refresh()
        if let failed { error = failed }
    }
}

@MainActor struct HelixChangesPanel: View {
    @ObservedObject var session: HelixSession
    let project: String
    @State private var selection = ""
    @AppStorage("HelixChangesView") private var view = "review"

    var body: some View {
        if let record = session.projects.first(where: { $0.recordID == project }) {
            let paths = record.folderPaths
            let folder = paths.contains(selection) ? selection : record.string("path")
            VStack(spacing: 0) {
                if paths.count > 1 {
                    Picker("Folder", selection: Binding(get: { folder }, set: { selection = $0 })) {
                        ForEach(paths, id: \.self) { path in
                            Text(verbatim: path).tag(path)
                        }
                    }
                    .lineLimit(1).truncationMode(.middle)
                    .padding(.horizontal, 12).padding(.top, 8)
                }
                HelixSegments(items: [("review", "Review", nil), ("git", "Git", nil)], selection: $view, fill: true)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                if view == "git" {
                    HelixGitPanel(session: session, project: project, folder: folder).id(folder)
                } else {
                    // Keep a review, including checked digests, local to this folder.
                    HelixFolderChanges(session: session, project: project, folder: folder).id(folder)
                }
            }
        }
    }
}

@MainActor private struct HelixFolderChanges: View {
    @Environment(\.helixType) private var type
    @Environment(\.colorSchemeContrast) private var contrast
    @ObservedObject var session: HelixSession
    @StateObject private var model: HelixChangesModel
    @State private var confirmDiscard = false
    @State private var discarding: HelixChangesModel.File?

    init(session: HelixSession, project: String, folder: String) {
        self.session = session
        _model = StateObject(wrappedValue: HelixChangesModel(session: session, project: project, folder: folder))
    }

    private var projectRecord: HelixObject? { session.projects.first { $0.recordID == model.project } }
    private var snapshotCopy: Bool { projectRecord?.flag("copy") == true }
    private var snapshotTrusted: Bool { projectRecord?.flag("trusted") == true }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let error = model.error {
                Text(error).foregroundStyle(Color.helixBad).font(.callout).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                Divider()
            }
            content
        }
        .task(id: model.project) { await model.refresh() }
        // A trust change or a new copy alters what is reviewable; follow the snapshot.
        .onChange(of: snapshotCopy) { Task { await model.refresh() } }
        .onChange(of: snapshotTrusted) { Task { await model.refresh() } }
        .confirmationDialog("Discard all changes?", isPresented: $confirmDiscard, titleVisibility: .visible) {
            Button("Discard All", role: .destructive) { Task { await model.discard() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The working copy is replaced with a fresh copy of the original folder. Every change in it is lost. The original folder is not touched.")
        }
        .confirmationDialog("Discard changes to this file?", isPresented: Binding(
            get: { discarding != nil }, set: { if !$0 { discarding = nil } }
        ), titleVisibility: .visible, presenting: discarding) { file in
            Button("Discard", role: .destructive) { Task { await model.discard(file) } }
            Button("Cancel", role: .cancel) {}
        } message: { file in
            Text(verbatim: "\(file.path) returns to the version the working copy was made from. Its changes here are lost. The original folder is not touched.")
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(projectRecord?.string("name") ?? "Project").font(.callout.weight(.medium)).lineLimit(1)
                if !model.original.isEmpty {
                    Text(verbatim: model.original).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(model.original)
                }
            }
            Spacer(minLength: 0)
            if model.loading { ProgressView().controlSize(.small) }
            Button("Review…") {
                let main = projectRecord?.string("path") == model.folder
                session.startReview(project: model.project, folder: main ? nil : model.folder)
            }
            .buttonStyle(.helixSoft).disabled(!session.connected)
            .help("Have a new agent look for defects in the changes")
            if !model.stored {
                HelixIconButton("arrow.clockwise", "Refresh", size: 25) { Task { await model.refresh() } }
                    .disabled(model.loading || !session.connected)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    @ViewBuilder private var content: some View {
        if model.stored {
            inPlace("Tasks edit this folder directly in Helix.")
        } else if !model.loaded {
            if model.error == nil { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            else { Spacer() }
        } else if !model.copy {
            if model.trusted {
                inPlace("Tasks edit the original folder directly, so there is nothing to review here.")
            } else {
                HelixEmptyPage("No working copy", icon: "folder",
                               detail: "Changes appear here once a task has edited this project.")
            }
        } else if model.files.isEmpty {
            VStack(spacing: 10) {
                HelixEmptyPage("No changes", icon: "checkmark.circle")
                notices
            }
            .padding(.bottom, 12)
        } else {
            VStack(spacing: 0) {
                list
                Divider()
                diff
                Divider()
                footer
            }
        }
    }

    private func inPlace(_ note: String) -> some View {
        HelixEmptyPage("This folder works in place", icon: "folder", detail: note)
    }

    private var list: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(model.files) { file in row(file) }
            }
            .padding(.vertical, 4)
        }
        .frame(maxHeight: 210)
    }

    private func row(_ file: HelixChangesModel.File) -> some View {
        let selected = model.selection == file.path
        return HStack(alignment: .top, spacing: 8) {
            Toggle("Apply \(file.path)", isOn: Binding(
                get: { model.checked.contains(file.path) },
                set: { if $0 { model.checked.insert(file.path) } else { model.checked.remove(file.path) } }
            ))
            .toggleStyle(.checkbox).labelsHidden().disabled(!file.applicable).padding(.top, 1)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(verbatim: file.path).font(type.code(12)).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                    badge(file.status)
                }
                if file.conflict { warning("Changed in the original since the copy was made", "exclamationmark.arrow.triangle.2.circlepath") }
                if file.runsCode {
                    warning("This file can run code, e.g. git hooks, build scripts, .envrc — review carefully", "exclamationmark.triangle.fill")
                }
                if !file.applicable, let note = file.note, !note.isEmpty { warning(note, "info.circle") }
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 5)
        .background(selected ? Color.helixTint : .clear)
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { open(file) }
        .onTapGesture { model.selection = file.path }
        .contextMenu {
            Button("Open in Panel") { open(file) }
            Divider()
            Button("Discard…", role: .destructive) { discarding = file }
                .disabled(model.loading || !session.connected)
        }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Open in Panel") { open(file) }
    }

    private func open(_ file: HelixChangesModel.File) {
        let path = (model.folder as NSString).appendingPathComponent(file.path)
        HelixBrowserBroker.shared.openDocument(HelixDocumentAddress(path: path))
    }

    private func badge(_ status: String) -> some View {
        let title: String
        switch status {
        case "added": title = "Added"
        case "modified": title = "Modified"
        case "deleted": title = "Deleted"
        case "mode": title = "Mode"
        case "symlink": title = "Symlink"
        case "binary": title = "Binary"
        default: title = status.capitalized
        }
        return Text(title).font(.caption2.weight(.medium)).foregroundStyle(Color.helixChipText)
            .padding(.horizontal, 6).padding(.vertical, 1).background(Color.helixChip, in: Capsule())
    }

    private func warning(_ text: String, _ symbol: String) -> some View {
        Label { Text(text).fixedSize(horizontal: false, vertical: true) } icon: { Image(systemName: symbol) }
            .font(.caption).foregroundStyle(Color.helixAmber)
    }

    @ViewBuilder private var diff: some View {
        if let file = model.files.first(where: { $0.path == model.selection }) {
            HStack {
                Text(verbatim: file.path).font(type.code(11)).foregroundStyle(.secondary)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 8)
                Button("Discard…") { discarding = file }
                    .buttonStyle(.helixSoft)
                    .disabled(model.loading || !session.connected)
            }
            .padding(.horizontal, 12).padding(.vertical, 4)
            if let text = file.diff, !text.isEmpty {
                GeometryReader { area in
                    ScrollView([.vertical, .horizontal]) {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(text.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
                                Text(verbatim: String(line)).font(type.code(11))
                                    .foregroundStyle(Self.color(for: line))
                                    .padding(.horizontal, 8)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .background(contrast == .increased ? .clear : Self.background(for: line))
                            }
                        }
                        .textSelection(.enabled)
                        .padding(.vertical, 4)
                        // A short diff starts at the top left instead of the center.
                        .frame(minWidth: area.size.width, minHeight: area.size.height, alignment: .topLeading)
                    }
                }
                .background(Color.helixWell)
                .frame(maxHeight: .infinity)
            } else {
                Text(file.note ?? "No text diff for this file.").font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center).padding(12)
            }
        } else {
            Spacer()
        }
    }

    private static func color(for line: Substring) -> Color {
        if line.hasPrefix("+++") || line.hasPrefix("---") { return .helixMuted }
        let colors = HelixStyle.current.colors
        if line.hasPrefix("+") { return colors.syntaxString }
        if line.hasPrefix("-") { return colors.syntaxRemoved }
        if line.hasPrefix("@@") { return colors.syntaxName }
        return Color.helixOutput
    }

    private static func background(for line: Substring) -> Color {
        if line.hasPrefix("+++") || line.hasPrefix("---") { return .clear }
        if line.hasPrefix("+") || line.hasPrefix("-") { return color(for: line).opacity(0.06) }
        return .clear
    }

    @ViewBuilder private var notices: some View {
        if let message = model.message { Text(message).font(.callout).foregroundStyle(.secondary).padding(.horizontal, 12) }
        if !model.skipped.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                Text("Skipped").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                ForEach(Array(model.skipped.enumerated()), id: \.offset) { _, item in
                    Text(verbatim: "\(item.path): \(item.reason)").font(.caption).foregroundStyle(Color.helixAmber)
                        .textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12)
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            notices
            if model.truncated {
                Text("The list is truncated. Apply these files, then refresh to see the rest.")
                    .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 12)
            }
            HStack {
                Button("Discard All…", role: .destructive) { confirmDiscard = true }
                Spacer()
                Button("Apply Selected") { Task { await model.apply() } }
                    .buttonStyle(.helixPrimary)
                    .disabled(model.checked.isEmpty)
            }
            .disabled(model.loading || !session.connected)
            .padding(.horizontal, 12)
        }
        .padding(.vertical, 10)
    }
}
