import AppKit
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
                        .accessibilityIdentifier("helix.schedule.editor.problem")
                        .font(.callout)
                        .foregroundStyle(Color.helixBad)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                } else if saving {
                    ProgressView().controlSize(.small).helixStatus("schedule.editor.progress", "Saving schedule")
                } else if editingActiveRun {
                    Text("Saving changes cancels the current run.")
                        .font(.callout)
                        .foregroundStyle(Color.helixAmber)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
                Button("Cancel") { dismiss() }
                    .accessibilityIdentifier("helix.schedule.editor.cancel")
                    .accessibilityHint("Closes the editor without saving changes.")
                    .keyboardShortcut(.cancelAction)
                    .disabled(saving)
                Button(draft.source == nil ? "Schedule" : "Save changes") { save() }
                    .accessibilityIdentifier("helix.schedule.editor.save")
                    .accessibilityHint(editingActiveRun ? "Saving cancels the current run." : "Saves this schedule.")
                    .keyboardShortcut(.defaultAction)
                    .disabled(saving || !draft.ready(in: context))
            }
            .padding(16)
        }
        .background(Color.helixCanvas)
        .frame(width: 504, height: 620)
        .interactiveDismissDisabled(saving)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.schedule.editor")
        .accessibilityLabel(draft.source == nil ? "New scheduled task" : "Edit scheduled task")
        .accessibilityAction(.escape) { if !saving { dismiss() } }
        .onAppear { titleFocused = true }
    }

    private var details: some View {
        Section {
            TextField("Task name", text: $draft.title, prompt: Text("Task name").foregroundColor(.helixControl))
                .labelsHidden()
                .font(type.medium(15))
                .accessibilityIdentifier("helix.schedule.editor.name")
                .accessibilityHint("Names the task in the schedule list.")
                .focused($titleFocused)
            TextField("Instructions", text: $draft.prompt,
                      prompt: Text("What should Helix do?").foregroundColor(.helixControl), axis: .vertical)
                .labelsHidden()
                .font(type.body)
                .lineSpacing(3)
                .lineLimit(3...10)
                .accessibilityIdentifier("helix.schedule.editor.instructions")
                .accessibilityHint("Describes what Helix should do each time this task runs.")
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
                .accessibilityIdentifier("helix.schedule.editor.workspace")
                .accessibilityLabel("Workspace")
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
            .accessibilityIdentifier("helix.schedule.editor.mode")
            .accessibilityLabel("Mode")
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
            Picker("Start", selection: $draft.start) {
                Text("At a time").tag(PlannerDraft.Start.time)
                Text("New mail").tag(PlannerDraft.Start.mail)
                Text("Folder change").tag(PlannerDraft.Start.folder)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("helix.schedule.editor.start")
            .accessibilityLabel("Start condition")
            switch draft.start {
            case .time: timing
            case .mail:
                TextField("Gmail search", text: $draft.query,
                          prompt: Text("from:billing@example.com").foregroundColor(.helixControl))
                    .accessibilityIdentifier("helix.schedule.editor.query")
                    .accessibilityLabel("Gmail search")
                dailyLimit
            case .folder:
                LabeledContent("Folder") {
                    Button(draft.folder.isEmpty ? "Choose…" : (draft.folder as NSString).abbreviatingWithTildeInPath) {
                        chooseFolder()
                    }
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(draft.folder.isEmpty ? "Choose a folder to watch" : draft.folder)
                    .accessibilityIdentifier("helix.schedule.editor.folder")
                    .accessibilityLabel("Watched folder")
                    .accessibilityValue(draft.folder.isEmpty ? "None" : draft.folder)
                    .accessibilityHint("Opens a folder picker.")
                }
                dailyLimit
            }
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                switch draft.start {
                case .time: timingNotes
                case .mail:
                    Text("Helix checks Gmail about once a minute, without using your ChatGPT plan. Mail already in the mailbox doesn’t start a run.")
                case .folder:
                    Text("Files already in the folder don’t start a run. Save the task’s output in another folder, or it can start itself again.")
                }
                if draft.start != .time {
                    Text("Anything that arrives during a run waits for one follow-up run.")
                }
                if draft.source?.status == "paused" {
                    Text("This task will stay paused after you save.")
                }
            }
        }
    }

    private var dailyLimit: some View {
        Stepper(value: $draft.dailyLimit, in: 1...200) {
            LabeledContent("Runs per day, at most", value: draft.dailyLimit.formatted())
        }
        .accessibilityIdentifier("helix.schedule.editor.dailyLimit")
        .accessibilityLabel("Maximum runs per day")
        .accessibilityValue(draft.dailyLimit.formatted())
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.prompt = "Watch"
        if !draft.folder.isEmpty { panel.directoryURL = URL(fileURLWithPath: draft.folder) }
        if panel.runModal() == .OK, let url = panel.url { draft.folder = url.path }
    }

    @ViewBuilder private var timing: some View {
        Picker("Repeat", selection: $draft.frequency) {
            Text("Once").tag("once")
            Text("Daily").tag("daily")
            Text("Weekdays").tag("weekdays")
            Text("Weekly").tag("weekly")
        }
        .pickerStyle(.segmented)
        .accessibilityIdentifier("helix.schedule.editor.frequency")
        .accessibilityLabel("Repeat")
        DatePicker(draft.frequency == "once" ? "Run at" : "Start at", selection: $draft.wallTime,
                   displayedComponents: [.date, .hourAndMinute])
            .environment(\.calendar, PlannerDraft.wallCalendar)
            .environment(\.timeZone, .gmt)
            .accessibilityIdentifier("helix.schedule.editor.time")
            .accessibilityLabel(draft.frequency == "once" ? "Run at" : "Start at")
            .accessibilityHint("Uses the selected time zone, \(draft.zone).")
        PlannerZonePicker(zone: $draft.zone)
        Toggle("Wake Mac for this task", isOn: $draft.wake)
            .accessibilityIdentifier("helix.schedule.editor.wake")
            .accessibilityLabel("Wake Mac for this task")
            .accessibilityHint("Requests a wake for the next run when available.")
    }

    @ViewBuilder private var timingNotes: some View {
        Text("The time zone stays fixed when you travel. Missed runs are combined.")
        if draft.wake {
            if wakeAvailable {
                Text("Helix requests the next wake. Your Mac may stay asleep or locked.")
            } else {
                Text("Run when Mac is available. Check Background settings for wake requirements.")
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
    @State private var highlighted: String?
    @FocusState private var searching: Bool
    @State private var anchor = HelixFocusAnchor()
    @State private var searchAnchor = HelixFocusAnchor()
    @State private var returnTo: HelixFocusTarget?
    private static let zones = Set(TimeZone.knownTimeZoneIdentifiers + ["UTC", TimeZone.current.identifier]).sorted()

    var body: some View {
        LabeledContent("Time zone") {
            Button {
                returnTo = HelixFocusTarget(in: anchor.window)
                search = ""
                highlighted = zone
                open = true
            } label: {
                HStack(spacing: 6) {
                    Text(zone)
                    Image(systemName: "chevron.up.chevron.down").font(.caption2).accessibilityHidden(true)
                }
            }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("helix.schedule.editor.zone")
            .accessibilityLabel("Time zone")
            .accessibilityValue(zone)
            .accessibilityHint("Opens a list of cities and regions.")
            .background(anchor.allowsHitTesting(false))
            .onChange(of: open) {
                guard !open else { return }
                let previous = returnTo
                returnTo = nil
                DispatchQueue.main.async { if !open { previous?.restore() } }
            }
            .popover(isPresented: $open, arrowEdge: .bottom) {
                VStack(spacing: 8) {
                    let results = Self.zones.filter(matches)
                    TextField("Search cities or regions", text: $search)
                        .accessibilityIdentifier("helix.schedule.zone.search")
                        .accessibilityLabel("Search cities or regions")
                        .accessibilityHint("Use the arrow keys to browse. Return chooses a zone. Escape keeps the original.")
                        .background(searchAnchor.allowsHitTesting(false))
                        .focused($searching)
                        .onChange(of: search) { highlighted = nil }
                        .onKeyPress(.downArrow) { move(1, in: results) }
                        .onKeyPress(.upArrow) { move(-1, in: results) }
                        .onSubmit {
                            if let highlighted, results.contains(highlighted) { choose(highlighted) }
                            else if results.count == 1 { choose(results[0]) }
                        }
                    choices(results)
                    HStack {
                        Button("Use current zone") { choose(TimeZone.current.identifier) }
                            .accessibilityIdentifier("helix.schedule.zone.current")
                        Spacer()
                        Button("Done") {
                            if let highlighted, results.contains(highlighted) { choose(highlighted) }
                            else { open = false }
                        }
                        .accessibilityIdentifier("helix.schedule.zone.done")
                    }
                }
                .padding(12)
                .frame(width: 300, height: 290)
                .defaultFocus($searching, true)
                .helixDismissiblePopover()
            }
        }
    }

    // Keep focus in the search field as in Quick Open. A second table nested in the
    // grouped form makes AppKit reenter the form's row delegate while opening the popover.
    private func choices(_ results: [String]) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) {
                    ForEach(results, id: \.self) { name in
                        Text(verbatim: name)
                            .padding(.horizontal, 7).frame(maxWidth: .infinity, minHeight: 24, alignment: .leading)
                            .background(highlighted == name ? Color.helixSelection : .clear, in: HelixShape(5))
                            .helixSelectionMark(highlighted == name)
                            .contentShape(Rectangle())
                            .onTapGesture { choose(name) }
                            .accessibilityIdentifier("helix.schedule.zone." + name)
                            .accessibilityAddTraits(highlighted == name ? [.isButton, .isSelected] : .isButton)
                            .accessibilityAction { choose(name) }
                    }
                }
            }
            .onChange(of: highlighted, initial: true) { _, name in
                if let name { reader.scrollTo(name) }
            }
            .overlay {
                if results.isEmpty { Text("No matching time zone").foregroundStyle(.secondary) }
            }
            .accessibilityLabel("Time zones")
        }
    }

    private func move(_ step: Int, in results: [String]) -> KeyPress.Result {
        guard searchAnchor.window?.helixComposing != true, !results.isEmpty else { return .ignored }
        let current = highlighted.flatMap { results.firstIndex(of: $0) } ?? (step > 0 ? -1 : results.count)
        let next = results[min(results.count - 1, max(0, current + step))]
        highlighted = next
        AccessibilityNotification.Announcement(next).post()
        return .handled
    }

    private func choose(_ name: String) {
        zone = name
        open = false
    }

    private func matches(_ name: String) -> Bool {
        search.isEmpty || name.localizedCaseInsensitiveContains(search.replacingOccurrences(of: " ", with: "_"))
    }
}
