import AppKit
import SwiftUI

@MainActor
struct HelixComposer: View {
    @ObservedObject var session: HelixSession
    let threadID: String
    @ObservedObject var draft: HelixDraft
    let availableHeight: CGFloat
    @State private var showAccess = false
    @State private var showModel = false
    @State private var editorHeight: CGFloat = 40
    @State private var hoveringFiles = false

    private var active: HelixObject? { session.active }
    private var persistent: Bool { (active?.string("mode") ?? draft.mode) == "persistent" }
    private var stopButton: Bool {
        active != nil && draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var canSend: Bool {
        !draft.sending && !session.assigningProject && session.connected && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (active != nil ? draft.files.isEmpty : session.canStart)
    }
    private var accountStatus: String {
        if session.fixture { return "Isolated test session" }
        if session.otherAccount { return "Chat account · " + session.accountLabel }
        if !session.provider.flag("connected") { return "Sign in with ChatGPT…" }
        if session.provider.flag("usage_limited") { return "Plan limit reached" }
        if !session.provider.flag("plan_enabled") { return "Review ChatGPT plan" }
        if !session.hasModel { return "Astra unavailable" }
        return "Using ChatGPT plan"
    }

    var body: some View {
        let question = session.selectedQuestion
        let editorLimit = question == nil ? 160 : max(40, availableHeight - 510)
        let editor = min(editorHeight, editorLimit)
        let extra = (session.otherAccount ? 30.0 : 0) + (draft.files.isEmpty ? 0 : 31.0)
        VStack(spacing: 8) {
            if let run = active { activeBar(run) }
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
                              answerHeight: max(58, min(320, availableHeight - 325 - editor - extra)))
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
                        Text("Work with Helix")
                            .font(.system(size: 14, design: .monospaced))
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
            .padding(.horizontal, 8).padding(.top, 16).padding(.bottom, 8)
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
            HStack(spacing: 12) {
                if session.fixture {
                    Text(accountStatus)
                } else {
                    Button(accountStatus) { session.openSettings("chatgpt") }
                        .lineLimit(1)
                        .help(session.accountLabel)
                }
                if session.canStart && !session.fixture {
                    Button("Manage usage") { HelixFormat.manageUsage() }
                }
                Spacer()
                if let run = active, run.number("deadline") > 0 {
                    Text("Until " + HelixFormat.date(run.number("deadline"))).lineLimit(1)
                }
            }
            .buttonStyle(.plain)
            .font(.system(size: 11))
            .foregroundStyle(session.canStart ? Color.secondary : .accentColor)
            .padding(.horizontal, 5)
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
                HelixUsageControl(transport: session.transport, provider: session.provider)
                    .padding(.trailing, 12)
            }

            Button { showModel = true } label: {
                HStack(spacing: 8) {
                    Text("GPT-6.3 Astra")
                    Text(persistent ? "Persistent" : "Local")
                        .foregroundStyle(persistent ? Color.helixPersistent : Color.helixControl)
                }
                .frame(height: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .fixedSize()
            .help(persistent ? "Persistent" : "Local continuation")
            .popover(isPresented: $showModel, arrowEdge: .top) {
                HelixModelMenu(session: session, draft: draft)
            }

            Spacer().frame(width: 15)

            if let run = active, stopButton {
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
            } else {
                Button(action: submit) {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Color.helixCanvas)
                        .frame(width: 28, height: 28)
                        .background(canSend ? Color.helixConversation : Color.helixControl, in: Circle())
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .accessibilityLabel(active == nil ? "Send message" : "Add instructions")
                .help("Return to send. Shift-Return for a new line.")
            }
        }
        .font(.system(size: 13, design: .monospaced))
        .foregroundStyle(Color.helixConversation)
        .frame(height: 28)
    }

    private var selectedAccess: String {
        let enabled = active?.strings("grants") ?? draft.grants.sorted()
        return enabled.isEmpty ? "No tools selected" : enabled.joined(separator: ", ")
    }

    private func activeBar(_ run: HelixObject) -> some View {
        let paused = run.string("status") == "paused"
        return HStack {
            if run.string("status") == "running" { ProgressView().controlSize(.mini) }
            if run.string("status") == "waiting", let decision = session.selectedQuestion {
                Text(decision.flag("approval") ? "Waiting for approval" : "Waiting for your answer")
            } else { HelixRunClock(run: run) }
            Spacer()
            Button(paused ? "Resume" : "Pause") {
                session.runAction(paused ? "resume" : "pause", id: run.recordID)
            }
            if !stopButton {
                Button("Stop", role: .destructive) { session.runAction("cancel", id: run.recordID) }
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .disabled(session.working.contains("control-" + run.recordID))
        .padding(.horizontal, 4)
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
        text.font = .monospacedSystemFont(ofSize: 14, weight: .regular)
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

@MainActor private struct HelixModelMenu: View {
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let mode = session.active?.string("mode") ?? draft.mode
        let native = session.provider.object("capabilities").string("persistent", "Not tested")
        VStack(alignment: .leading, spacing: 12) {
            Text("GPT-6.3 Astra").font(.headline)
            if session.fixture {
                Text("Isolated test provider").foregroundStyle(.secondary)
            } else if !session.accountLabel.isEmpty {
                Text(session.accountLabel).foregroundStyle(.secondary)
            }
            Divider()
            choice("local", "Local continuation", mode, "Helix continues on this Mac.")
            choice("persistent", "Persistent", mode, "ChatGPT plan · " + native)
                .disabled(native != "Verified" && session.active == nil)
            if session.active != nil {
                Text("You can change the mode when this task finishes.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if !session.fixture {
                Divider()
                Button("ChatGPT Settings…") { dismiss(); session.openSettings("chatgpt") }
            }
        }
        .frame(width: 260, alignment: .leading)
        .padding(16)
    }

    private func choice(_ id: String, _ title: String, _ mode: String, _ detail: String) -> some View {
        Button {
            draft.mode = id
            dismiss()
        } label: {
            HStack {
                Image(systemName: mode == id ? "largecircle.fill.circle" : "circle")
                    .foregroundStyle(mode == id ? Color.accentColor : .secondary)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).fontWeight(.medium)
                    Text(detail).font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
            }
            .contentShape(Rectangle())
        }
        .accessibilityAddTraits(mode == id ? .isSelected : [])
        .buttonStyle(.plain)
        .disabled(session.active != nil)
    }
}
