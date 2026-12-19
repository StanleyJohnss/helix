import AppKit
import SwiftUI

@MainActor
struct HelixComposer: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    @ObservedObject var draft: HelixDraft
    let availableHeight: CGFloat
    var readingDetail = false
    @State private var showAccess = false
    @State private var showModel = false
    @State private var editorHeight: CGFloat = 40
    @State private var hoveringFiles = false

    private var active: HelixObject? { session.active }
    private var selectedEffort: String {
        if let active {
            if active.string("mode") == "persistent" { return "persistent" }
            return active.string("effort", session.provider.string("default_effort"))
        }
        return draft.effort.isEmpty ? session.provider.string("default_effort") : draft.effort
    }
    private var persistent: Bool { selectedEffort == "persistent" }
    private var stopButton: Bool {
        active != nil && draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var canSend: Bool {
        !draft.sending && !session.assigningProject && session.connected && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (active != nil ? draft.files.isEmpty : session.canStart)
    }
    private var accountStatus: String {
        if session.fixture { return "" }
        if session.otherAccount { return "Chat account · " + session.accountLabel }
        if !session.provider.flag("connected") { return "Sign in with ChatGPT…" }
        if session.provider.flag("usage_limited") { return "Plan limit reached" }
        if !session.provider.flag("plan_enabled") { return "Review ChatGPT plan" }
        if !session.hasModel { return "Astra unavailable" }
        return ""
    }

    var body: some View {
        let question = session.selectedQuestion
        let tight = availableHeight < 460 && question != nil
        let editorLimit = tight ? type.size + 8 : max(40, min(160, availableHeight - (question == nil ? 300 : 510)))
        let editor = min(editorHeight, editorLimit)
        let extra = (session.otherAccount ? 30.0 : 0) + (draft.files.isEmpty ? 0 : 31.0)
        VStack(spacing: 8) {
            if !session.followups.isEmpty { queuedMessages }
            if session.otherAccount {
                HStack {
                    Text("This chat uses another ChatGPT account.")
                        .font(.callout).foregroundStyle(.secondary)
                    Spacer()
                    Button("Review Accounts") { session.openSettings("chatgpt") }.buttonStyle(.link)
                }
            }
            if let question {
                let child = session.runs.first { $0.recordID == question.string("run") }?.string("parent") ?? ""
                HelixQuestion(session: session, question: question, child: !child.isEmpty,
                              answerHeight: max(58, min(320, availableHeight - 325 - editor - extra)),
                              readingDetail: readingDetail)
                    .id(question.recordID)
            }
            HelixProjectBar(session: session, draft: draft, threadID: threadID)
                .padding(.horizontal, 13)
                .padding(.bottom, -8)
                .zIndex(1)
            VStack(alignment: .leading, spacing: 6) {
                if !draft.files.isEmpty { fileBar }
                if active == nil && draft.grants.contains("search") {
                    HStack(spacing: 7) {
                        Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                        TextField("Public search topic", text: $draft.topic)
                            .textFieldStyle(.plain)
                            .accessibilityLabel("Public search topic")
                    }
                    .padding(.vertical, 6).padding(.horizontal, 9)
                    .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 8))
                    Text("Use public information only. For a new web-only chat, a blank topic uses your message.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                ZStack(alignment: .topLeading) {
                    if draft.text.isEmpty {
                        Text(active == nil ? "Message Helix" : "Add a message for the next step")
                            .font(type.body)
                            .foregroundStyle(Color.helixPlaceholder)
                            .allowsHitTesting(false)
                    }
                    HelixMessageEditor(draft: draft, height: $editorHeight, send: submit)
                        .frame(height: editor)
                }
                .padding(.horizontal, 4)
                controls
            }
            .disabled(draft.sending)
            .padding(.horizontal, 8).padding(.top, tight ? 10 : 16).padding(.bottom, 8)
            .background(Color.helixComposer, in: RoundedRectangle(cornerRadius: 21, style: .continuous))
            .shadow(color: .black.opacity(0.05), radius: 7, y: 2)
            .overlay {
                RoundedRectangle(cornerRadius: 21, style: .continuous)
                    .strokeBorder(hoveringFiles ? Color.accentColor : Color.helixComposerLine, lineWidth: hoveringFiles ? 2 : 0.75)
            }
            .dropDestination(for: URL.self) { urls, _ in
                guard active == nil, !draft.sending, urls.allSatisfy(\.isFileURL) else { return false }
                draft.attach(urls)
                return true
            } isTargeted: { hoveringFiles = $0 && active == nil }
            if !accountStatus.isEmpty && !session.otherAccount && !session.provider.flag("usage_limited") {
                Button(accountStatus) { session.openSettings("chatgpt") }
                    .buttonStyle(.link).font(.callout)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 5)
            }
        }
        .frame(maxWidth: 736)
        .padding(.horizontal, 23).padding(.bottom, 13).padding(.top, 6)
    }

    private var controls: some View {
        HStack(spacing: 0) {
            HelixIconButton("plus", "Attach files", size: 28) {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = false
                panel.allowsMultipleSelection = true
                panel.prompt = "Attach"
                if panel.runModal() == .OK { draft.attach(panel.urls) }
            }
            .disabled(active != nil)

            Button("Custom") { showAccess = true }
                .buttonStyle(.plain)
                .fixedSize()
                .disabled(session.assigningProject)
                .foregroundStyle(Color.helixControl)
                .padding(.leading, 9)
                .help("Custom access · " + selectedAccess)
                .accessibilityLabel("Custom access")
                .accessibilityValue(selectedAccess)
                .popover(isPresented: $showAccess, arrowEdge: .top) {
                    HelixAccessMenu(session: session, draft: draft)
                }
            Spacer(minLength: 4)

            if !session.otherAccount {
                HelixUsageControl(provider: session.provider)
                    .padding(.trailing, 12)
            }

            Button { showModel = true } label: {
                HStack(spacing: 8) {
                    Text("GPT-6.3 Astra")
                    Text(HelixEffortPicker.label(selectedEffort))
                        .foregroundStyle(persistent ? Color.helixPersistent : Color.helixControl)
                }
                .frame(height: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .fixedSize()
            .help(active == nil ? "Choose reasoning effort" : "Reasoning effort is fixed for the current task.")
            .accessibilityLabel("Reasoning effort")
            .accessibilityValue(HelixEffortPicker.label(selectedEffort))
            .popover(isPresented: $showModel, arrowEdge: .top) {
                HelixEffortPicker(provider: session.provider, selection: Binding(
                    get: { active == nil ? draft.effort : selectedEffort },
                    set: { if active == nil { draft.effort = $0 } }
                ), canChange: active == nil)
            }

            Spacer().frame(width: 15)

            if let run = active {
                Button {
                    session.runAction("cancel", id: run.recordID)
                } label: {
                    RoundedRectangle(cornerRadius: 1.2)
                        .fill(Color.helixCanvas)
                        .frame(width: 9, height: 9)
                        .frame(width: 28, height: 28)
                        .background(Color.helixConversation, in: Circle())
                }
                .buttonStyle(.plain)
                .disabled(session.working.contains("control-" + run.recordID) || !session.connected)
                .help("Stop task")
                .accessibilityLabel("Stop task")
                .contextMenu {
                    let paused = run.string("status") == "paused"
                    Button(paused ? "Resume Task" : "Pause Task") {
                        session.runAction(paused ? "resume" : "pause", id: run.recordID)
                    }
                }
                .padding(.trailing, stopButton ? 0 : 7)
            }
            if !stopButton {
                Button(action: submit) {
                    Image(systemName: active == nil ? "arrow.up" : "text.append")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Color.helixCanvas)
                        .frame(width: 28, height: 28)
                        .background(canSend ? Color.helixConversation : Color.helixControl, in: Circle())
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .accessibilityLabel(active == nil ? "Send message" : "Queue message for the next step")
                .help(active == nil ? "Return to send. Shift-Return for a new line." : "Queue for the next step. Right-click to interrupt instead.")
                .contextMenu {
                    if active != nil {
                        Button("Queue for Next Step", action: submit)
                        Button("Interrupt and Send…") { interruptNow() }
                    }
                }
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .frame(height: 28)
    }

    private var selectedAccess: String {
        let enabled = active?.strings("grants") ?? draft.grants.sorted()
        return enabled.isEmpty ? "No tools selected" : enabled.joined(separator: ", ")
    }

    private func interruptNow() {
        guard canSend, let run = active else { return }
        let alert = NSAlert()
        alert.messageText = "Interrupt this task?"
        alert.informativeText = "Stop current work and its subagents, clear pending decisions and use your new instructions now."
        alert.addButton(withTitle: "Interrupt and Send").hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
        guard alert.runModal() == .alertFirstButtonReturn,
              active?.recordID == run.recordID, session.threadID == threadID else { return }
        Task {
            do { try await session.submit(threadID, interrupt: true) }
            catch { session.failure = error.localizedDescription }
        }
    }

    private var queuedMessages: some View {
        ScrollView {
            VStack(spacing: 4) {
                ForEach(session.followups, id: \.recordID) { item in
                    HStack(spacing: 7) {
                        Image(systemName: "text.append")
                        Text("Next step").fontWeight(.medium)
                        Text(verbatim: item.string("text")).lineLimit(1)
                            .help(item.string("text"))
                        Spacer(minLength: 0)
                        HelixIconButton("arrow.uturn.backward", "Return to draft", size: 23) {
                            session.retract(item)
                        }.disabled(session.working.contains(item.recordID))
                    }
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .font(.callout)
        .foregroundStyle(.secondary)
        .frame(height: min(availableHeight < 540 ? 27 : 77, CGFloat(session.followups.count) * 27))
        .padding(.horizontal, 10)
    }

    private var fileBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(draft.files, id: \.self) { path in
                    HStack(spacing: 4) {
                        Image(systemName: "paperclip")
                        Text(URL(fileURLWithPath: path).lastPathComponent).lineLimit(1)
                        HelixIconButton("xmark", "Remove attachment", size: 22) {
                            draft.files.removeAll { $0 == path }
                        }
                    }
                    .font(.callout)
                    .padding(.leading, 8)
                    .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 7))
                    .help(path)
                }
            }
        }
        .frame(height: 25)
    }

    private func submit() {
        guard canSend else { return }
        Task {
            do { try await session.submit(threadID) }
            catch { session.failure = error.localizedDescription }
        }
    }
}

@MainActor private struct HelixAccessMenu: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            Text(session.active == nil ? "Custom access" : "Access for this task").font(.headline)
            Text(session.active == nil
                 ? "These choices apply to new tasks in this chat until you quit Helix. A task can use the access you select without asking at each step."
                 : "Access is fixed for the current task. You can change it when starting another task.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Divider()
            if session.standalone {
                option("workspace", "Workspace", "Run commands and edit files in this chat’s private folder. Project files stay separate.")
            } else {
                option("workspace", "Workspace", "Run commands and edit project files.")
                option("extensions", "Extensions", "Read project files with local skills and approved MCP tools.")
            }
            option("search", "Web search", "Research a public topic separately.")
            if session.gmail.flag("connected") {
                option("gmail", "Gmail · " + session.gmail.string("account"), "Read messages. Changes need your approval.")
            } else {
                Button("Connect Gmail…") { session.openSettings("gmail") }.buttonStyle(.link)
            }
            option("browser", "Helix Browser", "Use the browser in Helix.")
            option("personal", "Personal tab", "Use a tab you attach from your browser.")
            option("mac", "Mac apps", "Control a window you approve.")
        }
        .padding(18)
        .frame(width: 320)
    }

    private func option(_ id: String, _ label: String, _ detail: String) -> some View {
        Toggle(isOn: Binding(get: { session.active?.strings("grants").contains(id) ?? draft.grants.contains(id) }, set: { enabled in
            if enabled { draft.grants.insert(id) } else { draft.grants.remove(id) }
        })) {
            VStack(alignment: .leading, spacing: 2) {
                Text(label).lineLimit(2)
                Text(detail).font(.callout).foregroundStyle(.secondary)
            }
        }
        .disabled(session.active != nil)
    }
}

/// Native marked text, undo and selection. A composing IME consumes Return
/// before the editor receives the command to send.
private struct HelixMessageEditor: NSViewRepresentable {
    @Environment(\.helixType) private var type
    @ObservedObject var draft: HelixDraft
    @Binding var height: CGFloat
    let send: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        guard let text = scroll.documentView as? NSTextView else { return scroll }
        text.drawsBackground = false
        text.isRichText = false
        text.importsGraphics = false
        text.allowsUndo = true
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        text.isAutomaticTextReplacementEnabled = false
        text.textContainerInset = .zero
        text.textContainer?.lineFragmentPadding = 0
        text.font = type.editor
        text.textColor = NSColor(Color.helixConversation)
        text.insertionPointColor = NSColor(Color.helixConversation)
        text.string = draft.text
        text.setAccessibilityLabel("Message Astra")
        text.delegate = context.coordinator
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let text = scroll.documentView as? NSTextView else { return }
        let coordinator = context.coordinator
        coordinator.parent = self
        text.isEditable = !draft.sending
        if !text.hasMarkedText(), text.font != type.editor {
            text.font = type.editor
        }
        if text.string != draft.text, !text.hasMarkedText() {
            text.string = draft.text
            text.setSelectedRange(NSRange(location: text.string.utf16.count, length: 0))
            text.undoManager?.removeAllActions(withTarget: text)
        }
        let needsFocus = coordinator.focus != draft.focus
        coordinator.focus = draft.focus
        DispatchQueue.main.async {
            if needsFocus { text.window?.makeFirstResponder(text) }
            coordinator.measure(text)
        }
    }

    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: HelixMessageEditor
        var focus = -1

        init(_ parent: HelixMessageEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) {
            guard let text = notification.object as? NSTextView else { return }
            parent.draft.text = text.string
            measure(text)
        }
        func measure(_ text: NSTextView) {
            guard let container = text.textContainer, let manager = text.layoutManager else { return }
            manager.ensureLayout(for: container)
            let bottom = max(manager.usedRect(for: container).maxY, manager.extraLineFragmentRect.maxY)
            let next = min(160, max(40, ceil(bottom) + 1))
            if parent.height != next { parent.height = next }
        }
        func textView(_ text: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            guard commandSelector == #selector(NSResponder.insertNewline(_:)), !text.hasMarkedText() else { return false }
            if NSApp.currentEvent?.modifierFlags.contains(.shift) == true { return false }
            parent.send()
            return true
        }
    }
}
