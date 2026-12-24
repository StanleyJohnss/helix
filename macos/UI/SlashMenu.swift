import AppKit
import SwiftUI

struct HelixPrompt: Identifiable, Equatable {
    let name: String
    let description: String
    let body: String
    let arguments: [String]
    let project: String?
    let version: String
    var id: String { (project ?? "") + "/" + name }

    init(_ value: HelixObject) {
        name = value.string("name")
        description = value.string("description")
        body = value.string("body")
        arguments = value.strings("arguments")
        project = value["project"] as? String
        version = value.string("version")
    }
}

/// Saved prompts and skills, read from the service when they are about to show.
@MainActor final class HelixPrompts: ObservableObject {
    /// The prompt Quick Open asked Settings to open.
    static var requested: String?
    @Published private(set) var prompts: [HelixPrompt] = []
    @Published private(set) var skills: [HelixObject] = []
    @Published var error: String?
    private var generation = 0

    func load(_ transport: Transport, project: String?, all: Bool = false) async {
        generation += 1
        let request = generation
        var args: HelixObject = [:]
        if let project, !project.isEmpty { args["project"] = project }
        if all { args["all"] = true }
        do {
            guard let reply = try await transport.send("prompt.list", args) as? HelixObject,
                  request == generation else { return }
            prompts = reply.rows("prompts").map(HelixPrompt.init)
            skills = reply.rows("skills")
            error = reply.strings("issues").first
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// A project prompt stands in for a user prompt of the same name.
    var effective: [HelixPrompt] {
        let local = Set(prompts.filter { $0.project != nil }.map(\.name))
        return prompts.filter { $0.project != nil || !local.contains($0.name) }
    }

    func save(_ transport: Transport, name: String, description: String, body: String, project: String?,
              previous: HelixPrompt? = nil) async throws {
        var args: HelixObject = ["name": name, "body": body, "description": description]
        if let project, !project.isEmpty { args["project"] = project }
        if let previous {
            args["previous"] = previous.name
            args["version"] = previous.version
        }
        _ = try await transport.send("prompt.save", args)
    }

    func delete(_ transport: Transport, _ prompt: HelixPrompt) async throws {
        var args: HelixObject = ["name": prompt.name, "version": prompt.version]
        if let project = prompt.project { args["project"] = project }
        _ = try await transport.send("prompt.delete", args)
    }
}

/// A step the composer asks for before text reaches the draft.
enum HelixPromptStep: Equatable {
    case fill(HelixPrompt, at: Int)
    case save(body: String)
}

/// Connects the slash state machine to the native text view.
@MainActor final class HelixSlashController: ObservableObject {
    @Published private(set) var state = HelixSlashState()
    @Published var step: HelixPromptStep?
    weak var editor: NSTextView?
    var source: () -> [HelixSlashEntry] = { [] }
    var choose: (HelixSlashEntry, HelixSlashQuery) -> Void = { _, _ in }

    var matches: [HelixSlashEntry] {
        guard let query = state.query else { return [] }
        return HelixSlashEntry.matches(source(), query: query.query)
    }

    func update(_ text: NSTextView) {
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

    /// Puts `string` at `location`, or at the end when the text has changed.
    func insert(_ string: String, at location: Int) {
        guard let editor else { return }
        replace(NSRange(location: min(location, editor.string.utf16.count), length: 0), with: string)
    }

    func focusEditor() {
        if let editor { editor.window?.makeFirstResponder(editor) }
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
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusable(false)
        .id(item.id)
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
    let step: HelixPromptStep
    let transport: Transport
    let project: HelixObject?
    @StateObject private var prompts = HelixPrompts()
    @State private var values: [String: String] = [:]
    @State private var name = ""
    @State private var summary = ""
    @State private var local = false
    @State private var saving = false
    @State private var failure = ""
    @FocusState private var focused: String?
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: title).font(type.medium(13)).accessibilityAddTraits(.isHeader)
                Spacer()
                HelixIconButton("xmark", "Cancel", size: 23) { cancel() }
            }
            switch step {
            case .fill(let prompt, _):
                ScrollView {
                    VStack(spacing: 6) {
                        ForEach(prompt.arguments, id: \.self) { argument in
                            field(argument, argument, Binding(get: { values[argument] ?? "" },
                                                              set: { values[argument] = $0 }))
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
                }
            case .save(let body):
                field("name", "Name", $name).onSubmit { save(body) }
                field("summary", "Description (optional)", $summary).onSubmit { save(body) }
                HStack(spacing: 10) {
                    if let project {
                        Toggle("Only in " + project.string("name"), isOn: $local).toggleStyle(.checkbox)
                    }
                    Text(verbatim: failure.isEmpty ? "Use {{name}} in the text for a field." : failure)
                        .font(type.regular(11.5))
                        .foregroundStyle(failure.isEmpty ? Color.helixMuted : .helixBad)
                    Spacer()
                    Button("Save Prompt") { save(body) }.buttonStyle(.helixPrimary)
                        .disabled(saving || !HelixPromptText.validName(name))
                }
            }
        }
        .padding(12)
        .background(Color.helixComposer, in: HelixShape(14, .continuous))
        .overlay(HelixShape(14, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
        .foregroundStyle(Color.helixConversation)
        .onExitCommand { cancel() }
        .task {
            await Task.yield()
            if case .fill(let prompt, _) = step { focused = prompt.arguments.first }
            else { focused = "name" }
        }
    }

    private var title: String {
        if case .fill(let prompt, _) = step { return "/" + prompt.name }
        return "Save draft as prompt"
    }

    private func field(_ id: String, _ label: String, _ value: Binding<String>) -> some View {
        TextField(label, text: value)
            .textFieldStyle(.plain).font(type.regular(13))
            .focused($focused, equals: id)
            .accessibilityLabel(label)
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
        guard case .fill(_, let location) = step else { return }
        // An empty field leaves its placeholder visible in the draft.
        let filled = HelixPromptText.fill(prompt.body, values.filter { !$0.value.isEmpty })
        slash.step = nil
        DispatchQueue.main.async { slash.insert(filled, at: location) }
    }

    private func cancel() {
        slash.step = nil
        slash.focusEditor()
    }

    private func save(_ body: String) {
        guard !saving, HelixPromptText.validName(name) else { return }
        saving = true
        failure = ""
        Task {
            defer { saving = false }
            do {
                try await prompts.save(transport, name: name, description: summary, body: body,
                                       project: local ? project?.recordID : nil)
                cancel()
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}
