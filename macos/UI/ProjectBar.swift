import SwiftUI

/// The new-chat strip and the conversation breadcrumb share one picker.
@MainActor struct HelixProjectBar: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    let threadID: String
    var inHeader = false
    @State private var hover = false
    @State private var pinned = false
    @FocusState private var focused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    private var available: Bool { session.canAssignProject && !draft.sending }
    private var project: HelixObject? { session.project }
    private var taskID: String? { session.thread?["task_folder"] as? String }
    private var title: String { taskID != nil ? "Task folder" : project?.string("name") ?? "Choose project" }

    private var hint: String {
        if taskID != nil { return "Show this task’s files in Finder" }
        if session.active != nil { return "Finish or stop this task before changing its project." }
        if !available { return "The project is fixed for this chat." }
        return project?.string("path") ?? "Link this chat to a project"
    }

    var body: some View {
        if inHeader {
            trigger
        } else {
            HStack(spacing: 4) {
                trigger
                if project != nil && available {
                    Button {
                        dismiss()
                        session.assignProject(nil, to: threadID)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 11, weight: .medium))
                            .frame(width: 23, height: 23)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .focused($focused)
                    .opacity(hover || pinned || focused || voiceOver ? 1 : 0)
                    .accessibilityLabel("Unlink project")
                    .help("Unlink this chat from the project")
                }
                Spacer(minLength: 0)
            }
            .onHover { hover = $0 }
            .onChange(of: pinned) { _, open in if !open { hover = false } }
            .onDisappear { hover = false }
            .padding(.horizontal, 15)
            .frame(height: 40)
            .background(Color.helixProjectStrip, in: UnevenRoundedRectangle(topLeadingRadius: 14, topTrailingRadius: 14))
            .overlay {
                UnevenRoundedRectangle(topLeadingRadius: 14, topTrailingRadius: 14)
                    .strokeBorder(Color.helixComposerLine, lineWidth: 0.75)
                    .allowsHitTesting(false)
            }
        }
    }

    private var trigger: some View {
        Button {
            if let taskID {
                guard let folder = HelixLocalFolder.task(taskID), NSWorkspace.shared.open(folder) else {
                    session.failure = "Couldn’t open this task’s folder."
                    return
                }
                return
            }
            pinned.toggle()
        } label: {
            HStack(spacing: 6) {
                if !inHeader || project == nil { Image(systemName: "folder") }
                if !inHeader || project != nil || taskID != nil {
                    Text(title).lineLimit(1).truncationMode(.middle)
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(project != nil || taskID != nil || hover || pinned ? Color.helixConversation : Color.helixMuted)
            .frame(height: 32)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .keyboardShortcut("p", modifiers: [.command, .shift])
        .accessibilityLabel(taskID != nil ? hint : project == nil ? "Choose project" : "Project, " + title)
        .popover(isPresented: $pinned, arrowEdge: inHeader ? .top : .bottom) { choices }
        .disabled(!available && taskID == nil && !(inHeader && project != nil))
        .help(inHeader && project != nil ? project?.string("path") ?? hint : hint)
        .onChange(of: available) { _, enabled in if !enabled { dismiss() } }
    }

    private func dismiss() { pinned = false }

    private var choices: some View {
        VStack(alignment: .leading, spacing: 5) {
            if inHeader, let project {
                Button("New Chat in Project", systemImage: "square.and.pencil") {
                    dismiss()
                    session.newChat(in: project.recordID)
                }
                .disabled(!session.connected)
                Button("Show in Finder", systemImage: "folder") {
                    dismiss()
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: project.string("path"))])
                }
                if available {
                    Button("Unlink Project", systemImage: "link") {
                        dismiss()
                        session.assignProject(nil, to: threadID)
                    }
                    Divider()
                }
            }
            if available { projectChoices }
        }
        .buttonStyle(.plain)
        .padding(inHeader ? 12 : 7)
        .frame(width: available ? 308 : 188, alignment: .leading)
    }

    @ViewBuilder private var projectChoices: some View {
        if !session.projects.isEmpty {
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(session.projects, id: \.recordID) { item in
                        HelixProjectChoice(item: item, selected: project?.recordID == item.recordID) {
                            dismiss()
                            session.assignProject(item.recordID, to: threadID)
                        }
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: min(195, CGFloat(session.projects.count) * 44 - 2))
            Divider()
        }
        Button {
            dismiss()
            session.dialog = .linkProject(threadID)
        } label: {
            Label("New Project…", systemImage: "folder.badge.plus")
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 9).frame(height: 29)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

private struct HelixProjectChoice: View {
    let item: HelixObject
    let selected: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: "folder")
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.string("name")).lineLimit(1)
                    Text(item.string("path")).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 0)
                if selected { Image(systemName: "checkmark").foregroundStyle(Color.accentColor) }
            }
            .padding(.horizontal, 9)
            .frame(height: 42)
            .background(hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hover = $0 }
        .help(item.string("path"))
    }
}
