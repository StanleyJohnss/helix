import SwiftUI

/// Leaving Settings must not drop an unsaved prompt.
@MainActor final class PromptsSession: ObservableObject {
    let store = HelixPrompts()
    /// The prompt Quick Open asked for.
    @Published var requested: String?
    @Published var filter = ""
    @Published var editing: HelixPrompt?
    @Published var creating = false
    @Published var name = ""
    @Published var summary = ""
    @Published var text = ""
    @Published var project = ""
    @Published var confirming = false
    @Published var saving = false
    @Published var failure = ""

    var changed: Bool {
        (creating || editing != nil) && (name != editing?.name ?? "" || summary != editing?.description ?? ""
            || text != editing?.body ?? "")
    }
}

/// Search, edit, rename and delete saved prompts. The files stay with the service.
@MainActor
struct PromptsPanel: View {
    let transport: Transport
    let projects: [HelixObject]
    @ObservedObject var session: PromptsSession
    @ObservedObject var store: HelixPrompts

    private var shown: [HelixPrompt] {
        let query = session.filter.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return store.prompts }
        return store.prompts.filter {
            $0.name.localizedCaseInsensitiveContains(query) || $0.description.localizedCaseInsensitiveContains(query)
                || $0.body.localizedCaseInsensitiveContains(query)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if session.creating || session.editing != nil {
                editor
            } else {
                list
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Also runs when Quick Open asks while the pane is already open.
        .task(id: session.requested) {
            await load()
            if let id = session.requested, let prompt = store.prompts.first(where: { $0.id == id }) {
                session.requested = nil
                // An edit left here earlier has no other copy.
                if session.changed, session.editing?.id != id {
                    session.failure = "Save or discard this prompt before you open “\(prompt.name)”."
                } else if !session.changed {
                    open(prompt)
                }
            }
        }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                TextField("Search prompts", text: $session.filter).textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("helix.settings.prompts.search")
                    .accessibilityLabel("Search prompts")
                Button("New Prompt") { open(nil) }
                    .accessibilityIdentifier("helix.settings.prompts.new")
            }
            if let error = store.error { SettingsWarning(message: error) }
            if shown.isEmpty {
                Text(store.prompts.isEmpty
                     ? "No saved prompts yet. Type / in the message field and choose Save Draft as Prompt."
                     : "No matches.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            VStack(spacing: 0) {
                ForEach(shown) { prompt in
                    Button { open(prompt) } label: {
                        HStack(spacing: 10) {
                            Text(verbatim: "/" + prompt.name).fontWeight(.medium).lineLimit(1).layoutPriority(1)
                            Text(verbatim: prompt.description.isEmpty ? prompt.body : prompt.description)
                                .foregroundStyle(.secondary).lineLimit(1)
                            Spacer(minLength: 8)
                            if let id = prompt.project {
                                Text(verbatim: projectName(id)).font(.callout).foregroundStyle(Color.helixMuted)
                                    .lineLimit(1)
                            }
                        }
                        .padding(.horizontal, 8).frame(height: 34)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("helix.settings.prompts.open.\(prompt.id)")
                    .accessibilityHint("Opens the prompt for editing.")
                    .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
                }
            }
        }
    }

    private var editor: some View {
        VStack(alignment: .leading, spacing: 10) {
            TextField("Name", text: $session.name).textFieldStyle(.roundedBorder).accessibilityLabel("Prompt name")
                .accessibilityIdentifier("helix.settings.prompts.name")
            TextField("Description (optional)", text: $session.summary).textFieldStyle(.roundedBorder)
                .accessibilityLabel("Prompt description")
                .accessibilityIdentifier("helix.settings.prompts.description")
            Picker("Available in", selection: $session.project) {
                Text("All projects").tag("")
                ForEach(projects, id: \.recordID) { Text(verbatim: $0.string("name")).tag($0.recordID) }
            }
            // The file lives in its project. Moving it is a new prompt.
            .disabled(!session.creating)
            TextEditor(text: $session.text)
                .font(.system(size: 13.5)).lineSpacing(3)
                .autocorrectionDisabled()
                .scrollContentBackground(.hidden)
                .padding(10)
                .frame(height: 220)
                .background(Color.helixPanel, in: HelixShape(12))
                .accessibilityLabel("Prompt text")
                .accessibilityIdentifier("helix.settings.prompts.body")
                .accessibilityHint("Use double braces around a variable name to ask for a value.")
            Text("Write {{name}} where a value is asked for.").font(.callout).foregroundStyle(.secondary)
            if !session.failure.isEmpty { SettingsWarning(message: session.failure) }
            HStack(spacing: 10) {
                Button(session.changed ? "Discard Changes" : "Back") { close() }
                    .accessibilityIdentifier("helix.settings.prompts.back")
                Spacer()
                if session.editing != nil {
                    Button(session.confirming ? "Delete the File" : "Delete") {
                        if session.confirming { remove() } else { session.confirming = true }
                    }
                    .foregroundStyle(Color.helixBad)
                }
                Button("Save") { save() }
                    .accessibilityIdentifier("helix.settings.prompts.save")
                    .accessibilityHint("Saves the prompt. Command-S.")
                    .buttonStyle(.helixPrimary)
                    .keyboardShortcut("s", modifiers: .command)
                    .disabled(session.saving || !HelixPromptText.validName(session.name)
                              || session.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private func projectName(_ id: String) -> String {
        projects.first { $0.recordID == id }?.string("name") ?? "Project"
    }

    private func load() async { await store.load(transport, project: nil, all: true) }

    private func open(_ prompt: HelixPrompt?) {
        session.editing = prompt
        session.creating = prompt == nil
        session.name = prompt?.name ?? ""
        session.summary = prompt?.description ?? ""
        session.text = prompt?.body ?? ""
        session.project = prompt?.project ?? ""
        session.confirming = false
        session.failure = ""
    }

    private func close() {
        session.editing = nil
        session.creating = false
    }

    private func save() {
        guard !session.saving else { return }
        session.saving = true
        Task {
            defer { session.saving = false }
            do {
                try await store.save(transport, name: session.name, description: session.summary, body: session.text,
                                     project: session.project, previous: session.editing)
                await load()
                close()
            } catch {
                session.failure = error.localizedDescription
            }
        }
    }

    private func remove() {
        guard let editing = session.editing else { return }
        Task {
            do {
                try await store.delete(transport, editing)
                await load()
                close()
            } catch {
                session.failure = error.localizedDescription
            }
        }
    }
}
