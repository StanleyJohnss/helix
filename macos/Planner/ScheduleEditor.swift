import SwiftUI

@MainActor
struct ScheduleEditor: View {
    @State var draft: PlannerDraft
    let context: PlannerContext
    let wakeAvailable: Bool
    let transport: Transport
    var editingActiveRun = false
    let saved: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @Environment(\.helixType) private var type
    @State private var saving = false
    @State private var error: String?
    @FocusState private var titleFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            Text(draft.source == nil ? "New scheduled task" : "Edit scheduled task")
                .font(type.heading(17))
                .accessibilityAddTraits(.isHeader)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 24)
                .padding(.top, 20)
            Form {
                details.listRowBackground(Color.helixPanel)
                calendar.listRowBackground(Color.helixPanel)
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .disabled(saving)
            Divider()
            HStack(spacing: 12) {
                if let message = draft.issue(in: context) ?? error {
                    Text(message)
                        .font(.callout)
                        .foregroundStyle(Color.helixBad)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                } else if saving {
                    ProgressView().controlSize(.small)
                } else if editingActiveRun {
                    Text("Saving changes cancels the current run.")
                        .font(.callout)
                        .foregroundStyle(Color.helixAmber)
                        .fixedSize(horizontal: false, vertical: true)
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
        .background(Color.helixCanvas)
        .frame(width: 504, height: 620)
        .interactiveDismissDisabled(saving)
        .onAppear { titleFocused = true }
    }

    private var details: some View {
        Section {
            TextField("Task name", text: $draft.title, prompt: Text("Task name").foregroundColor(.helixControl))
                .labelsHidden()
                .font(type.medium(15))
                .accessibilityLabel("Task name")
                .focused($titleFocused)
            TextField("Instructions", text: $draft.prompt,
                      prompt: Text("What should Helix do?").foregroundColor(.helixControl), axis: .vertical)
                .labelsHidden()
                .font(type.body)
                .lineSpacing(3)
                .lineLimit(3...10)
                .multilineTextAlignment(.leading)
                .padding(.vertical, 3)
            if draft.source == nil {
                Picker("Workspace", selection: $draft.project) {
                    Text("Task folder").tag(PlannerContext.taskFolder)
                    if !context.projects.isEmpty { Divider() }
                    ForEach(context.projects.compactMap { $0["id"] as? String }, id: \.self) { id in
                        Text(context.projectName(id)).tag(id)
                    }
                }
            } else {
                LabeledContent("Workspace", value: context.projectName(draft.project))
            }
            LabeledContent(context.fixture ? "Test profile" : "ChatGPT plan",
                           value: context.profileName(draft.account))
            if let gmail = draft.gmail {
                LabeledContent("Gmail", value: context.mailLabel(gmail))
            }
            Picker("Mode", selection: Binding(get: { draft.mode }, set: { mode in
                if mode == "local" || draft.persistentIssue(in: context) == nil { draft.mode = mode }
            })) {
                Text("Local continuation").tag("local")
                Text("Persistent").tag("persistent").disabled(draft.persistentIssue(in: context) != nil)
            }
        } footer: {
            if draft.project == PlannerContext.taskFolder {
                Text("Each run starts a new chat and reuses this task’s files.")
            }
            if draft.mode == "persistent" {
                Text("Each run requires native Persistent on this profile. It won’t switch modes automatically.")
            } else {
                if !context.fixture { Text("Each scheduled run uses your ChatGPT plan.") }
                if let reason = draft.persistentIssue(in: context) { Text(reason) }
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
