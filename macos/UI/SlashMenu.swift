import AppKit
import SwiftUI

/// A step the composer asks for before text reaches the draft.
enum HelixPromptStep: Equatable {
    /// `text` is the draft at the time, to tell whether `at` still holds.
    case fill(HelixPrompt, at: Int, text: String)
    /// `body` stands in once the draft is sent or emptied.
    case save(body: String, sent: Bool = false)
    /// `folder` is a linked folder, nil the project's main one.
    case review(folder: String?, at: Int, text: String)

    var id: String {
        if case .fill(let prompt, _, _) = self { return "fill-" + prompt.id }
        if case .review(let folder, _, _) = self { return "review-" + (folder ?? "") }
        return "save"
    }
}

/// Connects the slash state machine to the native text view.
@MainActor final class HelixSlashController: ObservableObject {
    /// The composer and this controller serve every chat. The list, the editor and
    /// the text it changes belong to one draft.
    @Published private var known: (draft: ObjectIdentifier?, state: HelixSlashState) = (nil, .init())
    private(set) var state: HelixSlashState {
        get { known.draft == draft.map(ObjectIdentifier.init) ? known.state : .init() }
        set { known = (draft.map(ObjectIdentifier.init), newValue) }
    }
    /// The draft of the chat that is open.
    weak var draft: HelixDraft? { didSet { if draft !== oldValue { editor = nil } } }
    /// The list is out of sight while a step asks for values.
    var blocked: () -> Bool = { false }
    private(set) weak var editor: NSTextView?
    var source: () -> [HelixSlashEntry] = { [] }
    var choose: (HelixSlashEntry, HelixSlashQuery) -> Void = { _, _ in }

    var matches: [HelixSlashEntry] {
        guard let query = state.query, !blocked() else { return [] }
        return HelixSlashEntry.matches(source(), query: query.query)
    }

    func edit(_ text: NSTextView, of draft: HelixDraft) {
        // Quick entry has one draft and names it here.
        if self.draft == nil { self.draft = draft }
        if draft === self.draft { editor = text }
    }

    func update(_ text: NSTextView) {
        // The editor of the last chat can still report a change.
        guard text === editor else { return }
        let range = text.selectedRange()
        var next = state
        next.update(text: text.string, caret: range.length == 0 ? range.location : 0, marked: text.hasMarkedText())
        state = next
    }

    /// True when the list took the key.
    func handle(_ selector: Selector, _ text: NSTextView) -> Bool {
        let rows = matches
        var next = state
        guard let action = next.handle(selector, marked: text.hasMarkedText(), count: rows.count) else { return false }
        state = next
        switch action {
        case .choose(let index): take(rows[index])
        case .moved: announce(rows[next.selected].title)
        case .dismiss: break
        }
        return true
    }

    func take(_ entry: HelixSlashEntry) {
        guard let query = state.query else { return }
        choose(entry, query)
    }

    /// Goes through the text view, so Undo brings the old text back.
    func replace(_ range: NSRange, with string: String) {
        guard let editor, NSMaxRange(range) <= editor.string.utf16.count else { return }
        editor.window?.makeFirstResponder(editor)
        editor.insertText(string, replacementRange: range)
    }

    /// False when the editor is not on screen to take the text.
    func edits(_ draft: HelixDraft) -> Bool {
        draft === self.draft && editor?.window != nil && editor?.isEditable == true
    }

    func focusEditor(of draft: HelixDraft) {
        if draft === self.draft, let editor { editor.window?.makeFirstResponder(editor) }
    }

    private func announce(_ title: String) {
        guard let window = editor?.window else { return }
        NSAccessibility.post(element: window, notification: .announcementRequested, userInfo: [
            .announcement: title, .priority: NSAccessibilityPriorityLevel.high.rawValue
        ])
    }
}

/// The list and the argument fields sit on top of the composer.
struct HelixSlashPanel: View {
    @ObservedObject var slash: HelixSlashController
    let maxHeight: CGFloat
    @Environment(\.helixType) private var type

    var body: some View {
        let items = slash.matches
        if !items.isEmpty {
            frame { list(items) }
        }
    }

    private func list(_ items: [HelixSlashEntry]) -> some View {
        let selected = min(slash.state.selected, items.count - 1)
        let height = items.indices.reduce(CGFloat(12)) { total, index in
            total + 30 + (index == 0 || items[index - 1].kind != items[index].kind ? 22 : 0)
        }
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(items.enumerated()), id: \.element.id) { offset, item in
                        if offset == 0 || items[offset - 1].kind != item.kind { heading(item.kind) }
                        row(item, selected: offset == selected)
                    }
                }
                .padding(6)
            }
            .frame(height: min(maxHeight, height))
            .onChange(of: selected) { if items.indices.contains(selected) { proxy.scrollTo(items[selected].id) } }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Commands and prompts")
        .accessibilityIdentifier("helix.composer.commands")
    }

    private func heading(_ kind: HelixSlashEntry.Kind) -> some View {
        Text(kind == .command ? "Commands" : kind == .prompt ? "Saved prompts" : "Skills")
            .font(type.medium(11)).foregroundStyle(Color.helixMuted)
            .padding(.horizontal, 10).frame(height: 22, alignment: .bottom).padding(.bottom, 0)
            .accessibilityAddTraits(.isHeader)
    }

    private func row(_ item: HelixSlashEntry, selected: Bool) -> some View {
        Button { slash.take(item) } label: {
            HStack(spacing: 10) {
                Text(verbatim: item.kind == .command ? item.title : "/" + item.name)
                    .font(type.medium(13)).lineLimit(1).layoutPriority(1)
                Text(verbatim: item.detail).font(type.regular(12)).foregroundStyle(Color.helixMuted)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 10).frame(height: 30)
            .background(selected ? Color.helixSelection : .clear, in: HelixShape(8, .continuous))
            .helixSelectionMark(selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusable(false)
        .id(item.id)
        .accessibilityIdentifier("helix.composer.command.\(item.id)")
        .accessibilityHint("Return or Tab accepts the selected item.")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func frame(@ViewBuilder _ content: () -> some View) -> some View {
        content()
            .background(Color.helixComposer)
            .clipShape(HelixShape(14, .continuous))
            .overlay(HelixShape(14, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
            .foregroundStyle(Color.helixConversation)
    }
}

/// One field per argument of a prompt, or the name of a new one.
struct HelixPromptStepView: View {
    @ObservedObject var slash: HelixSlashController
    @ObservedObject var draft: HelixDraft
    let step: HelixPromptStep
    let transport: Transport
    let project: HelixObject?
    let ready: Bool
    let send: () -> Void
    @StateObject private var prompts = HelixPrompts()
    @State private var saving = false
    @State private var failure = ""
    @FocusState private var focused: String?
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: title).font(type.medium(13)).accessibilityAddTraits(.isHeader)
                Spacer()
                HelixIconButton("xmark", "Cancel", id: "prompt.cancel",
                                hint: "Closes the prompt form and returns to the message.", size: 23) { cancel() }
            }
            switch step {
            case .fill(let prompt, _, _):
                ScrollView {
                    VStack(spacing: 6) {
                        ForEach(prompt.arguments, id: \.self) { argument in
                            field(argument, argument, value(argument))
                                .onSubmit { advance(prompt, from: argument) }
                        }
                    }
                }
                .frame(height: min(176, CGFloat(prompt.arguments.count) * 36))
                HStack {
                    Text("Return moves to the next field. The text is not sent.")
                        .font(type.regular(11.5)).foregroundStyle(Color.helixMuted)
                    Spacer()
                    Button("Insert") { insert(prompt) }.buttonStyle(.helixPrimary)
                        .accessibilityIdentifier("helix.prompt.insert")
                }
            case .review(let folder, _, _):
                HelixReviewFields(draft: draft, insert: review, folder: folder, ready: ready)
            case .save(let body, let sent):
                field("name", "Name", value("name")).onSubmit { save(body, sent) }
                field("summary", "Description (optional)", value("summary")).onSubmit { save(body, sent) }
                HStack(spacing: 10) {
                    if let project {
                        Toggle("Only in " + project.string("name"), isOn: Binding(
                            get: { draft.stepValues["local"] != nil }, set: { draft.stepValues["local"] = $0 ? "yes" : nil }
                        )).toggleStyle(.checkbox)
                    }
                    Text(verbatim: failure.isEmpty ? "Use {{name}} in the text for a field." : failure)
                        .font(type.regular(11.5))
                        .foregroundStyle(failure.isEmpty ? Color.helixMuted : .helixBad)
                    Spacer()
                    Button("Save Prompt") { save(body, sent) }.buttonStyle(.helixPrimary)
                        .accessibilityIdentifier("helix.prompt.save")
                        .disabled(saving || !HelixPromptText.validName(name))
                }
            }
        }
        .padding(12)
        .background(Color.helixComposer, in: HelixShape(14, .continuous))
        .overlay(HelixShape(14, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
        .foregroundStyle(Color.helixConversation)
        .disabled(draft.sending)
        .onExitCommand { cancel() }
        .task {
            await Task.yield()
            switch step {
            case .fill(let prompt, _, _): focused = prompt.arguments.first
            case .save: focused = "name"
            case .review: break
            }
        }
    }

    // In the draft, so the fields survive a visit to another chat.
    private func value(_ key: String) -> Binding<String> {
        Binding(get: { draft.stepValues[key] ?? "" }, set: { draft.stepValues[key] = $0 })
    }
    private var name: String { value("name").wrappedValue }

    private var title: String {
        if case .fill(let prompt, _, _) = step { return "/" + prompt.name }
        if case .review = step { return "Review changes" }
        return "Save draft as prompt"
    }

    private func field(_ id: String, _ label: String, _ value: Binding<String>) -> some View {
        TextField(label, text: value)
            .textFieldStyle(.plain).font(type.regular(13))
            .focused($focused, equals: id)
            .accessibilityLabel(label)
            .accessibilityIdentifier("helix.prompt.field.\(id)")
            .padding(.horizontal, 10).frame(height: 30)
            .background(Color.helixTint, in: HelixShape(8, .continuous))
    }

    private func advance(_ prompt: HelixPrompt, from argument: String) {
        if let index = prompt.arguments.firstIndex(of: argument), index + 1 < prompt.arguments.count {
            focused = prompt.arguments[index + 1]
        } else {
            insert(prompt)
        }
    }

    private func insert(_ prompt: HelixPrompt) {
        guard case .fill(_, let location, let text) = step, !draft.sending else { return }
        // An empty field leaves its placeholder visible in the draft.
        let filled = HelixPromptText.fill(prompt.body, draft.stepValues.filter { !$0.value.isEmpty })
        draft.place(filled, at: draft.text == text ? location : nil, through: slash)
        cancel()
    }

    /// Sent at once when the composer is empty, otherwise added to the draft.
    private func review(_ request: String) {
        guard case .review(_, let location, let text) = step, !draft.sending else { return }
        let alone = !draft.hasMessage
        draft.place(request, at: draft.text == text ? location : nil, through: slash)
        cancel()
        if alone { send() }
    }

    private func cancel() {
        draft.step = nil
        draft.stepValues = [:]
        slash.focusEditor(of: draft)
    }

    private func save(_ body: String, _ sent: Bool) {
        guard !saving, HelixPromptText.validName(name) else { return }
        saving = true
        failure = ""
        let current = draft.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let body = sent || current.isEmpty ? body.trimmingCharacters(in: .whitespacesAndNewlines) : current
        let name = name, summary = value("summary").wrappedValue
        let owner = draft.stepValues["local"] == nil ? nil : project?.recordID
        Task {
            defer { saving = false }
            do {
                try await prompts.save(transport, name: name, description: summary, body: body,
                                       project: owner)
                cancel()
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}

extension HelixDraft {
    /// Puts prompt text at `location`, or after what is already written.
    @MainActor func place(_ string: String, at location: Int?, through slash: HelixSlashController) {
        let length = text.utf16.count
        var insert = string
        let target = min(location ?? length, length)
        if target == length, !text.isEmpty, !text.hasSuffix("\n") { insert = "\n" + string }
        if slash.edits(self) {
            slash.replace(NSRange(location: target, length: 0), with: insert)
        } else {
            text = (text as NSString).replacingCharacters(in: NSRange(location: target, length: 0), with: insert)
        }
    }
}
