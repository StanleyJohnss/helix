import SwiftUI

/// Detail navigation owns potentially large patches. Leaving the view releases
/// them, while the folder model keeps only status, unsent text and running work.
@MainActor struct HelixGitPreview: View {
    let session: HelixSession
    @ObservedObject var model: HelixGitModel
    let target: HelixGitTarget
    let refresh: Int
    let back: () -> Void
    @Environment(\.helixType) private var type

    private struct Document {
        let source: HelixDiffSource
        let patch: HelixPatch
        let paths: [HelixPatch.Path]
        let pull: HelixObject?
        let notice: String
        let editable: Bool
    }

    @State private var document: Document?
    @State private var failure: String?
    @State private var index = 0
    @State private var changing = false
    @State private var reading = false
    @State private var reload = 0
    @State private var showDescription = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 5) {
                HelixIconButton("chevron.left", "Back to " + target.page.rawValue, id: "git.back",
                                hint: "Returns to the previous Git view.", size: 23, action: back)
                Text(verbatim: target.label).font(type.medium(12.5))
                    .lineLimit(2).truncationMode(.middle).help(target.label)
                Spacer(minLength: 4)
                if reading {
                    ProgressView().helixStatus("git.preview", "Loading changes").controlSize(.small)
                }
                if case .file(_, let staged) = target {
                    Text(staged ? "Staged" : "Not staged").font(type.regular(11)).foregroundStyle(Color.helixMuted)
                }
            }
            .padding(.horizontal, 8).padding(.bottom, 6)
            Divider()
            if let failure {
                Text(verbatim: failure).textSelection(.enabled).font(.callout)
                    .foregroundStyle(Color.helixBad).padding(12)
            } else if let document {
                preview(document)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .task(id: [refresh, reload]) { await load() }
    }

    private func load() async {
        reading = true
        failure = nil
        defer { if !Task.isCancelled { reading = false } }
        do {
            let (op, args) = target.request()
            let root = model.root
            let reply = try await model.ask(op, args)
            try Task.checkCancellation()
            let raw = reply.string("patch")
            let paths: [HelixPatch.Path]
            if case .file(let path, _) = target {
                let name = HelixPatch.Path(name: path, from: reply.string("from"))
                // A change of type can produce a deletion and a creation for
                // one path. These patches are read-only in the service.
                let count = reply.flag("actionable") ? 1 : raw.components(separatedBy: "\ndiff --git ").count
                paths = Array(repeating: name, count: count)
            } else {
                paths = reply.rows("files").map { HelixPatch.Path(name: $0.string("path"), from: $0.string("from")) }
            }
            let patch = try await HelixPatch.read(raw, paths: paths)
            try Task.checkCancellation()
            guard root == model.root else { back(); return }
            if !paths.indices.contains(index) { index = 0 }
            document = Document(source: target.source(root: root, branch: model.branch, reply: reply), patch: patch, paths: paths,
                                pull: reply["pr"] as? HelixObject,
                                notice: reply.string("reason", reply.string("note")), editable: reply.flag("actionable"))
        } catch {
            if !Task.isCancelled { failure = error.localizedDescription }
        }
    }

    @ViewBuilder private func preview(_ data: Document) -> some View {
        if let pull = data.pull { description(pull) }
        if !data.notice.isEmpty {
            Text(verbatim: data.notice).font(.caption).foregroundStyle(Color.helixMuted)
                .textSelection(.enabled).padding(.horizontal, 12).padding(.vertical, 6)
        }
        if !data.paths.isEmpty, target.page != .files || data.paths.count > 1 {
            HStack(spacing: 6) {
                Picker("Changed file", selection: $index) {
                    ForEach(data.paths.indices, id: \.self) { i in
                        Text(verbatim: data.paths[i].name).tag(i)
                    }
                }
                .labelsHidden().lineLimit(1).truncationMode(.middle)
                .accessibilityLabel("Changed file")
                .accessibilityIdentifier("helix.git.changedFile")
                .accessibilityHint("Shows the diff for the selected file.")
                if data.paths.count > 1 {
                    Text("\(index + 1)/\(data.paths.count)").font(.caption.monospacedDigit())
                        .foregroundStyle(Color.helixMuted)
                    HelixIconButton("chevron.left", "Previous file", id: "git.previousFile",
                                    hint: "Shows the preceding file in this review.",
                                    size: 22) { index -= 1 }.disabled(index == 0)
                    HelixIconButton("chevron.right", "Next file", id: "git.nextFile",
                                    hint: "Shows the following file in this review.",
                                    size: 22) { index += 1 }.disabled(index + 1 == data.paths.count)
                }
            }
            .padding(.horizontal, 10).padding(.vertical, 4)
        }
        if data.patch.files.indices.contains(index) {
            HelixDiffView(session: session, source: data.source, file: data.patch.files[index], actions: actions(data))
                .id(Revision(source: data.source, file: index))
        } else if data.notice.isEmpty {
            HelixEmptyPage("No changes to display", icon: "doc.text")
        }
    }

    private struct Revision: Hashable {
        let source: HelixDiffSource
        let file: Int
    }

    private func actions(_ data: Document) -> HelixDiffView.Actions? {
        guard data.editable, case .file(let path, let staged) = target else { return nil }
        return HelixDiffView.Actions(staged: staged, disabled: reading || changing || model.busy != nil || !session.connected) { edit in
            guard !changing, !reading, model.busy == nil, session.connected else { return }
            changing = true
            Task {
                defer { changing = false }
                let applied = await model.edit(edit, path: path, revision: data.source.revision, staged: staged)
                if applied, !(staged ? model.staged : model.unstaged).contains(where: { $0.string("path") == path }) {
                    back()
                } else {
                    reload += 1
                }
            }
        }
    }

    private func description(_ pull: HelixObject) -> some View {
        let checks = pull.rows("checks")
        let passed = checks.filter { $0.string("state") == "passed" }.count
        return DisclosureGroup(isExpanded: $showDescription) {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    Text(verbatim: pull.string("branch") + " → " + pull.string("base")).font(type.code(11.5))
                    let body = pull.string("body")
                    Text(verbatim: body.isEmpty ? "No description." : body).font(type.regular(12))
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    ForEach(Array(checks.enumerated()), id: \.offset) { _, check in
                        HStack(spacing: 6) {
                            Text(verbatim: check.string("name")).lineLimit(2)
                            Spacer()
                            let state = check.string("state")
                            Text(state.capitalized).foregroundStyle(state == "failed" ? Color.helixBad : .helixOutput)
                            if let url = HelixFormat.webURL(check.string("url")) {
                                Link("Details", destination: url)
                            }
                        }
                        .font(type.regular(11.5))
                    }
                    if let url = HelixFormat.webURL(pull.string("url")) { Link("Open on GitHub", destination: url) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 6)
            }
            .frame(maxHeight: 200)
        } label: {
            Text(checks.isEmpty ? "Description · No checks" : "Description · \(passed)/\(checks.count) checks passed")
                .font(type.medium(12))
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
    }
}
