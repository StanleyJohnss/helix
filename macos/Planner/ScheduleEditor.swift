import SwiftUI

@MainActor
struct ScheduleEditor: View {
    @State var draft: PlannerDraft
    let context: PlannerContext
    let wakeAvailable: Bool
    let transport: Transport
    let saved: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var showAccess = false
    @State private var saving = false
    @State private var error: String?
    @FocusState private var titleFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(draft.source == nil ? "New scheduled task" : "Edit scheduled task")
                    .font(.headline)
                Spacer()
                Picker("Task settings", selection: $showAccess) {
                    Text("Task").tag(false)
                    Text("Tools (\(draft.grants.count))").tag(true)
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                .frame(width: 180)
            }
            .padding(.horizontal, 24)
            .padding(.top, 16)
            Form {
                if showAccess {
                    access
                } else {
                    details
                    calendar
                }
            }
            .formStyle(.grouped)
            .disabled(saving)
            Divider()
            HStack(spacing: 12) {
                if let message = draft.issue(in: context) ?? error {
                    Text(message)
                        .font(.callout)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                } else if saving {
                    ProgressView().controlSize(.small)
                }
                Spacer(minLength: 0)
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .disabled(saving)
                Button(draft.source == nil ? "Schedule" : "Save changes") { save() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(saving || !draft.ready(in: context))
            }
            .padding(16)
        }
        .frame(width: 504, height: 620)
        .interactiveDismissDisabled(saving)
        .onAppear { titleFocused = true }
    }

    private var details: some View {
        Section {
            TextField("Title", text: $draft.title, prompt: Text("Morning briefing"))
                .focused($titleFocused)
            TextField("Instructions", text: $draft.prompt,
                      prompt: Text("What should Helix do?"), axis: .vertical)
                .labelsHidden()
                .lineLimit(3...10)
                .multilineTextAlignment(.leading)
                .padding(.vertical, 3)
            if draft.source == nil {
                Picker("Project", selection: $draft.project) {
                    ForEach(context.projects.compactMap { $0["id"] as? String }, id: \.self) { id in
                        Text(context.projectName(id)).tag(id)
                    }
                }
            } else {
                LabeledContent("Project", value: context.projectName(draft.project))
            }
            LabeledContent(context.fixture ? "Test profile" : "ChatGPT plan",
                           value: context.profileName(draft.account))
            Picker("Mode", selection: $draft.mode) {
                Text("Local continuation").tag("local")
                Text("Persistent").tag("persistent")
            }
        } footer: {
            if draft.mode == "persistent" {
                Text("Each run requires native Persistent on this profile. It won’t switch modes automatically.")
            } else if !context.fixture {
                Text("Each scheduled run uses your ChatGPT plan.")
            }
        }
    }

    private var calendar: some View {
        Section {
            Picker("Repeat", selection: $draft.frequency) {
                Text("Once").tag("once")
                Text("Daily").tag("daily")
                Text("Weekdays").tag("weekdays")
                Text("Weekly").tag("weekly")
            }
            .pickerStyle(.segmented)
            DatePicker(draft.frequency == "once" ? "Run at" : "Start at", selection: $draft.wallTime,
                       displayedComponents: [.date, .hourAndMinute])
                .environment(\.calendar, PlannerDraft.wallCalendar)
                .environment(\.timeZone, .gmt)
            PlannerZonePicker(zone: $draft.zone)
            Toggle("Wake Mac for this task", isOn: $draft.wake)
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("The time zone stays fixed when you travel. Missed runs are combined.")
                if draft.wake {
                    if wakeAvailable {
                        Text("Helix requests the next wake. Your Mac may stay asleep or locked.")
                    } else {
                        Text("Run when Mac is available. Check Background settings for wake requirements.")
                    }
                }
                if draft.source?.status == "paused" {
                    Text("This task will stay paused after you save.")
                }
            }
        }
    }

    private var access: some View {
        Section {
            LazyVGrid(columns: [GridItem(.flexible(), alignment: .leading),
                                GridItem(.flexible(), alignment: .leading)], spacing: 10) {
                ForEach(PlannerDraft.access, id: \.0) { key, name in
                    Toggle(name, isOn: grant(key))
                        .toggleStyle(.checkbox)
                        .disabled(key == "gmail" && context.gmail == nil && draft.gmail == nil)
                }
            }
            .padding(.vertical, 6)
            if draft.grants.contains("search") {
                TextField("Public topic", text: $draft.topic,
                          prompt: Text("What can Helix search for publicly?"), axis: .vertical)
                    .lineLimit(2...5)
            }
            if let gmail = draft.gmail {
                LabeledContent("Gmail", value: gmail)
            } else if context.gmail == nil {
                Text("Connect Gmail in Settings to include mail.").foregroundStyle(.secondary)
            }
        } header: {
            Text("Tool access")
        } footer: {
            if draft.grants.contains("search") {
                Text("Use a public search topic without private details. Leave it blank for Helix to ask in chat.")
            }
            if draft.grants.contains("gmail") {
                Text("Gmail access allows reading. Changes and sending require approval.")
            }
            if !draft.grants.isDisjoint(with: ["browser", "personal", "mac"]) {
                Text("Window actions need an unlocked desktop and an approved target.")
            }
            if draft.grants.contains("workspace") {
                Text("Commands can change files in this project.")
            }
        }
    }

    private func grant(_ key: String) -> Binding<Bool> {
        Binding {
            draft.grants.contains(key)
        } set: { enabled in
            if enabled { draft.grants.insert(key) }
            else { draft.grants.remove(key) }
            if key == "gmail" { draft.gmail = enabled ? context.gmail : nil }
        }
    }

    private func save() {
        guard !saving, draft.ready(in: context) else { return }
        saving = true
        error = nil
        Task {
            defer { saving = false }
            do {
                let action = draft.source == nil ? "schedule.create" : "schedule.update"
                let result = try await transport.send(action, draft.arguments)
                guard let id = (result as? [String: Any])?["id"] as? String else {
                    error = "Couldn’t confirm this change. Check Scheduled Tasks before trying again."
                    return
                }
                dismiss()
                saved(id)
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private struct PlannerZonePicker: View {
    @Binding var zone: String
    @State private var open = false
    @State private var search = ""
    private static let zones = Set(TimeZone.knownTimeZoneIdentifiers + ["UTC", TimeZone.current.identifier]).sorted()

    var body: some View {
        LabeledContent("Time zone") {
            Button {
                search = ""
                open = true
            } label: {
                HStack(spacing: 6) {
                    Text(zone)
                    Image(systemName: "chevron.up.chevron.down").font(.caption2)
                }
            }
            .buttonStyle(.borderless)
            .popover(isPresented: $open, arrowEdge: .bottom) {
                VStack(spacing: 8) {
                    TextField("Search cities or regions", text: $search)
                    List(selection: $zone) {
                        ForEach(Self.zones.filter(matches), id: \.self) { candidate in
                            Text(candidate).tag(candidate)
                        }
                    }
                    .listStyle(.plain)
                    .overlay {
                        if !Self.zones.contains(where: matches) {
                            Text("No matching time zone").foregroundStyle(.secondary)
                        }
                    }
                    .onChange(of: zone) { open = false }
                    HStack {
                        Button("Use current zone") {
                            zone = TimeZone.current.identifier
                            open = false
                        }
                        Spacer()
                        Button("Done") { open = false }
                    }
                }
                .padding(12)
                .frame(width: 300, height: 290)
            }
        }
    }

    private func matches(_ name: String) -> Bool {
        search.isEmpty || name.localizedCaseInsensitiveContains(search.replacingOccurrences(of: " ", with: "_"))
    }
}
