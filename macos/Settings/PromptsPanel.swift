import SwiftUI

/// Search, edit, rename and delete saved prompts. The files stay with the service.
@MainActor
struct PromptsPanel: View {
    let transport: Transport
    let projects: [HelixObject]
    @StateObject private var store = HelixPrompts()
    @State private var filter = ""
    @State private var editing: HelixPrompt?
    @State private var creating = false
    @State private var name = ""
    @State private var summary = ""
    @State private var text = ""
    @State private var project = ""
    @State private var confirming = false
    @State private var saving = false
    @State private var failure = ""

    private var shown: [HelixPrompt] {
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return store.prompts }
        return store.prompts.filter {
            $0.name.localizedCaseInsensitiveContains(query) || $0.description.localizedCaseInsensitiveContains(query)
                || $0.body.localizedCaseInsensitiveContains(query)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if creating || editing != nil {
                editor
            } else {
                list
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task {
            await load()
            if let id = HelixPrompts.requested {
                HelixPrompts.requested = nil
                if let prompt = store.prompts.first(where: { $0.id == id }) { open(prompt) }
            }
        }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                TextField("Search prompts", text: $filter).textFieldStyle(.roundedBorder)
                Button("New Prompt") { open(nil) }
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
                    .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1) }
                }
            }
        }
    }

    private var editor: some View {
        VStack(alignment: .leading, spacing: 10) {
            TextField("Name", text: $name).textFieldStyle(.roundedBorder).accessibilityLabel("Prompt name")
            TextField("Description (optional)", text: $summary).textFieldStyle(.roundedBorder)
                .accessibilityLabel("Prompt description")
            Picker("Available in", selection: $project) {
                Text("All projects").tag("")
                ForEach(projects, id: \.recordID) { Text(verbatim: $0.string("name")).tag($0.recordID) }
            }
            // The file lives in its project. Moving it is a new prompt.
            .disabled(!creating)
            TextEditor(text: $text)
                .font(.system(size: 13.5)).lineSpacing(3)
                .autocorrectionDisabled()
                .scrollContentBackground(.hidden)
                .padding(10)
                .frame(height: 220)
                .background(Color.helixPanel, in: HelixShape(12))
                .accessibilityLabel("Prompt text")
            Text("Write {{name}} where a value is asked for.").font(.callout).foregroundStyle(.secondary)
            if !failure.isEmpty { SettingsWarning(message: failure) }
            HStack(spacing: 10) {
                Button("Back") { close() }
                Spacer()
                if editing != nil {
                    Button(confirming ? "Delete the File" : "Delete") {
                        if confirming { remove() } else { confirming = true }
                    }
                    .foregroundStyle(Color.helixBad)
                }
                Button("Save") { save() }
                    .buttonStyle(.helixPrimary)
                    .keyboardShortcut("s", modifiers: .command)
                    .disabled(saving || !HelixPromptText.validName(name)
                              || text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private func projectName(_ id: String) -> String {
        projects.first { $0.recordID == id }?.string("name") ?? "Project"
    }

    private func load() async { await store.load(transport, project: nil, all: true) }

    private func open(_ prompt: HelixPrompt?) {
        editing = prompt
        creating = prompt == nil
        name = prompt?.name ?? ""
        summary = prompt?.description ?? ""
        text = prompt?.body ?? ""
        project = prompt?.project ?? ""
        confirming = false
        failure = ""
    }

    private func close() {
        editing = nil
        creating = false
    }

    private func save() {
        guard !saving else { return }
        saving = true
        Task {
            defer { saving = false }
            do {
                try await store.save(transport, name: name, description: summary, body: text,
                                     project: project, previous: editing)
                await load()
                close()
            } catch {
                failure = error.localizedDescription
            }
        }
    }

    private func remove() {
        guard let editing else { return }
        Task {
            do {
                try await store.delete(transport, editing)
                await load()
                close()
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}
