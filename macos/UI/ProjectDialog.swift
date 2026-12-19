import AppKit
import SwiftUI

@MainActor struct HelixProjectDialog: View {
    @ObservedObject var session: HelixSession
    let dialog: HelixDialog
    @State private var name = ""
    @State private var directory: URL?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch dialog {
            case .newProject:
                create
            case .update:
                HelixUpdateDetails(session: session)
            case .deleteProject(let project):
                remove(project, isProject: true)
            case .deleteThread(let thread):
                remove(thread, isProject: false)
            }
            if let error = session.failure {
                Text(error).foregroundStyle(.red).textSelection(.enabled)
            }
        }
        .padding(24)
        .frame(width: 430)
    }

    private var create: some View {
        Group {
            Label("New Project", systemImage: "folder.badge.plus")
                .font(.title2.weight(.semibold))
            TextField("Project name", text: $name)
                .textFieldStyle(.roundedBorder)
                .controlSize(.large)
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(directory?.path ?? "New folder managed by Helix")
                        .lineLimit(2).truncationMode(.middle).textSelection(.enabled)
                    Spacer()
                    Button("Choose…") {
                        let panel = NSOpenPanel()
                        panel.canChooseDirectories = true
                        panel.canChooseFiles = false
                        panel.allowsMultipleSelection = false
                        panel.prompt = "Select Folder"
                        guard panel.runModal() == .OK, let url = panel.url else { return }
                        directory = url
                        if name.isEmpty { name = url.lastPathComponent }
                    }
                    if directory != nil {
                        HelixIconButton("xmark.circle", "Use a new folder", size: 24) { directory = nil }
                    }
                }
                Text("With Workspace access, Astra can run commands and edit files in this folder.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(12)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
            HStack {
                Spacer()
                cancel
                let validName = name.trimmingCharacters(in: .whitespacesAndNewlines)
                Button("Create Project") { session.newProject(name: validName, path: directory?.path) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(validName.isEmpty || !session.connected || session.working.contains("newProject"))
            }
        }
    }

    private func remove(_ item: HelixObject, isProject: Bool) -> some View {
        let label = isProject ? "Project" : "Chat"
        let title = item.string(isProject ? "name" : "title")
        let type = isProject ? "project" : "thread"
        return Group {
            Text("Delete “\(title)”?").font(.title3.weight(.semibold)).lineLimit(3)
            Text(isProject
                 ? "Helix will permanently delete this project’s schedules, chats and saved records. Files in the project folder will stay on this Mac."
                 : "Helix will permanently delete this chat and its saved records. Files in the project folder will stay on this Mac.")
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                cancel.keyboardShortcut(.defaultAction)
                Button("Delete \(label)", role: .destructive) {
                    session.request(type + ".delete", [type: item.recordID], key: "delete") { _ in
                        session.dialog = nil
                        session.inspector = nil
                    }
                }
                .disabled(session.working.contains("delete") || !session.connected)
            }
        }
    }

    private var cancel: some View {
        Button("Cancel") { session.dialog = nil }
            .keyboardShortcut(.cancelAction)
            .disabled(session.working.contains("delete") || session.working.contains("newProject"))
    }
}
