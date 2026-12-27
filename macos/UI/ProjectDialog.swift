import AppKit
import SwiftUI

@MainActor struct HelixProjectDialog: View {
    @ObservedObject var session: HelixSession
    let dialog: HelixDialog
    @State private var name = ""
    @State private var directories: [String]

    init(session: HelixSession, dialog: HelixDialog) {
        self.session = session
        self.dialog = dialog
        if case .projectFolders(let project) = dialog {
            _directories = State(initialValue: project.folderPaths)
        } else {
            _directories = State(initialValue: [])
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch dialog {
            case .newProject, .linkProject:
                create
            case .worktrees(let project, let draft):
                HelixWorktreePanel(session: session, project: project, draft: draft)
            case .projectFolders(let project):
                Label("Project Folders", systemImage: "folder")
                    .font(.title2.weight(.semibold))
                HStack {
                    Text(project.string("name")).lineLimit(1)
                    Spacer()
                    Button("Git Worktrees…") { session.dialog = .worktrees(project, draft: nil) }
                        .disabled(!session.connected || directories != project.folderPaths)
                }
                folders(project)
                HStack {
                    Spacer()
                    cancel
                    Button("Save") {
                        let args: HelixObject = ["project": project.recordID, "previous": project.strings("folders"),
                                                 "folders": Array(directories.dropFirst())]
                        session.request("project.folders", args, key: "folders") { _ in session.dialog = nil }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!session.connected || directories == project.folderPaths || session.working.contains("folders"))
                }
            case .usage:
                HelixUsageDetails(session: session)
                HStack {
                    Spacer()
                    Button("Done") { session.dialog = nil }
                        .accessibilityIdentifier("helix.usage.done")
                        .accessibilityHint("Returns to the chat.")
                        .keyboardShortcut(.defaultAction)
                        .background(HelixEscapeKey(enabled: true) { session.dialog = nil })
                }
            case .update:
                HelixUpdateDetails(session: session)
            case .deleteProject(let project):
                remove(project, isProject: true)
            case .deleteThread(let thread):
                remove(thread, isProject: false)
            }
            if let error = session.failure {
                Text(error).foregroundStyle(Color.helixBad).textSelection(.enabled)
            }
        }
        .padding(24)
        .frame(width: 430)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .accessibilityIdentifier("helix.dialog." + dialog.id)
        .accessibilityAddTraits(.isModal)
    }

    private var title: String {
        switch dialog {
        case .newProject, .linkProject: "New Project"
        case .projectFolders: "Project Folders"
        case .worktrees: "Git Worktrees"
        case .usage: "Chat usage"
        case .update: "Helix updates"
        case .deleteProject: "Delete Project"
        case .deleteThread: "Delete Chat"
        }
    }

    private var linking: String? {
        if case .linkProject(let thread) = dialog { return thread }
        return nil
    }

    private var create: some View {
        Group {
            Label("New Project", systemImage: "folder.badge.plus")
                .font(.title2.weight(.semibold))
            if linking != nil {
                Text("This chat will join the new project. Your draft and attachments will stay here.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            TextField("Project name", text: $name)
                .accessibilityIdentifier("helix.project.name")
                .accessibilityLabel("Project name")
                .accessibilityHint("Name the project as it will appear in the sidebar.")
                .textFieldStyle(.roundedBorder)
                .controlSize(.large)
            folders(nil)
            HStack {
                Spacer()
                cancel
                let validName = name.trimmingCharacters(in: .whitespacesAndNewlines)
                Button(linking == nil ? "Create Project" : "Create and Link") {
                    session.newProject(name: validName, path: directories.first,
                                       folders: Array(directories.dropFirst()), forChat: linking)
                }
                    .keyboardShortcut(.defaultAction)
                    .accessibilityIdentifier("helix.project.create")
                    .disabled(validName.isEmpty || !session.connected || session.working.contains("newProject"))
                    .disabled(linking != nil && (session.threadID != linking || !session.canAssignProject))
            }
        }
    }

    private func chooseFolders() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = true
        panel.prompt = "Add"
        guard panel.runModal() == .OK else { return }
        for url in panel.urls {
            let path = url.resolvingSymlinksInPath().path
            if !directories.contains(path) { directories.append(path) }
        }
        if name.isEmpty, let first = directories.first { name = URL(fileURLWithPath: first).lastPathComponent }
    }

    private func folders(_ project: HelixObject?) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(directories.isEmpty ? "New folder managed by Helix" : "Folders")
                Spacer()
                Button("Add Folders…", action: chooseFolders)
                    .accessibilityIdentifier("helix.project.addFolders")
                    .accessibilityHint("Opens a folder picker. The first folder is the primary folder.")
            }
            if !directories.isEmpty {
                ScrollView {
                    VStack(spacing: 4) {
                        ForEach(directories, id: \.self) { path in
                            let primary = path == directories.first
                            HStack(spacing: 6) {
                                Image(systemName: "folder").foregroundStyle(.secondary).accessibilityHidden(true)
                                Text(verbatim: path)
                                    .lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(path)
                                Spacer(minLength: 0)
                                if primary { Text("Primary").font(.caption).foregroundStyle(.secondary) }
                                if !primary || project == nil {
                                    HelixIconButton("xmark.circle", "Remove " + path, id: "project.removeFolder.\(path)",
                                                    hint: "Removes the folder from this list. Its files stay on disk.",
                                                    size: 24) {
                                        directories.removeAll { $0 == path }
                                    }
                                }
                            }
                            .frame(height: 26)
                        }
                    }
                }
                .frame(height: min(146, CGFloat(directories.count) * 30 - 4))
                .scrollBounceBehavior(.basedOnSize)
            }
            if directories.count > 1 {
                Text("Commands start in the primary folder.")
            }
            Text(project?.flag("trusted") == true
                ? "This project is trusted. Astra can edit files directly in all its folders."
                : "Astra can run commands and edit files. Review changes to external folders before applying them.")
            if project != nil {
                Text("New tasks use the saved list. Removing a folder keeps its files on this Mac.")
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .fixedSize(horizontal: false, vertical: true)
        .padding(12)
        .background(.quaternary, in: HelixShape(10))
    }

    private func remove(_ item: HelixObject, isProject: Bool) -> some View {
        let label = isProject ? "Project" : "Chat"
        let title = item.string(isProject ? "name" : "title")
        let type = isProject ? "project" : "thread"
        let message = isProject
            ? "Helix will permanently delete the project, its schedules, chats, saved records and local copies, including unapplied changes. Linked folders and Git worktrees will stay on this Mac."
            : "Helix will permanently delete this chat, its saved records and files in its private folder. If this is the last chat of a deleted schedule, Helix will also delete its task folder."
        return Group {
            Text("Delete “\(title)”?").font(.title3.weight(.semibold)).lineLimit(3)
            Text(message)
                .fixedSize(horizontal: false, vertical: true)
            if !isProject, let tree = HelixWorktree(item.object("worktree")) {
                Text("The worktree and all local changes on \(tree.branch) will stay in Git Worktrees for this project.")
                    .fixedSize(horizontal: false, vertical: true)
                Text(verbatim: tree.path).font(.caption).textSelection(.enabled)
            }
            if !isProject, let folder = HelixLocalFolder.chat(item) {
                Button("Show Chat Files") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
            }
            HStack {
                Spacer()
                cancel.keyboardShortcut(.defaultAction)
                Button("Delete \(label)", role: .destructive) {
                    session.request(type + ".delete", [type: item.recordID], key: "delete") { _ in
                        session.dialog = nil
                        if case .changes(item.recordID) = session.inspector { session.inspector = nil }
                    }
                }
                .accessibilityIdentifier("helix.dialog.delete." + type)
                .accessibilityHint(message)
                .disabled(session.working.contains("delete") || !session.connected)
            }
        }
    }

    private var cancel: some View {
        Button("Cancel") { session.dialog = nil }
            .accessibilityIdentifier("helix.dialog.cancel")
            .accessibilityHint("Closes the dialog without applying changes.")
            .keyboardShortcut(.cancelAction)
            .disabled(session.working.contains("delete") || session.working.contains("newProject") || session.working.contains("folders"))
    }
}

extension Dictionary where Key == String, Value == Any {
    var folderPaths: [String] { [string("path")] + strings("folders") }
    var folderHint: String { folderPaths.joined(separator: "\n") }
    func revealFolders() {
        NSWorkspace.shared.activateFileViewerSelecting(folderPaths.map { URL(fileURLWithPath: $0) })
    }
}
