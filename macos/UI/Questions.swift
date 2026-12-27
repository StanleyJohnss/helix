import SwiftUI

/// A missing entry is still open. Only the Skip button writes a null entry.
enum HelixReply: Codable, Equatable {
    case text(String)
    case skipped

    var input: String {
        if case let .text(value) = self { return value }
        return ""
    }

    var complete: Bool {
        self == .skipped || !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var wire: Any {
        if case let .text(value) = self { return value }
        return NSNull()
    }

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        self = value.decodeNil() ? .skipped : .text(try value.decode(String.self))
    }

    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        switch self {
        case let .text(text): try value.encode(text)
        case .skipped: try value.encodeNil()
        }
    }
}

extension View {
    @MainActor func questionControl(_ id: String, in scope: String = "ask") -> some View {
        let control = accessibilityIdentifier("helix.\(scope).\(id)")
        #if HELIX_UI_TESTING
        return control.background(HelixControlProbe(id: id).id(id))
        #else
        return control
        #endif
    }
}

@MainActor struct HelixQuestion<Controls: View>: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let question: HelixObject
    let child: Bool
    let answerHeight: CGFloat
    let controls: Controls
    @State private var answers: [String: HelixReply]
    @State private var page: Int
    @Binding private var collapsed: Bool
    @State private var moreBelow = false
    /// Questions answered in the text field, whose text may match an option.
    @State private var typed: Set<String> = []
    @State private var focusOnOpen = false
    @State private var replySelection: NSRange?
    @FocusState private var headerFocused: Bool
    @FocusState private var activeReply: String?

    init(session: HelixSession, question: HelixObject, child: Bool, answerHeight: CGFloat,
         collapsed: Binding<Bool>, @ViewBuilder controls: () -> Controls) {
        self.session = session
        self.question = question
        self.child = child
        self.answerHeight = answerHeight
        self.controls = controls()
        _collapsed = collapsed
        let draft = session.answerDrafts[question.recordID] ?? [:]
        _answers = State(initialValue: draft)
        let items = question.rows("items")
        _page = State(initialValue: items.firstIndex {
            draft[$0.recordID]?.complete != true
        } ?? max(0, items.count - 1))
    }

    private var pending: Bool { question.string("status") == "open" }
    private var sending: Bool { session.working.contains(question.recordID) }
    private var items: [HelixObject] { question.rows("items") }
    private var last: Bool { page == items.count - 1 }
    private var promptType: HelixTypography {
        var result = type
        result.size = min(18, type.size)
        return result
    }

    var body: some View {
        if pending, items.indices.contains(page) {
            let item = items[page]
            let draft = session.draft(question.string("thread"))
            Group {
                if collapsed {
                    HStack(spacing: 8) {
                        Button {
                            expand()
                        } label: {
                            Label { Text("Answer question") } icon: { HelixStrand(state: .ask) }
                                .font(type.medium(13)).foregroundStyle(Color.helixConversation)
                                .padding(.horizontal, 6).frame(height: 28)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Answer question")
                        .accessibilityValue(item.string("title"))
                        .accessibilityHint("Opens the question and keeps your message draft.")
                        .questionControl("expand")
                        if child { HelixQuestionAgent(session: session, question: question) }
                        Spacer(minLength: 0)
                        queueNavigation(draft)
                    }
                } else {
                    card(item, draft: draft)
                        .onExitCommand { if session.mainWindow?.helixComposing != true { collapse(draft) } }
                }
            }
            .task(id: draft.questionFocus) {
                // Incoming questions never interrupt typing. Explicit visits
                // from the sidebar, a shortcut or a notification focus the selected request.
                guard let focus = draft.questionFocus, draft.questionID == question.recordID else { return }
                await Task.yield()
                guard draft.questionFocus == focus, !Task.isCancelled else { return }
                draft.questionFocus = nil
                expand()
            }
        }
    }

    private func collapse(_ draft: HelixDraft) {
        if activeReply != nil, let editor = session.mainWindow?.firstResponder as? NSTextView {
            replySelection = editor.selectedRange()
        }
        collapsed = true
        draft.focus += 1
    }

    private func expand() {
        if collapsed {
            focusOnOpen = true
            collapsed = false
        } else {
            focusQuestion()
        }
    }

    private func focusQuestion() {
        go(to: page)
        let item = items[page]
        guard activeReply == item.recordID, hasOwnText(item) else { return }
        // SwiftUI selects the whole text on keyboard focus. Resuming an
        // answer should not replace what the user wrote before folding it.
        if replySelection == nil { replySelection = NSRange(location: ownText(item).utf16.count, length: 0) }
    }

    private func card(_ item: HelixObject, draft: HelixDraft) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                HStack(spacing: 6) {
                    HelixStrand(state: .ask)
                    Text("Question").font(type.medium(13))
                    if items.count > 1 {
                        Text("\(page + 1) / \(items.count)")
                            .font(type.regular(12)).monospacedDigit()
                            .foregroundStyle(Color.helixOutput)
                    }
                }
                .foregroundStyle(Color.helixConversation)
                .fixedSize()
                .focusable().focused($headerFocused)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("helix.ask.header")
                .accessibilityLabel("Question \(page + 1) of \(items.count)")
                .accessibilityHint(item.strings("options").isEmpty ? "Enter your answer below."
                                   : "Use the numbered keys to select an option, then confirm your answer.")
                // Scope shortcuts to the header. Neither an incoming request
                // nor typing a digit in a text field should pick an option.
                .onKeyPress(phases: .down) { key in
                    guard key.modifiers.isEmpty else { return .ignored }
                    if key.key == .return, hasText(item) {
                        advance(item)
                        return .handled
                    }
                    let options = item.strings("options")
                    guard let number = Int(key.characters), (1...9).contains(number),
                          options.indices.contains(number - 1) else { return .ignored }
                    pick(options[number - 1], for: item)
                    return .handled
                }
                .task {
                    guard focusOnOpen else { return }
                    focusOnOpen = false
                    focusQuestion()
                }
                if child { HelixQuestionAgent(session: session, question: question) }
                Spacer(minLength: 0)
                queueNavigation(draft)
                Button { collapse(draft) } label: {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 6) {
                            Text(draft.hasMessage ? "Show draft" : "Write message").font(type.regular(12))
                            Image(systemName: "chevron.down").accessibilityHidden(true)
                        }
                        .fixedSize()
                        Image(systemName: "chevron.down").accessibilityHidden(true)
                    }
                    .font(.system(size: 11, weight: .medium))
                    .frame(minWidth: 22, minHeight: 24)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Write a separate message (Esc)")
                .accessibilityLabel("Collapse question")
                .accessibilityHint("Show the message field")
                .questionControl("collapse")
            }
            .foregroundStyle(Color.helixOutput)
            .padding(.horizontal, 6)

            // Measure the prompt in the same layout pass as the composer.
            // A short question never reserves space for a long scrolling form.
            ViewThatFits(in: .vertical) {
                contents(item).fixedSize(horizontal: false, vertical: true)
                ScrollView {
                    contents(item)
                        .padding(.trailing, 16)
                        .onGeometryChange(for: Bool.self, of: {
                            $0.frame(in: .named("questionItems")).maxY > answerHeight + 1
                        }) { moreBelow = $0 }
                }
                .coordinateSpace(name: "questionItems")
                .scrollBounceBehavior(.basedOnSize)
                .scrollIndicators(.visible)
                .overlay(alignment: .bottomTrailing) {
                    if moreBelow {
                        Image(systemName: "arrow.down")
                            .font(.caption).foregroundStyle(Color.helixOutput)
                            .accessibilityLabel("Scroll for more")
                            .accessibilityIdentifier("helix.ask.moreBelow")
                            .padding(.trailing, 8)
                    }
                }
                .onDisappear { moreBelow = false }
            }
            .frame(maxHeight: answerHeight, alignment: .top)
            .fixedSize(horizontal: false, vertical: true)
            .id(item.recordID)
            .disabled(sending)

            reply(item).id(page)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 0) {
                    controls
                    Spacer(minLength: 18)
                    actions(item)
                }
                VStack(alignment: .trailing, spacing: 6) {
                    actions(item)
                    controls.frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .padding(.horizontal, 4).padding(.bottom, 3)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func queueNavigation(_ draft: HelixDraft) -> some View {
        let queue = session.pendingQuestions
        if queue.count > 1, let index = queue.firstIndex(where: { $0.recordID == question.recordID }) {
            HStack(spacing: 2) {
                HelixIconButton("chevron.left", "Previous request", id: "ask.previousRequest",
                                hint: "Shows the previous pending request in this chat.", size: 23) {
                    draft.questionID = queue[index - 1].recordID
                }
                .disabled(index == 0)
                Text("\(index + 1) / \(queue.count)").font(.callout.monospacedDigit())
                    .accessibilityLabel("Request \(index + 1) of \(queue.count)")
                HelixIconButton("chevron.right", "Next request", id: "ask.nextRequest",
                                hint: "Shows the next pending request in this chat.", size: 23) {
                    draft.questionID = queue[index + 1].recordID
                }
                .disabled(index == queue.count - 1)
            }
            .foregroundStyle(Color.helixOutput)
            .fixedSize()
        }
    }

    private func contents(_ item: HelixObject) -> some View {
        let options = item.strings("options")
        return VStack(alignment: .leading, spacing: 2) {
            HelixQuestionPrompt(title: item.string("title"), type: promptType)
                .padding(.horizontal, 9)
                .padding(.bottom, options.isEmpty ? 0 : 5)
            ForEach(options.indices, id: \.self) { index in
                let option = options[index]
                let chosen = answers[item.recordID] == .text(option) && !typed.contains(item.recordID)
                Button { pick(option, for: item) } label: {
                    HelixOption(title: option, chosen: chosen, recommended: item["recommended"] as? String == option,
                                shortcut: index < 9 ? index + 1 : nil, showsShortcut: headerFocused, font: promptType.body)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: option))
                .accessibilityValue(item["recommended"] as? String == option ? "Recommended" : "")
                .accessibilityHint(last ? "Selects this answer. Choose Send to confirm." : "Selects this answer. Choose Next to continue.")
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .questionControl("option-\(index)")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func reply(_ item: HelixObject) -> some View {
        let placeholder = item.strings("options").isEmpty ? "Your answer" : "Other…"
        let editing = activeReply == item.recordID
        let border = HelixShape(10, .continuous)
        return TextField(placeholder, text: Binding(
            get: { ownText(item) },
            // A final write when focus leaves the field must not erase a choice.
            set: {
                guard !sending, $0 != ownText(item) else { return }
                typed.insert(item.recordID)
                choose($0, for: item)
            }
        ), prompt: Text(placeholder).font(promptType.body).foregroundStyle(Color.helixPlaceholder), axis: .vertical)
        .font(promptType.body)
        .textFieldStyle(.plain)
        .lineLimit(1...(answerHeight < 180 ? 2 : 4))
        .foregroundStyle(Color.helixConversation)
        .accessibilityLabel(item.string("title"))
        .accessibilityHint(last ? "Return submits your answer." : "Return advances to the next question.")
        .focused($activeReply, equals: item.recordID)
        .task(id: activeReply) {
            guard activeReply == item.recordID, let range = replySelection else { return }
            await Task.yield()
            guard !Task.isCancelled, let editor = session.mainWindow?.firstResponder as? NSTextView,
                  editor.isFieldEditor, !editor.hasMarkedText(), editor.string == ownText(item),
                  NSMaxRange(range) <= editor.string.utf16.count else { return }
            replySelection = nil
            editor.setSelectedRange(range)
        }
        .focusEffectDisabled()
        .onSubmit { advance(item) }
        .disabled(sending)
        .questionControl("answer")
        .padding(.horizontal, 11).padding(.vertical, 8)
        .frame(minHeight: 36)
        .background(Color.helixCanvas, in: border)
        .overlay {
            border.strokeBorder(editing ? Color.helixMint : .helixComposerLine, lineWidth: editing ? 1.5 : 1)
                .allowsHitTesting(false)
        }
    }

    private func actions(_ item: HelixObject) -> some View {
        HStack(spacing: 14) {
            Button(last && page > 0 ? "Skip and send" : "Skip") { advance(item, skipping: true) }
                .disabled(!canAdvance || hasOwnText(item))
                .questionControl(last && page > 0 ? "skip-last" : "skip")
                .accessibilityHint(last && page > 0 ? "Skips this question and sends your other answers." : "Leaves this question unanswered.")
                .help(hasOwnText(item) ? "Clear the reply to skip this question" : "Skip this question without choosing an answer")
            if page > 0 {
                Button("Back") { go(to: page - 1) }
                    .disabled(sending)
                    .accessibilityHint("Returns to the previous question.")
                    .questionControl("back")
            }
            Button { advance(item) } label: {
                HStack(spacing: 5) {
                    if sending { ProgressView().controlSize(.mini).accessibilityHidden(true) }
                    Text(last ? "Send" : "Next")
                }
            }
            .buttonStyle(.helixPrimary)
            .disabled(!canAdvance || !hasText(item))
            .accessibilityLabel(last ? "Send answer" : "Next question")
            .accessibilityHint(last ? "Sends your answers to Astra." : "Keeps this answer and moves to the next question.")
            .questionControl("submit")
        }
        .buttonStyle(HelixTextButtonStyle())
        .font(type.regular(13))
        .fixedSize()
    }

    private func ownText(_ item: HelixObject) -> String {
        let answer = answers[item.recordID]?.input ?? ""
        return !typed.contains(item.recordID) && item.strings("options").contains(answer) ? "" : answer
    }

    private func hasOwnText(_ item: HelixObject) -> Bool { hasText(item) && !ownText(item).isEmpty }

    private func pick(_ option: String, for item: HelixObject) {
        guard !sending else { return }
        typed.remove(item.recordID)
        choose(option, for: item)
        activeReply = nil
        headerFocused = true
    }

    private func go(to index: Int) {
        guard items.indices.contains(index) else { return }
        page = index
        let item = items[index]
        let editing = item.strings("options").isEmpty || hasOwnText(item)
        activeReply = editing ? item.recordID : nil
        headerFocused = !editing
    }

    private func choose(_ value: String, for item: HelixObject) {
        guard !sending, value != (answers[item.recordID]?.input ?? "") else { return }
        answers[item.recordID] = .text(value)
        session.answerDrafts[question.recordID] = answers
    }

    private func hasText(_ item: HelixObject) -> Bool {
        guard let answer = answers[item.recordID] else { return false }
        return answer != .skipped && answer.complete
    }

    private var canAdvance: Bool {
        !sending && (!last || (session.connected && items.dropLast().allSatisfy {
            answers[$0.recordID]?.complete == true
        }))
    }

    private func advance(_ item: HelixObject, skipping: Bool = false) {
        guard canAdvance, items.indices.contains(page), items[page].recordID == item.recordID,
              skipping ? !hasOwnText(item) : hasText(item) else { return }
        var draft = answers
        if skipping {
            draft[item.recordID] = .skipped
            answers = draft
            session.answerDrafts[question.recordID] = draft
        }
        if last { session.answer(question, draft) }
        else { go(to: page + 1) }
    }
}

extension Dictionary where Key == String, Value == Any {
    var questionID: String {
        let data = object("data")
        return data.string("question", data.string("question_id"))
    }
}

/// One history row, independent of the turn's disclosure and the composer's draft.
@MainActor struct HelixQuestionReceipt: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let question: HelixObject
    var child = false

    var body: some View {
        let answers = question.object("answers")
        let items = question.rows("items")
        let answered = question.string("status") == "answered"
        let hasReply = answered && items.contains { answers[$0.recordID] is String }
        VStack(alignment: .leading, spacing: 10) {
            if child { HelixQuestionAgent(session: session, question: question) }
            ForEach(items, id: \.recordID) { item in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        HelixQuestionPrompt(title: item.string("title"), type: type, ink: .helixOutput)
                        if !(answers[item.recordID] is String) {
                            Text(answered ? "Skipped" : "No longer needed")
                                .font(type.regular(12)).foregroundStyle(Color.helixMuted).fixedSize()
                        }
                    }
                    if let text = answers[item.recordID] as? String {
                        HStack(alignment: .firstTextBaseline, spacing: 7) {
                            Image(systemName: "arrow.turn.down.right").font(.system(size: 11, weight: .medium))
                                .foregroundStyle(Color.helixAccentText).accessibilityHidden(true)
                            Text(verbatim: text).font(type.body).lineSpacing(type.leading)
                                .foregroundStyle(Color.helixConversation)
                                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                                .accessibilityLabel("Your answer, " + text)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, hasReply ? 13 : 0)
        .padding(.vertical, hasReply ? 10 : 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            if hasReply {
                HelixShape(12).fill(Color.helixMint.opacity(0.045))
                    .overlay { HelixShape(12).strokeBorder(Color.helixFrame) }
            }
        }
    }
}

private struct HelixRadio: View {
    let chosen: Bool
    var lit = false

    var body: some View {
        Circle().strokeBorder(chosen || lit ? Color.helixMint : .helixControl, lineWidth: chosen ? 4.5 : 1.4)
            .frame(width: 14, height: 14)
            .helixMotion(value: chosen)
            .accessibilityHidden(true)
    }
}

private struct HelixOption: View {
    let title: String
    let chosen: Bool
    let recommended: Bool
    let shortcut: Int?
    let showsShortcut: Bool
    let font: Font
    @State private var hover = false

    var body: some View {
        HStack(spacing: 10) {
            HelixRadio(chosen: chosen, lit: hover)
            Text(verbatim: title).font(font).foregroundStyle(Color.helixConversation)
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            if recommended {
                Text("Recommended").font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Color.helixAccentText)
                    .padding(.horizontal, 7).padding(.vertical, 3)
                    .background(Color.helixMint.opacity(0.1), in: HelixShape(6))
                    .fixedSize()
            }
            if let shortcut {
                Text(String(shortcut)).font(.caption.monospacedDigit())
                    .foregroundStyle(Color.helixMuted)
                    .frame(width: 16, height: 18)
                    .overlay { HelixShape(4).strokeBorder(Color.helixFrame) }
                    .opacity(showsShortcut ? 1 : 0)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 9).padding(.vertical, 6)
        .frame(minHeight: 32)
        .background(chosen ? Color.helixMint.opacity(0.09) : hover ? .helixHover : .clear, in: HelixShape(9, .continuous))
        .contentShape(Rectangle())
        .onHover { hover = $0 }
    }
}

private struct HelixTextButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.fontWeight(.medium).fixedSize()
            .foregroundStyle(configuration.isPressed ? Color.helixConversation : .helixOutput)
            .opacity(enabled ? 1 : 0.45)
            .frame(height: 22).contentShape(Rectangle())
    }
}

struct HelixQuestionPrompt: View {
    let title: String
    let type: HelixTypography
    var ink: Color = .helixConversation

    var body: some View {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let text = (try? AttributedString(markdown: title, options: options)) ?? AttributedString(title)
        Text(type.styled(text, at: type.size))
            .font(type.body)
            .lineSpacing(3)
            .foregroundStyle(ink)
            .tint(.helixAccentText)
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
    }
}

@MainActor struct HelixQuestionAgent: View {
    let session: HelixSession
    let question: HelixObject

    private var agent: HelixActivityItem? {
        let id = question.string("run")
        // A question can outlive its agent's entry in recent activity.
        guard let run = session.run(id: id), !run.string("parent").isEmpty,
              run.string("thread") == session.threadID else { return nil }
        let row = session.snapshot.rows("subagents").first { $0.string("run", $0.recordID) == id } ?? run
        return HelixActivityItem(kind: .subagent, record: row, thread: run.string("thread"),
                                 hue: session.agentHues[id] ?? .azure)
    }

    var body: some View {
        if let agent {
            Button { session.showActivity(agent) } label: {
                HStack(spacing: 5) {
                    Circle().fill(agent.hue.color).frame(width: 6, height: 6).accessibilityHidden(true)
                    Text(verbatim: agent.title).lineLimit(1)
                }
                .font(.callout)
                .foregroundStyle(Color.helixOutput)
                .padding(.horizontal, 7).padding(.vertical, 3)
                .background(agent.hue.color.opacity(0.09), in: HelixShape(7))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("View agent activity, " + agent.title)
            .accessibilityIdentifier("helix.ask.agent." + question.recordID)
            .accessibilityHint("Shows the agent’s activity for this question.")
            .help("View agent activity")
        }
    }
}
