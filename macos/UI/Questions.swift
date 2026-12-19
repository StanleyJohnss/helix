import SwiftUI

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
                                Image(systemName: item.flag("approval") ? "lock.shield" : "questionmark.bubble")
                                    .font(.title3)
                                    .foregroundStyle(.secondary)
                                VStack(alignment: .leading, spacing: 4) {
                                    let title = session.threads.first { $0.recordID == item.string("thread") }?.string("title")
                                    Text(title ?? "Open chat").foregroundStyle(.secondary).font(.callout)
                                    Text(item.rows("items").first?.string("title") ?? "Review")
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
    var answerHeight: CGFloat = 0
    var readingDetail = false
    @State private var answers: [String: String] = [:]
    @State private var custom = Set<String>()
    @State private var contentHeight: CGFloat = 160
    @State private var collapsed = false
    private var folded: Bool { collapsed || readingDetail }
    @State private var moreBelow = false
    @FocusState private var focused: Bool

    private var pending: Bool { question.string("status") == "open" }
    private var approval: Bool { question.flag("approval") }
    private var sending: Bool { session.working.contains(question.recordID) }
    private var complete: Bool {
        !question.rows("items").isEmpty && question.rows("items").allSatisfy { item in
            let answer = answers[item.recordID, default: ""].trimmingCharacters(in: .whitespacesAndNewlines)
            return approval ? item.strings("options").contains(answer) : !answer.isEmpty
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            if pending {
                if !folded {
                    let height = answerHeight
                    ScrollView {
                        items
                            .padding(.vertical, 3)
                            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { contentHeight = $0 }
                            .onGeometryChange(for: Bool.self, of: {
                                $0.frame(in: .named("questionItems")).maxY > height + 1
                            }) { moreBelow = $0 }
                    }
                    .coordinateSpace(name: "questionItems")
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(height: min(contentHeight, answerHeight))
                    .disabled(sending)
                    actions
                }
            } else {
                items
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 13)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(pending ? Color.helixSurface : Color.helixTint, in: RoundedRectangle(cornerRadius: 17))
        .overlay {
            if pending {
                RoundedRectangle(cornerRadius: 17).strokeBorder(Color.helixComposerLine, lineWidth: 0.75)
            }
        }
        .onAppear { if pending { answers = session.answerDrafts[question.recordID] ?? [:] } }
    }

    private var header: some View {
        HStack(spacing: 8) {
            if pending {
                let queue = session.pendingQuestions
                let draft = session.draft(question.string("thread"))
                Label(approval ? "Approval required" : "Question", systemImage: approval ? "lock.shield" : "questionmark.bubble")
                    .font(.headline)
                    .focusable()
                    .focused($focused)
                    .accessibilityAddTraits(.isHeader)
                    .task(id: draft.questionFocus) {
                        // Only an explicit visit from Questions or a notification
                        // moves focus. A new question never interrupts typing.
                        guard let focus = draft.questionFocus, draft.questionID == question.recordID else { return }
                        await Task.yield()
                        guard draft.questionFocus == focus, !Task.isCancelled else { return }
                        draft.questionFocus = nil
                        if readingDetail { session.showActivity() }
                        collapsed = false
                        focused = true
                    }
                if child { agent }
                if folded, let first = question.rows("items").first {
                    Text(verbatim: first.string("title")).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 0)
                if queue.count > 1, let index = queue.firstIndex(where: { $0.recordID == question.recordID }) {
                    HStack(spacing: 3) {
                        HelixIconButton("chevron.left", "Previous question", size: 23) {
                            draft.questionID = queue[index - 1].recordID
                        }
                        .disabled(index == 0)
                        Text("\(index + 1) of \(queue.count)").monospacedDigit().font(.callout)
                        HelixIconButton("chevron.right", "Next question", size: 23) {
                            draft.questionID = queue[index + 1].recordID
                        }
                        .disabled(index == queue.count - 1)
                    }
                    .foregroundStyle(.secondary)
                }
                HelixIconButton(folded ? "chevron.up" : "chevron.down",
                                folded ? "Expand question" : "Collapse question", size: 23) {
                    if readingDetail {
                        session.showActivity()
                        collapsed = false
                    } else {
                        collapsed.toggle()
                    }
                }
                .foregroundStyle(.secondary)
            } else {
                Label(approval ? "Decision" : "Question", systemImage: approval ? "lock.shield" : "questionmark.bubble")
                    .font(.headline)
                if child { agent }
                Spacer()
                Text(question.string("status") == "answered" ? "Answered" : "No longer needed")
                    .foregroundStyle(.secondary).font(.callout)
            }
        }
    }

    private var agent: some View {
        Text("Agent · " + question.string("run").prefix(8)).foregroundStyle(.secondary).lineLimit(1)
    }

    private var items: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(question.rows("items"), id: \.recordID) { item in
                VStack(alignment: .leading, spacing: 6) {
                    Text(verbatim: item.string("title"))
                        .font(type.medium(min(type.size, 18)))
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                    if pending {
                        options(item)
                    } else if let answer = question.object("answers")[item.recordID] as? String {
                        Text(verbatim: answer).textSelection(.enabled)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var actions: some View {
        HStack {
            if approval {
                Text("Review the target and access before approving.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if moreBelow {
                Label("Scroll for more", systemImage: "arrow.down")
                    .font(.caption).foregroundStyle(.secondary)
                    .fixedSize()
            }
            Spacer()
            if sending { ProgressView().controlSize(.small) }
            Button(approval ? "Confirm Decision" : "Send Answer") {
                session.answer(question, answers)
            }
            .buttonStyle(.borderedProminent)
            .disabled(!complete || !session.connected || sending)
        }
    }

    private func choose(_ value: String, for id: String) {
        answers[id] = value
        session.answerDrafts[question.recordID] = answers
    }

    @ViewBuilder private func options(_ item: HelixObject) -> some View {
        let id = item.recordID
        let options = item.strings("options")
        let selected = answers[id, default: ""]
        ForEach(options.indices, id: \.self) { i in
            let option = options[i]
            let chosen = !custom.contains(id) && selected == option
            Button {
                custom.remove(id)
                choose(option, for: id)
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: chosen ? "largecircle.fill.circle" : "circle")
                        .foregroundStyle(chosen ? Color.accentColor : .secondary)
                    Text(verbatim: option).multilineTextAlignment(.leading)
                    if !approval && i == 0 {
                        Text("Recommended").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 3)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(chosen ? .isSelected : [])
        }
        if !approval {
            TextField(options.isEmpty ? "Your answer" : "Or write your own answer", text: Binding(
                get: {
                    let value = answers[id, default: ""]
                    return custom.contains(id) || !options.contains(value) ? value : ""
                },
                set: { custom.insert(id); choose($0, for: id) }
            ), axis: .vertical)
            .lineLimit(1...6)
            .textFieldStyle(.plain)
            .padding(.vertical, 6).padding(.horizontal, 9)
            .background(Color.helixCanvas.opacity(0.65), in: RoundedRectangle(cornerRadius: 8))
            .overlay { RoundedRectangle(cornerRadius: 8).strokeBorder(Color.helixComposerLine, lineWidth: 0.75) }
            .accessibilityLabel(item.string("title"))
        }
    }
}
