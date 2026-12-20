import SwiftUI

/// Hover previews are in the chat window so they never take focus from the
/// editor. Clicking or using the keyboard opens the same choices in a popover.
@MainActor struct HelixProjectBar: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    let threadID: String
    @State private var overTrigger = false
    @State private var overList = false
    @State private var preview = false
    @State private var pinned = false
    @FocusState private var focused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    private var available: Bool { session.canAssignProject && !draft.sending }
    private var project: HelixObject? { session.project }
    private var taskID: String? { session.thread?["task_folder"] as? String }
    private var title: String { taskID != nil ? "Task folder" : project?.string("name") ?? "Choose project" }
    private var hover: Bool { (overTrigger || overList) && available && !pinned && session.dialog == nil }

    private var hint: String {
        if taskID != nil { return "Show this task’s files in Finder" }
        if session.active != nil { return "Finish or stop this task before changing its project." }
        if !available { return "The project is fixed for this chat." }
        return project?.string("path") ?? "Link this chat to a project"
    }

    var body: some View {
        HStack(spacing: 0) {
            HStack(spacing: 4) {
                Button {
                    if let taskID {
                        guard let folder = HelixLocalFolder.task(taskID), NSWorkspace.shared.open(folder) else {
                            session.failure = "Couldn’t open this task’s folder."
                            return
                        }
                        return
                    }
                    preview = false
                    pinned = true
                } label: {
                    HStack(spacing: 7) {
                        Image(systemName: "folder")
                        Text(title).lineLimit(1).truncationMode(.middle)
                    }
                    .font(.system(size: 13, design: .monospaced))
                    .foregroundStyle(project != nil || taskID != nil || hover || pinned ? Color.helixConversation : Color.helixMuted)
                    .frame(height: 32)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut("p", modifiers: [.command, .shift])
                .accessibilityLabel(taskID != nil ? hint : project == nil ? "Choose project" : "Change project, " + title)
                .popover(isPresented: $pinned, arrowEdge: .bottom) { choices }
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
            }
            .disabled(!available && taskID == nil)
            .help(hint)
            .onHover { overTrigger = $0 }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 15)
        .frame(height: 40)
        .background(Color.helixProjectStrip, in: UnevenRoundedRectangle(topLeadingRadius: 16, topTrailingRadius: 16))
        .overlay(alignment: .bottomLeading) {
            if preview && available {
                choices
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 13))
                    .overlay { RoundedRectangle(cornerRadius: 13).strokeBorder(Color.helixLine) }
                    .shadow(color: .black.opacity(0.14), radius: 11, y: 4)
                    .onHover { overList = $0 }
                    .onDisappear { overList = false }
                    .offset(y: -39)
            }
        }
        .task(id: hover) {
            let wanted = hover
            guard wanted != preview else { return }
            do { try await Task.sleep(for: .milliseconds(wanted ? 220 : 180)) }
            catch { return }
            preview = wanted
        }
        .onChange(of: available) { _, enabled in if !enabled { dismiss() } }
    }

    private func dismiss() {
        preview = false
        pinned = false
        overList = false
        overTrigger = false
    }

    private var choices: some View {
        VStack(alignment: .leading, spacing: 5) {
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
        .padding(7)
        .frame(width: 308)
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
