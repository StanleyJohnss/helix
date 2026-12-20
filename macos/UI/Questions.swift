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
    @MainActor func questionControl(_ id: String) -> some View {
        #if HELIX_UI_TESTING
        onGeometryChange(for: CGRect.self, of: { $0.frame(in: .global) }) { HelixSmoke.questionControls[id] = $0 }
        #else
        self
        #endif
    }
}

@MainActor struct HelixInbox: View {
    @ObservedObject var session: HelixSession

    var body: some View {
        if session.questions.isEmpty {
            ContentUnavailableView("No pending questions", systemImage: "checkmark.bubble")
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 9) {
                    ForEach(session.questions, id: \.recordID) { item in
                        Button {
                            session.showQuestion(item)
                        } label: {
                            HStack(alignment: .center, spacing: 14) {
                                Image(systemName: "questionmark.bubble")
                                    .font(.title3)
                                    .foregroundStyle(.secondary)
                                VStack(alignment: .leading, spacing: 4) {
                                    let title = session.threads.first { $0.recordID == item.string("thread") }?.string("title")
                                    Text(title ?? "Open chat").foregroundStyle(.secondary).font(.callout)
                                    Text(verbatim: item.rows("items").first?.string("title") ?? "Question")
                                        .fontWeight(.medium).lineLimit(3)
                                }
                                Spacer()
                                Image(systemName: "chevron.right").foregroundStyle(.secondary)
                            }
                            .padding(16)
                            .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 12))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(22).frame(maxWidth: 792)
            }
        }
    }
}

@MainActor struct HelixQuestion: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let question: HelixObject
    let child: Bool
    let answerHeight: CGFloat
    let readingDetail: Bool
    @State private var answers: [String: HelixReply]
    @State private var page: Int
    @Binding private var collapsed: Bool
    @State private var moreBelow = false
    @FocusState private var headerFocused: Bool
    @FocusState private var activeReply: String?

    init(session: HelixSession, question: HelixObject, child: Bool, answerHeight: CGFloat = 0,
         readingDetail: Bool = false, collapsed: Binding<Bool> = .constant(false)) {
        self.session = session
        self.question = question
        self.child = child
        self.answerHeight = answerHeight
        self.readingDetail = readingDetail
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
    private var folded: Bool { collapsed || readingDetail }
    private var items: [HelixObject] { question.rows("items") }
    private var last: Bool { page == items.count - 1 }
    private var promptType: HelixTypography {
        var result = type
        result.size = min(18, max(13, type.size - 1))
        return result
    }

    var body: some View {
        if pending, items.indices.contains(page) {
            let item = items[page]
            let draft = session.draft(question.string("thread"))
            Group {
                if folded {
                    HStack(spacing: 8) {
                        Button {
                            expand()
                        } label: {
                            Label("Answer question", systemImage: "questionmark.bubble")
                                .font(type.regular(13)).foregroundStyle(Color.helixConversation)
                                .padding(.horizontal, 10).frame(height: 29)
                                .overlay(Capsule(style: .circular).strokeBorder(Color.helixPanelLine))
                                .contentShape(Capsule(style: .circular))
                        }
                        .buttonStyle(.plain)
                        .questionControl("expand")
                        if child { agent }
                        Spacer(minLength: 0)
                        queueNavigation(draft)
                    }
                } else {
                    card(item, draft: draft)
                        .onExitCommand { collapsed = true }
                }
            }
            .task(id: draft.questionFocus) {
                // Incoming questions never interrupt typing. Explicit visits
                // from Questions or a notification focus the selected request.
                guard let focus = draft.questionFocus, draft.questionID == question.recordID else { return }
                await Task.yield()
                guard draft.questionFocus == focus, !Task.isCancelled else { return }
                draft.questionFocus = nil
                expand()
                headerFocused = true
            }
        } else if !pending {
            receipt
        }
    }

    private func expand() {
        if readingDetail { session.showActivity() }
        collapsed = false
    }

    private func card(_ item: HelixObject, draft: HelixDraft) -> some View {
        let border = RoundedRectangle(cornerRadius: 20, style: .continuous)
        return VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 8) {
                Label {
                    if items.count > 1 { Text("Question \(page + 1) of \(items.count)") }
                    else { Text("Question") }
                } icon: {
                    Image(systemName: "questionmark.bubble")
                }
                .font(type.regular(13)).fixedSize()
                .focusable().focused($headerFocused)
                .focusEffectDisabled()
                .accessibilityAddTraits(.isHeader)
                if child { agent }
                Spacer(minLength: 0)
                queueNavigation(draft)
                Button { collapsed = true } label: {
                    HStack(spacing: 5) {
                        if !draft.text.isEmpty || !draft.files.isEmpty {
                            Text("Show draft").font(type.regular(12)).lineLimit(1)
                        }
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .medium))
                            .frame(width: 23, height: 23)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Collapse the question to send a separate message (Esc)")
                .accessibilityLabel("Collapse question")
                .accessibilityHint("Show the message field")
                .questionControl("collapse")
            }
            .foregroundStyle(Color.helixOutput)
            .padding(.horizontal, 9).padding(.top, 3)
            .padding(.bottom, answerHeight < 100 ? 0 : 2)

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
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.helixSurface, in: border)
        .overlay(border.strokeBorder(Color.helixPanelLine, lineWidth: 0.8).allowsHitTesting(false))
    }

    @ViewBuilder private func queueNavigation(_ draft: HelixDraft) -> some View {
        let queue = session.pendingQuestions
        if queue.count > 1, let index = queue.firstIndex(where: { $0.recordID == question.recordID }) {
            HStack(spacing: 2) {
                HelixIconButton("chevron.left", "Previous request", size: 23) {
                    draft.questionID = queue[index - 1].recordID
                }
                .disabled(index == 0)
                Text("\(index + 1) / \(queue.count)").font(.callout.monospacedDigit())
                    .accessibilityLabel("Request \(index + 1) of \(queue.count)")
                HelixIconButton("chevron.right", "Next request", size: 23) {
                    draft.questionID = queue[index + 1].recordID
                }
                .disabled(index == queue.count - 1)
            }
            .foregroundStyle(Color.helixOutput)
            .fixedSize()
        }
    }

    private var agent: some View {
        Text("Agent · " + question.string("run").prefix(8)).font(.callout)
            .foregroundStyle(Color.helixOutput).lineLimit(1)
    }

    private func prompt(_ item: HelixObject) -> some View {
        Text(verbatim: item.string("title"))
            .font(promptType.body)
            .lineSpacing(3)
            .foregroundStyle(Color.helixConversation)
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
    }

    private func contents(_ item: HelixObject) -> some View {
        let options = item.strings("options")
        return VStack(alignment: .leading, spacing: 2) {
            prompt(item)
                .padding(.horizontal, 9)
                .padding(.bottom, options.isEmpty ? 0 : 5)
            ForEach(options.indices, id: \.self) { index in
                let option = options[index]
                let chosen = answers[item.recordID] == .text(option)
                Button {
                    choose(chosen ? "" : option, for: item)
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: chosen ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(chosen ? Color.helixConversation : Color.helixControl)
                            .accessibilityHidden(true)
                        Text(verbatim: option)
                            .font(promptType.body)
                            .foregroundStyle(Color.helixConversation)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                        if item["recommended"] as? String == option {
                            Text("Recommended").font(.caption).foregroundStyle(Color.helixOutput)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 9).padding(.vertical, 6)
                    .background(chosen ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 9))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .questionControl("option-\(index)")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func reply(_ item: HelixObject) -> some View {
        let shape = RoundedRectangle(cornerRadius: 13, style: .continuous)
        return HStack(spacing: 8) {
            Image(systemName: "pencil")
                .font(.system(size: 14))
                .foregroundStyle(Color.helixControl)
                .accessibilityHidden(true)
            TextField("Reply…", text: Binding(
                get: { answers[item.recordID]?.input ?? "" },
                set: { choose($0, for: item) }
            ), prompt: Text("Reply…").font(promptType.body).foregroundStyle(Color.helixControl), axis: .vertical)
            .font(promptType.body)
            .textFieldStyle(.plain)
            .lineLimit(1...(answerHeight < 180 ? 2 : 4))
            .foregroundStyle(Color.helixConversation)
            .accessibilityLabel(item.string("title"))
            .focused($activeReply, equals: item.recordID)
            .focusEffectDisabled()
            .onSubmit { advance(item) }
            .disabled(sending)
            if page > 0 {
                Button("Back") { go(to: page - 1) }
                    .buttonStyle(.plain)
                    .disabled(sending)
                    .fixedSize()
                    .questionControl("back")
            }
            Button {
                advance(item, skipping: true)
            } label: {
                Text(last && page > 0 ? "Skip & Send" : "Skip")
                    .foregroundStyle(Color.helixConversation)
                    .padding(.horizontal, 10).frame(height: 28)
                    .overlay(Capsule(style: .circular).strokeBorder(Color.helixComposerLine))
                    .contentShape(Capsule(style: .circular))
            }
            .buttonStyle(.plain)
            .fixedSize()
            .disabled(!canAdvance || hasText(item))
            .questionControl("skip")
            .help(hasText(item) ? "Clear the reply to skip this question" : "Skip this question without choosing an answer")
            submitButton(item).questionControl("submit")
        }
        .font(type.regular(13))
        .padding(.leading, 12).padding(.trailing, 8).padding(.vertical, 7)
        .background(Color.helixTint.opacity(0.4), in: shape)
        .overlay(shape.strokeBorder(activeReply == item.recordID ? Color.helixConversation : Color.helixComposerLine, lineWidth: 1)
            .allowsHitTesting(false))
    }

    private func go(to index: Int) {
        guard items.indices.contains(index) else { return }
        page = index
        activeReply = items[index].recordID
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
              skipping != hasText(item) else { return }
        var draft = answers
        if skipping {
            draft[item.recordID] = .skipped
            answers = draft
            session.answerDrafts[question.recordID] = draft
        }
        if last { session.answer(question, draft) }
        else { go(to: page + 1) }
    }

    private func submitButton(_ item: HelixObject) -> some View {
        let enabled = canAdvance && hasText(item)
        let label = last ? "Send" : "Next"
        return Button {
            advance(item)
        } label: {
            HStack(spacing: 5) {
                if sending { ProgressView().controlSize(.mini) }
                Text(label)
            }
            .font(type.medium(13))
            .foregroundStyle(Color.helixCanvas)
            .padding(.horizontal, 10).frame(height: 28)
            .background(Color.helixConversation.opacity(enabled ? 1 : 0.72), in: Capsule(style: .circular))
            .contentShape(Capsule(style: .circular))
        }
        .buttonStyle(.plain)
        .fixedSize()
        .disabled(!enabled)
    }

    private var receiptStatus: String {
        guard question.string("status") == "answered" else { return "No longer needed" }
        return items.allSatisfy { question.object("answers")[$0.recordID] is NSNull } ? "Skipped" : "Answered"
    }

    private var receipt: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack {
                Label("Question", systemImage: "questionmark.bubble").font(type.regular(13))
                if child { agent }
                Spacer()
                Text(receiptStatus).font(.callout)
            }
            .foregroundStyle(Color.helixOutput)
            ForEach(items, id: \.recordID) { item in
                prompt(item)
                if let answer = question.object("answers")[item.recordID] as? String {
                    Text(verbatim: answer).font(promptType.body).textSelection(.enabled)
                } else if items.count > 1, question.object("answers")[item.recordID] is NSNull {
                    Text("Skipped").font(.callout).foregroundStyle(Color.helixOutput)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 17))
    }
}
