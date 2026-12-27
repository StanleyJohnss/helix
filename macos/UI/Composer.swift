import AppKit
import SwiftUI
import UniformTypeIdentifiers

extension HelixUsageControl {
    init(session: HelixSession, selected: Binding<Meter?> = .constant(nil)) {
        let context = session.current && !session.composingNewChat ? session.snapshot.object("context_state") : [:]
        var compact: Compaction?
        if let thread = session.threadID, let run = context["run"] as? String,
           let base = context["revision"] as? NSNumber, session.connected, !session.assigningProject {
            compact = {
                let result = try await session.transport.send("context.compact", [
                    "thread": thread, "run": run, "base": base
                ])
                session.reload()
                return (result as? HelixObject)?.flag("prefix_changed") == true
            }
        }
        let provider: HelixObject = session.otherAccount ? [:] : session.provider
        var check: CheckLimits?
        if let id = provider["account"] as? String, provider.flag("connected"), provider.flag("plan_enabled"),
           !provider.flag("pending_removal"), session.connected, !session.fixture {
            check = {
                _ = try await session.transport.send("provider.limits", ["account": id, "if_stale": true])
                await session.refresh()
            }
        }
        self.init(provider: provider, context: context, runs: session.runs, selected: selected,
                  compact: compact, check: check, showUsage: session.runs.isEmpty ? nil : { session.showUsage() },
                  showMemory: compact == nil ? nil : { session.inspector = .memory(.current) })
    }
}

@MainActor
struct HelixComposer: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    @ObservedObject var draft: HelixDraft
    let availableHeight: CGFloat
    let usage: HelixUsageControl
    // The composer stays when another chat opens. What belongs to one chat
    // names it, so that the next one starts without it in its first frame.
    @State private var modelIn: String?
    @State private var writingIn: String?
    @State private var settledIn: String?
    @State private var editorHeight: CGFloat = 40
    @State private var hoveringFiles = false
    @State private var focused = false
    @StateObject private var slash = HelixSlashController()
    @StateObject private var prompts = HelixPrompts()

    private var showModel: Bool {
        get { modelIn == threadID }
        nonmutating set { if newValue { modelIn = threadID } else if showModel { modelIn = nil } }
    }
    private var writingMessage: Bool {
        get { writingIn == threadID }
        nonmutating set { if newValue { writingIn = threadID } else if writingMessage { writingIn = nil } }
    }
    /// Only a shelf that appears while the chat is open rises into place.
    private var settled: Bool { settledIn == threadID }

    /// A value of this chat's draft. Another chat is not a change of it.
    private struct Mine<Value: Equatable>: Equatable {
        let thread: String
        let value: Value
    }
    private func mine<Value: Equatable>(_ value: Value) -> Mine<Value> { Mine(thread: threadID, value: value) }

    private var active: HelixObject? { session.active }
    private var modelName: String {
        let model = session.selectedModel
        let raw = model.string("display_name")
        let name = HelixFormat.modelName(raw.isEmpty ? model.string("slug") : raw)
        return name.isEmpty ? "Choose model" : name
    }
    private var selectedEffort: String {
        let fallback = session.selectedModel.string("default_effort")
        if let active {
            if active.string("mode") == "persistent" { return "persistent" }
            return active.string("effort", fallback)
        }
        return draft.effort.isEmpty ? fallback : draft.effort
    }
    private var speeds: [HelixSpeed] { HelixSpeed.offered(by: session.selectedModel) }
    private var speed: HelixSpeed? {
        guard selectedEffort != "persistent" else { return nil }
        let id = active.map { $0.string("speed") } ?? draft.speed
        return speeds.first { $0.id == id }
    }
    private var modelSummary: String {
        let effort = modelName + ", " + HelixEffortPicker.label(selectedEffort)
        return speed.map { effort + ", " + $0.name + ", " + $0.detail(model: session.selectedModel.string("slug")) } ?? effort
    }
    private var pickedEffort: Binding<String> {
        Binding(get: { active == nil ? draft.effort : selectedEffort }, set: { if active == nil { draft.effort = $0 } })
    }
    private var pickedSpeed: Binding<String> {
        Binding(get: { speed?.id ?? "" }, set: {
            if active == nil { draft.speed = $0; draft.speedReset = false }
        })
    }
    private var hasMessage: Bool {
        draft.hasMessage
    }
    private var canSend: Bool {
        !draft.sending && draft.pendingPaste == 0 && hasMessage && canAccept
    }
    private var canAccept: Bool {
        session.current && !session.assigningProject && session.connected && (active != nil || session.canStart)
    }
    private var placeholder: String {
        guard let active else { return "Describe a task…" }
        if session.selectedQuestion != nil { return "Add a separate message…" }
        if active.string("status") == "waiting" { return "Write to wake Helix…" }
        return "Add to this run…"
    }

    private func modelButton(_ canChange: Bool) -> some View {
        Button { showModel = true } label: {
            HelixEffortLabel(model: modelName, effort: selectedEffort,
                             levels: session.selectedModel.strings("effort_levels"), presented: showModel,
                             speed: speed)
        }
        .buttonStyle(.plain)
        .help(canChange ? "Choose a model and reasoning effort" : "Model and effort are fixed for this task.")
        .accessibilityLabel("Model and reasoning effort")
        .accessibilityValue(modelSummary)
        .accessibilityIdentifier("helix.composer.model")
        .accessibilityHint(canChange ? "Choose the model and effort with Shift-Command-E." : "View the settings for this task.")
        .keyboardShortcut("e", modifiers: [.command, .shift])
        .overlay(alignment: .trailing) {
            Color.clear.frame(width: HelixEffortLabel.anchorWidth).allowsHitTesting(false).accessibilityHidden(true)
                .popover(isPresented: Binding { showModel } set: { showModel = $0 }, arrowEdge: .top) {
                    HelixEffortPicker(
                        model: session.selectedModel, models: session.provider.rows("models"),
                        selection: pickedEffort,
                        canChange: canChange,
                        speed: pickedSpeed, chooseModel: session.selectModel
                    )
                }
        }
        .onChange(of: showModel) { _, open in if open { session.refreshModels() } }
    }

    private var sendingWakesRun: Bool {
        active.map(HelixWait.isResting) ?? false
    }

    private var accountStatus: String {
        if session.needsModelSelection { return "Choose an available model…" }
        if session.fixture { return "" }
        if !session.provider.flag("connected") { return "Sign in with ChatGPT…" }
        if session.provider.flag("usage_limited") { return "Plan limit reached" }
        if !session.provider.flag("plan_enabled") { return "Review ChatGPT plan" }
        if !session.hasModel { return "Check available models…" }
        return ""
    }

    // Never displace a message being composed, including uncommitted IME
    // input. The user can explicitly open the question whenever ready.
    private func collapsed(_ id: String) -> Binding<Bool> {
        Binding(get: { draft.foldedRequests.contains(id) || writingMessage || draft.step != nil }, set: { fold in
            if fold {
                draft.foldedRequests.insert(id)
            } else {
                writingMessage = false
                draft.foldedRequests.remove(id)
            }
        })
    }

    var body: some View {
        let question = session.selectedQuestion
        let _ = (slash.draft = draft, slash.source = { slashEntries }, slash.choose = { run($0, $1) },
                 slash.blocked = { [weak draft] in draft?.step != nil })
        let answering = question.map { !collapsed($0.recordID).wrappedValue } ?? false
        let tight = availableHeight < 460
        let extra = (session.otherAccount ? 30.0 : 0) + (session.followups.isEmpty ? 0 : queueHeight + 8)
        let answerHeight = min(248, max(58, availableHeight - extra - 288))
        let editor = min(editorHeight, max(type.size + 8, availableHeight - extra - (question == nil ? 270 : 360)))
        VStack(spacing: 8) {
            if session.composingNewChat || session.thread?.flag("empty") == true, draft.step == nil {
                HelixWorkflowSlot(session: session, height: availableHeight)
            }
            if !session.followups.isEmpty { queuedMessages }
            if session.otherAccount {
                HStack {
                    Text("This chat uses another ChatGPT account.")
                        .font(.callout).foregroundStyle(.secondary)
                    Spacer()
                    Button("Review Accounts") { session.openSettings("chatgpt") }.buttonStyle(.link)
                }
            }
            if draft.speedReset, speed == nil, selectedEffort != "persistent", !session.otherAccount, session.hasModel {
                Text("The selected speed is unavailable. Using Standard.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if !answering {
                if let step = draft.step {
                    HelixPromptStepView(slash: slash, draft: draft, step: step, transport: session.transport,
                                        project: session.project,
                                        ready: canAccept, send: { submit() })
                        .id(threadID + step.id)
                } else if focused {
                    HelixSlashPanel(slash: slash, maxHeight: max(96, min(320, availableHeight * 0.42)))
                }
            }
            VStack(spacing: 0) {
                shelf
                messageField(height: editor, tight: tight, answering: answering, answerHeight: answerHeight)
            }
            if !accountStatus.isEmpty && !session.otherAccount && !session.provider.flag("usage_limited") {
                Button(accountStatus) {
                    if session.needsModelSelection { showModel = true }
                    else { session.openSettings("chatgpt") }
                }
                .buttonStyle(.link).font(.callout)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 5)
            }
        }
        .task(id: session.project?.recordID) { loadPrompts() }
        .onChange(of: slash.state.query != nil) { _, open in if open { loadPrompts() } }
        .onChange(of: draft.prompt, initial: true) { _, prompt in
            guard let prompt else { return }
            draft.prompt = nil
            // An expanded question stands where the editor goes.
            if let id = session.selectedQuestion?.recordID { draft.foldedRequests.insert(id) }
            Task {
                await Task.yield()
                use(prompt, at: nil)
            }
        }
        .onChange(of: threadID) { (modelIn, writingIn, settledIn) = (nil, nil, nil) }
        .onDisappear {
            // Both closures hold this view, which holds the controller.
            slash.source = { [] }
            slash.choose = { _, _ in }
        }
        .frame(maxWidth: 744)
        .padding(.horizontal, 20).padding(.bottom, 13).padding(.top, 6)
        .onChange(of: session.pendingQuestions.map(\.recordID), initial: true) { _, ids in
            var folded = draft.foldedRequests.intersection(ids)
            if writingMessage || draft.step != nil, let id = session.selectedQuestion?.recordID { folded.insert(id) }
            if folded != draft.foldedRequests { draft.foldedRequests = folded }
        }
        .onChange(of: mine(draft.focus)) { old, new in
            guard old.thread == new.thread else { return }
            writingMessage = false
            if hasMessage, let id = session.selectedQuestion?.recordID { draft.foldedRequests.insert(id) }
        }
        .task(id: threadID) {
            try? await Task.sleep(for: .milliseconds(600))
            if !Task.isCancelled { settledIn = threadID }
        }
        .onChange(of: draft.sending) { if draft.sending { writingMessage = false } }
        .onChange(of: mine(draft.pendingPaste > 0 || !draft.files.isEmpty || !draft.context.isEmpty)) { old, new in
            if old.thread == new.thread, new.value || draft.text.isEmpty { writingMessage = new.value }
        }
    }

    /// Show the wake control during a wait or the project picker in an empty chat.
    @ViewBuilder private var shelf: some View {
        let empty = active == nil && (session.composingNewChat || session.thread?.flag("empty") == true)
        if let active, HelixWait.showsCountdown(active, in: session) {
            HelixWorkingStatus(session: session, run: active, compactWait: true)
                .id("\(active.recordID) \(active.number("wait_id"))")
                .frame(maxWidth: .infinity).padding(.bottom, 8)
        } else if empty {
            HelixProjectBar(session: session, draft: draft, threadID: threadID).id(threadID)
                .helixLocalAccent(HelixStyle.current.colors.sidebarAccent)
                .padding(.bottom, 20)
                .background {
                    let shape = HelixShape(18, .continuous, top: true)
                    shape.fill(Color.helixSidebar)
                        .overlay(shape.strokeBorder(Color.helixFrame, lineWidth: HelixStyle.current.frame))
                }
                .padding(.horizontal, 12)
                .padding(.bottom, -20)
                .modifier(HelixEntrance(active: settled, rise: 28))
        }
    }

    private func messageField(height: CGFloat, tight: Bool, answering: Bool, answerHeight: CGFloat) -> some View {
        let border = HelixShape(20, .continuous)
        let highlight = hoveringFiles || (focused && !answering)
        let lift = HelixStyle.current.lift
        return VStack(alignment: .leading, spacing: 6) {
            if let question = session.selectedQuestion {
                let parent = session.run(id: question.string("run"))?.string("parent") ?? ""
                HelixQuestion(session: session, question: question, child: !parent.isEmpty,
                              answerHeight: answerHeight, collapsed: collapsed(question.recordID)) {
                    controls(answering: true)
                }
                .id(question.recordID)
                .modifier(HelixEntrance(active: settled))
                if !answering { Color.helixLine.frame(height: 1) }
            }
            if !answering {
                if !draft.context.isEmpty { placeBar }
                if !draft.files.isEmpty || draft.pendingPaste > 0 { fileBar }
                ZStack(alignment: .topLeading) {
                    if draft.text.isEmpty {
                        Text(placeholder)
                            .font(type.body)
                            .foregroundStyle(Color.helixPlaceholder)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                    HelixMessageEditor(draft: draft, slash: slash, height: $editorHeight, writing: Binding { writingMessage } set: { writingMessage = $0 },
                                       focused: $focused, returning: settled,
                                       attach: attach, paste: { session.attachPaste($0, to: draft) }) { submit() }
                        // Undo, marked text and the caret belong to one chat.
                        .id(threadID)
                        .frame(height: height)
                }
                .padding(.horizontal, 4)
                controls(answering: false)
            }
        }
        .helixLocalAccent(HelixStyle.current.colors.surfaceAccent)
        .disabled(draft.sending)
        .padding(.horizontal, 8).padding(.top, session.selectedQuestion != nil || tight ? 10 : 16).padding(.bottom, 8)
        .background {
            border.fill(Color.helixComposer)
                .shadow(color: lift?.color ?? .black.opacity(0.05), radius: lift == nil ? 7 : 0,
                        x: lift?.x ?? 0, y: lift?.y ?? 2)
        }
        .overlay {
            border.strokeBorder(highlight ? Color.helixSurfaceMint : .helixComposerLine,
                                lineWidth: max(highlight ? 2 : 1, HelixStyle.current.frame))
                .helixMotion(HelixMotion.quick, value: focused)
                .allowsHitTesting(false)
        }
        .overlay { HelixFrameMark() }
        .dropDestination(for: URL.self) { urls, _ in
            guard !draft.sending, !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
            attach(urls)
            return true
        } isTargeted: { hoveringFiles = $0 && !draft.sending }
    }

    private func loadPrompts() {
        Task { await prompts.load(session.transport, project: session.project?.recordID) }
    }

    private var slashEntries: [HelixSlashEntry] {
        func command(_ name: String, _ title: String, _ detail: String) -> HelixSlashEntry {
            HelixSlashEntry(kind: .command, name: name, title: title, detail: detail)
        }
        var entries = [command("new", "New Chat", "Start a separate chat")]
        if usage.compact != nil { entries.append(command("compact", "Compact Context", "Summarize the conversation to free room")) }
        if active == nil && !session.otherAccount {
            entries.append(command("model", "Model and Effort", modelSummary))
        }
        // The owner's saved prompt of this name takes its place.
        if session.project != nil, !prompts.effective.contains(where: { $0.name.lowercased() == "review" }) {
            entries.append(command("review", "Review Changes", "A new agent looks for defects"))
        }
        if draft.text.trimmingCharacters(in: .whitespacesAndNewlines) != "/" + (slash.state.query?.query ?? "") {
            entries.append(command("save", "Save Draft as Prompt", "Keep this text to use again"))
        }
        entries.append(command("prompts", "Manage Prompts", "Edit, rename and delete saved prompts"))
        entries.append(command("settings", "Settings", ""))
        entries += prompts.effective.map {
            HelixSlashEntry(kind: .prompt, name: $0.name, title: $0.name, detail: $0.description)
        }
        entries += prompts.skills.map {
            HelixSlashEntry(kind: .skill, name: $0.string("name"), title: $0.string("name"),
                            detail: $0.string("description"))
        }
        return entries
    }

    private func use(_ prompt: HelixPrompt, at location: Int?) {
        if prompt.arguments.isEmpty {
            draft.place(prompt.body, at: location, through: slash)
        } else {
            draft.stepValues = [:]
            draft.step = .fill(prompt, at: location ?? draft.text.utf16.count, text: draft.text)
        }
    }

    private func run(_ entry: HelixSlashEntry, _ query: HelixSlashQuery) {
        if entry.kind == .skill {
            slash.replace(query.range, with: "Use the \(entry.name) skill. ")
            return
        }
        slash.replace(query.range, with: "")
        if entry.kind == .prompt {
            if let prompt = prompts.effective.first(where: { $0.name == entry.name }) {
                use(prompt, at: query.range.location)
            }
            return
        }
        switch entry.name {
        case "new": session.newChat()
        case "model": showModel = true
        case "prompts": session.openSettings("prompts")
        case "settings": session.openSettings()
        case "review":
            draft.stepValues = [:]
            draft.step = .review(folder: nil, at: query.range.location, text: draft.text)
        case "save":
            let body = draft.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !body.isEmpty {
                draft.stepValues = [:]
                draft.step = .save(body: body)
            }
        case "compact":
            guard let compact = usage.compact else { return }
            Task {
                do { _ = try await compact() }
                catch { session.failure = error.localizedDescription }
            }
        default: break
        }
    }

    private func attach(_ urls: [URL]) {
        guard !draft.sending, !urls.isEmpty else { return }
        writingMessage = true
        draft.attach(urls, referencing: true)
    }

    private func controls(answering: Bool) -> some View {
        // An answer has its own Send button. Never offer to send an unseen
        // draft, even if the user expanded Ask while writing a follow-up.
        let stopButton = answering || (active != nil && !hasMessage && draft.pendingPaste == 0)
        let canChange = active == nil && !session.otherAccount
        return HStack(spacing: 0) {
            HelixIconButton("plus", "Attach files or folders", id: "composer.attach",
                            hint: "Opens a file picker. You can select more than one item.", size: 28) {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = true
                panel.allowsMultipleSelection = true
                // The service must see a link to refuse one that leaves the project.
                panel.resolvesAliases = false
                panel.prompt = "Attach"
                if panel.runModal() == .OK { attach(panel.urls) }
            }

            if !answering { Spacer(minLength: 4) }

            usage
                .padding(.trailing, 4)

            modelButton(canChange)
                .layoutPriority(1)

            Spacer().frame(width: 8)

            if let run = active, !stopButton {
                // With text in the field the main button sends it, so Stop
                // steps aside and stays reachable.
                Button { session.stopTask(run) } label: {
                    RoundedRectangle(cornerRadius: 3).fill(Color.helixOutput).frame(width: 10, height: 10)
                        .frame(width: 30, height: 30)
                        .background(Color.helixTint, in: HelixShape(10, .continuous))
                        .contentShape(Rectangle())
                }
                .buttonStyle(HelixPressStyle())
                .disabled(session.working.contains("control-" + run.recordID) || !session.connected)
                .help("Stop task")
                .accessibilityLabel("Stop task")
                .accessibilityHint("Stops the current task and its subagents.")
                .questionControl("stop", in: "composer")
                .padding(.trailing, 7)
                .transition(.opacity)

                if hasMessage {
                    Menu { sendOptions(run) } label: {
                        HelixGlyph("chevron.down", size: 13)
                            .frame(width: 24, height: 30)
                            .contentShape(Rectangle())
                    }
                    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                    .disabled(!canSend)
                    .help("Choose when to send")
                    .accessibilityLabel("Send options")
                    .accessibilityHint("Choose whether to queue, interrupt or send at the next opportunity.")
                    .questionControl("send-options", in: "composer")
                }
            }
            if active != nil || !stopButton { mainButton(stops: stopButton) }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixConversation)
        .frame(height: 30)
    }

    /// One button. The arrow folds into the stop square when a run owns it.
    private func mainButton(stops: Bool) -> some View {
        let enabled = stops ? session.connected && !session.working.contains("control-" + (active?.recordID ?? "")) : canSend
        let title = stops ? "Stop task" : active == nil ? "Send message"
            : sendingWakesRun ? "Wake and send" : "Send at Best Moment"
        return Button {
            if stops { if let active { session.stopTask(active) } } else { submit() }
        } label: {
            ZStack {
                if draft.sending && active == nil {
                    HelixStrand(state: .queue).frame(width: 30)
                } else if sendingWakesRun && !stops {
                    ViewThatFits(in: .horizontal) {
                        Text("Wake & Send").font(type.medium(12)).fixedSize().padding(.horizontal, 10)
                        HelixGlyph(.send).frame(width: 30)
                    }
                } else {
                    HelixGlyph(.send)
                        .scaleEffect(stops ? 0.3 : 1).opacity(stops ? 0 : 1)
                        .frame(width: 30)
                }
                RoundedRectangle(cornerRadius: 3).frame(width: 10, height: 10)
                    .scaleEffect(stops ? 1 : 0.2).opacity(stops ? 1 : 0)
            }
            .foregroundStyle(enabled ? Color.helixSendInk : .helixMuted).frame(height: 30)
            .background(enabled ? Color.helixSend : Color.helixTint,
                        in: HelixShape(10, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(HelixPressStyle())
        .helixMotion(HelixMotion.spring, value: stops)
        .disabled(!enabled)
        .accessibilityLabel(draft.sending && active == nil ? "Starting" : title)
        .help(stops ? "Stop task" : active == nil ? "Return to send. Shift-Return for a new line." : sendingWakesRun
              ? "Return wakes this task and sends your message. Running commands keep going."
              : "Return sends at the next safe moment without stopping work.")
        .accessibilityHint(stops ? "Stops the current task and its subagents." : active == nil ? "Press Return to send."
                           : sendingWakesRun ? "Resumes the waiting task with this message." : "Sends at the next safe moment.")
        .questionControl(stops ? "stop" : "send", in: "composer")
        .contextMenu {
            if !stops, let run = active { sendOptions(run) }
        }
        .background {
            if !stops, enabled, let run = active {
                QueueShortcut(controller: slash) { submit(.afterTurn, to: run) }
            }
        }
    }

    @ViewBuilder private func sendOptions(_ run: HelixObject) -> some View {
        Button("Send at Best Moment") { submit(.nextSafe, to: run) }
        Button("Queue After Current Task") { submit(.afterTurn, to: run) }
            .keyboardShortcut(.return, modifiers: [.command, .shift])
        Divider()
        Text("Stops current work and all subagents")
        Button("Interrupt and Send", role: .destructive) { submit(.interrupt, to: run) }
    }

    /// A shortcut in a closed context menu needs its own key equivalent.
    /// Only the message editor can queue a draft, including during a wait.
    private struct QueueShortcut: NSViewRepresentable {
        let controller: HelixSlashController
        let send: () -> Void

        final class Key: NSView {
            weak var controller: HelixSlashController?
            var send: (() -> Void)?
            override func hitTest(_ point: NSPoint) -> NSView? { nil }
            override func performKeyEquivalent(with event: NSEvent) -> Bool {
                guard event.type == .keyDown, event.keyCode == 36,
                      event.modifierFlags.intersection([.command, .shift, .control, .option]) == [.command, .shift],
                      let editor = controller?.editor, window?.firstResponder === editor,
                      !editor.hasMarkedText(), let send else { return false }
                if !event.isARepeat { send() }
                return true
            }
        }

        func makeNSView(context: Context) -> Key { Key() }
        func updateNSView(_ key: Key, context: Context) {
            key.controller = controller
            key.send = send
        }
    }

    private var queueHeight: CGFloat {
        min(availableHeight < 540 ? 27 : 77, CGFloat(session.followups.count) * 27)
    }

    private var queuedMessages: some View {
        ScrollView {
            VStack(spacing: 4) {
                ForEach(session.followups, id: \.recordID) { item in
                    HStack(spacing: 7) {
                        let later = item.string("delivery") == HelixDelivery.afterTurn.rawValue
                        let accepted = item.string("status") == "accepted"
                        let status = accepted ? "Steering Astra…" : later ? "After this task"
                            : item.string("status") == "steering" ? "Sending to Astra…" : "Waiting for next step…"
                        Text(status).fontWeight(.medium).lineLimit(1).layoutPriority(1)
                        let text = item.string("text")
                        let files = item.strings("files").map { ($0 as NSString).lastPathComponent }
                        let places = HelixSession.places(item).map { [$0.name, $0.place].filter { !$0.isEmpty }.joined(separator: " ") }
                        let label = ([text] + places + files).filter { !$0.isEmpty }.joined(separator: " · ")
                        Text(verbatim: label).lineLimit(1).help(label)
                        Spacer(minLength: 0)
                        if !accepted {
                            if later {
                                Button("Send now") { session.sendNow(item) }
                                    .buttonStyle(.link).fixedSize()
                                    .help("Send at the next safe moment without stopping work.")
                            }
                            HelixIconButton("arrow.uturn.backward", "Return to draft", id: "composer.retract.\(item.recordID)",
                                            hint: "Moves this follow-up back into the message field.", size: 23) {
                                session.retract(item)
                            }.disabled(draft.sending)
                        }
                    }
                    .disabled(session.working.contains(item.recordID) || !session.connected)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .font(.callout)
        .foregroundStyle(.secondary)
        .frame(height: queueHeight)
        .padding(.horizontal, 10)
    }

    private var placeBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            LazyHStack(spacing: 7) {
                ForEach(draft.context) { place in
                    HelixContextChip(item: place, open: { HelixBrowserBroker.shared.openPlace(place) },
                                     remove: { session.removeContext(place, from: draft) })
                }
            }
            .padding(.horizontal, 4)
        }
        .frame(height: 28)
    }

    private var fileBar: some View {
        HelixDraftFiles(draft: draft) { path in
            session.removeAttachment(path, from: draft)
        }
    }

    private func submit(_ delivery: HelixDelivery = .nextSafe, to run: HelixObject? = nil) {
        guard canSend else { return }
        let target = run ?? active
        Task {
            do { try await session.submit(threadID, to: target, delivery: delivery) }
            catch { session.failure = error.localizedDescription }
        }
    }
}
