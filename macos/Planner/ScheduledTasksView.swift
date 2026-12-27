import AppKit
import SwiftUI

/// What the page keeps while it stays open. The session owns it, so rebuilding
/// the window for a new theme does not reset it.
@MainActor final class PlannerViewState: ObservableObject {
    @Published var selected: String?
    @Published var query = PlannerQuery()
    @Published var listPosition: String?
    private var records: NSArray?
    private(set) var tasks: [PlannerSchedule]?

    /// Decode only when the service reports different records. The session
    /// owns snapshot publication, so this does not publish a second update.
    func receive(_ snapshot: [String: Any]) {
        guard let rows = (snapshot["schedules"] ?? []) as? NSArray else {
            records = nil
            tasks = nil
            return
        }
        guard records != rows else { return }
        records = rows
        tasks = try? plannerDecode([PlannerSchedule].self, rows)
    }
}

@MainActor
struct ScheduledTasksView: View {
    let transport: Transport
    let onChange: () -> Void
    let onRun: (String) -> Void
    let onSettings: (String) -> Void
    private let context: PlannerContext
    private let tasks: [PlannerSchedule]?
    private let threadCount: Int

    @ObservedObject private var state: PlannerViewState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.helixType) private var type
    @State private var editor: PlannerDraft?
    @State private var returnTo: String?
    @FocusState private var backFocused: Bool
    @AccessibilityFocusState private var detailSpoken: Bool
    @State private var cancelling: PlannerSchedule?
    @State private var deleting: PlannerSchedule?
    @State private var changing = false
    @State private var visible = false
    @State private var error: String?
    @State private var historyVersion = 0
    private let service: SettingsService
    @ObservedObject private var background: BackgroundControls
    @Environment(\.isEnabled) private var enabled
    @State private var permission: Permission?
    @AppStorage("HelixScheduleLoginPromptShown") private var askedLogin = false
    @AppStorage("HelixScheduleWakePromptShown") private var askedWake = WakePrompt.none

    init(state: PlannerViewState, transport: Transport, service: SettingsService, snapshot: [String: Any],
         onChange: @escaping () -> Void, onRun: @escaping (String) -> Void, onSettings: @escaping (String) -> Void) {
        self.state = state
        self.transport = transport
        self.service = service
        self.background = service.background
        self.onChange = onChange
        self.onRun = onRun
        self.onSettings = onSettings
        context = PlannerContext(snapshot)
        tasks = state.tasks
        threadCount = (snapshot["threads"] as? [PlannerContext.Object])?.count ?? 0
    }

    private var wakeAvailable: Bool {
        (background.wake == .enabled || context.fixture) && context.wake["ok"] as? Bool == true
    }

    var body: some View {
        VStack(spacing: 0) {
            if let tasks {
                GeometryReader { proxy in
                    let width = proxy.size.width
                    let task = tasks.first { $0.id == state.selected }
                    let split = task != nil && width >= 840
                    let listWidth = split ? min(420, max(320, width * 0.38)) : width
                    HStack(spacing: 0) {
                        if task == nil || split {
                            PlannerList(tasks: tasks, context: context, width: listWidth, query: $state.query,
                                        selected: $state.selected, returnTo: $returnTo,
                                        scrollPosition: $state.listPosition, changing: changing,
                                        runNow: { change($0, "run_now") }, delete: { deleting = $0 },
                                        setActive: { change($0, $1 ? "resume" : "pause") }) { createTask }
                                .frame(width: listWidth)
                        }
                        if let task {
                            if split { Color.helixLine.frame(width: 1).accessibilityHidden(true) }
                            detail(task, split: split)
                                .id(task.id)
                                .transition(.opacity)
                        }
                    }
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: state.selected)
                }
            } else {
                ContentUnavailableView("Couldn’t load scheduled tasks", systemImage: "calendar.badge.exclamationmark")
                Button("Reload", action: onChange).padding()
            }
            if context.wake["status"] as? String == "error", let message = context.wake["error"] as? String {
                Label(message, systemImage: "exclamationmark.triangle")
                    .font(.callout)
                    .foregroundStyle(Color.helixBad)
                    .textSelection(.enabled)
                    .padding()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear { visible = true }
        .onDisappear { visible = false }
        .onChange(of: canPrompt, initial: true) { checkPermissions() }
        .onChange(of: needsWake) { checkPermissions() }
        .onChange(of: threadCount) { previous, current in
            if current < previous { historyVersion += 1 }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            checkPermissions()
        }
        .sheet(item: $editor) { draft in
            let current = tasks?.first { $0.id == draft.source?.id }
            ScheduleEditor(draft: draft, context: context, wakeAvailable: wakeAvailable, transport: transport,
                           editingActiveRun: current?.activeRun != nil) { id in
                if draft.source == nil {
                    state.query = PlannerQuery()
                    state.listPosition = id
                }
                state.selected = id
                onChange()
            }
        }
        .alert("Cancel this task?", isPresented: .init(get: { cancelling != nil }, set: {
            if !$0 { cancelling = nil }
        }), presenting: cancelling) { task in
            Button("Keep task", role: .cancel) {}
            Button("Cancel task", role: .destructive) { change(task, "cancel") }
        } message: { task in
            Text("“\(task.title)” won’t run again. Past chats stay available. Actions already started may still finish.")
        }
        .alert("Delete this task?", isPresented: .init(get: { deleting != nil }, set: {
            if !$0 { deleting = nil }
        }), presenting: deleting) { task in
            Button("Cancel", role: .cancel) {}
            Button("Delete task", role: .destructive) { change(task, "delete") }
        } message: { task in
            Text("This permanently removes the schedule and run history for “\(task.title)”. You’ll keep the chats and files.")
        }
        .alert("Couldn’t change the task", isPresented: .init(get: { error != nil }, set: {
            if !$0 { error = nil }
        })) {
            Button("OK") {}
        } message: {
            Text(error ?? "")
        }
        .alert(permission?.title ?? "", isPresented: .init(get: { permission != nil }, set: {
            if !$0 { permission = nil }
        }), presenting: permission) { request in
            if request.wake == .setup {
                Button("Open Background Settings…") { onSettings("background") }
            } else {
                Button("Open Login Items…") { HelixServices.openSettings() }
            }
            Button("Not Now", role: .cancel) {}
        } message: { request in
            Text(request.message)
        }
    }

    private enum WakePrompt: String { case none, setup, approval }

    private struct Permission {
        let login: Bool
        let wake: WakePrompt

        var title: String {
            if login && wake != .none { return "Allow Helix to start at login and wake this Mac?" }
            return login ? "Start Helix when you log in?" : "Allow Helix to wake this Mac?"
        }

        var message: String {
            if wake == .setup {
                let loginStep = login ? "Allow Helix in Login Items to start at login. " : ""
                return loginStep + "Turn on “Wake this Mac” in Background settings. Otherwise, tasks wait until your Mac is awake."
            }
            if login && wake == .approval {
                return "Allow Helix in Login Items to start at login and wake this Mac for scheduled tasks."
            }
            return login
                ? "Allow Helix in Login Items. Otherwise, open Helix after each login to resume scheduled tasks."
                : "Allow Helix in Login Items. Otherwise, tasks wait until your Mac is awake."
        }
    }

    private var needsWake: Bool {
        tasks?.contains { $0.wake && $0.status == "active" && $0.nextDue != nil } == true
    }

    // Settings covers the planner without removing it from the window.
    private var canPrompt: Bool {
        enabled && !context.fixture && tasks != nil && background.pending == nil &&
            editor == nil && cancelling == nil && deleting == nil && error == nil
    }

    private func checkPermissions() {
        guard canPrompt, permission == nil else { return }
        background.activated(service: service, transport: transport, ready: showPermissions)
    }

    private func showPermissions() {
        guard visible, canPrompt, permission == nil else { return }
        if background.login != .approval && askedLogin { askedLogin = false }
        if background.wake == .enabled && askedWake != .none { askedWake = .none }

        let login = background.login == .approval && !askedLogin
        var wake = WakePrompt.none
        if background.wake == .approval && askedWake != .approval {
            wake = .approval
        } else if needsWake && background.wake.canEnable && askedWake == .none {
            wake = .setup
        }
        guard login || wake != .none else { return }
        permission = Permission(login: login, wake: wake)
        if login { askedLogin = true }
        if wake != .none { askedWake = wake }
    }

    @ViewBuilder private var createTask: some View {
        if context.canCreate {
            Button {
                editor = PlannerDraft(context: context)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "plus").accessibilityHidden(true)
                    Text("Add")
                }
                .font(type.medium(13))
                .padding(.horizontal, 15)
                .frame(height: 32)
                .foregroundStyle(Color.helixCanvas)
                .background(Color.helixConversation, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Add scheduled task")
            .help("Add scheduled task")
            .accessibilityIdentifier("helix.schedule.add")
            .accessibilityHint("Opens the schedule editor.")
        } else {
            Button(context.connected ? "Review plan…" : "Connect ChatGPT…") { onSettings("chatgpt") }
        }
    }

    private func closeDetails() {
        guard !changing, editor == nil, cancelling == nil, deleting == nil else { return }
        returnTo = state.selected
        state.selected = nil
    }

    private func detail(_ task: PlannerSchedule, split: Bool) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                if split {
                    Label(context.projectName(task.project), systemImage: "folder")
                        .lineLimit(1)
                        .help(context.projectName(task.project))
                } else {
                    Button(action: closeDetails) {
                        Label("All tasks", systemImage: "chevron.left")
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("helix.schedule.back")
                    .accessibilityHint("Returns to the list of schedules.")
                    .focused($backFocused)
                    .onAppear { backFocused = true }
                }
                Spacer(minLength: 0)
                if changing {
                    ProgressView().controlSize(.small).helixStatus("schedule.progress", "Updating " + task.title)
                }
                if task.canRunNow {
                    Button { change(task, "run_now") } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "play.fill").font(.system(size: 10)).accessibilityHidden(true)
                            Text("Run Now").font(type.medium(13))
                        }
                        .fixedSize()
                        .padding(.horizontal, 12)
                        .frame(height: 28)
                        .foregroundStyle(Color.helixCanvas)
                        .background(Color.helixConversation, in: Capsule())
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .help("Start a run in a new chat and keep the schedule")
                    .accessibilityIdentifier("helix.schedule.run")
                    .accessibilityHint("Starts a new chat and keeps this schedule.")
                }
                if task.canEdit {
                    let paused = task.status == "paused"
                    Button(paused ? "Resume" : "Pause") { change(task, paused ? "resume" : "pause") }
                        .accessibilityIdentifier("helix.schedule.pause")
                        .accessibilityLabel(paused ? "Resume schedule" : task.activeRun == nil ? "Pause schedule" : "Pause schedule and cancel current run")
                        .accessibilityHint(paused ? "Enables scheduled runs again." : "Stops future runs until you resume this schedule.")
                        .buttonStyle(.plain)
                    Button {
                        editor = PlannerDraft(context: context, source: task)
                    } label: {
                        Label("Edit", systemImage: "pencil")
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("helix.schedule.edit")
                    .accessibilityHint("Opens the schedule editor.")
                }
                if task.canDelete {
                    Button(role: .destructive) { deleting = task } label: {
                        Label("Delete task…", systemImage: "trash")
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("helix.schedule.delete")
                    .accessibilityHint("Asks before deleting the task and its run history.")
                    .fixedSize()
                } else if !task.ended {
                    Menu {
                        Button("Cancel task…", role: .destructive) { cancelling = task }
                    } label: {
                        Label("More task actions", systemImage: "ellipsis")
                            .labelStyle(.iconOnly)
                            .frame(width: 26, height: 28)
                            .contentShape(Rectangle())
                    }
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .accessibilityLabel("More task actions")
                    .accessibilityIdentifier("helix.schedule.more")
                    .accessibilityHint("Shows the option to cancel this schedule.")
                }
                if split {
                    HelixIconButton("xmark", "Close task details", id: "schedule.closeDetails",
                                    hint: "Returns to the task list.", action: closeDetails)
                }
            }
            .disabled(changing)
            .foregroundStyle(Color.helixOutput)
            .padding(.horizontal, 24)
            .frame(height: 54)
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(verbatim: task.title)
                            .font(type.heading(19))
                            .accessibilityIdentifier("helix.schedule.title")
                            .accessibilityFocused($detailSpoken)
                            .onAppear { if !split { detailSpoken = true } }
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityAddTraits(.isHeader)
                            .textSelection(.enabled)
                        Label(task.trigger == nil ? "\(task.timing) · \(task.zone)" : task.timing,
                              systemImage: task.trigger?.symbol ?? "calendar")
                            .foregroundStyle(Color.helixOutput)
                        if let next = task.nextDue {
                            Text("Next run · \(plannerStamp(next, zone: task.zone))")
                        } else if task.ended || task.status == "paused" {
                            Text(task.status.capitalized).fontWeight(.medium)
                        }
                    }
                    notices(task)
                    PlannerInstructions(prompt: task.prompt)
                    summary(task, split: split)
                    Divider()
                    PlannerHistory(task: task, transport: transport, onRun: onRun)
                        .id([task.id, task.last?.runId, task.last?.status, String(historyVersion)])
                }
                .frame(maxWidth: 700, alignment: .leading)
                .padding(.horizontal, 26)
                .padding(.bottom, 24)
                .frame(maxWidth: .infinity)
            }
        }
        .foregroundStyle(Color.helixConversation)
        .background(HelixEscapeKey(enabled: enabled && !changing && !HelixQuickOpenState.shared.presented,
                                   action: closeDetails))
        .accessibilityAction(.escape, closeDetails)
    }

    @ViewBuilder private func notices(_ task: PlannerSchedule) -> some View {
        if let issue = context.planIssue(for: task) {
            VStack(alignment: .leading, spacing: 6) {
                Label(issue, systemImage: "exclamationmark.triangle").foregroundStyle(Color.helixAmber)
                Button("ChatGPT settings…") { onSettings("chatgpt") }.buttonStyle(.link)
            }
        } else if let reason = task.blocked {
            Label(reason, systemImage: "exclamationmark.triangle").foregroundStyle(Color.helixAmber)
        }
        if let run = task.activeRun {
            VStack(alignment: .leading, spacing: 6) {
                Button("Open current run") { onRun(run) }
                    .accessibilityIdentifier("helix.schedule.currentRun")
                    .buttonStyle(.link)
                    .foregroundStyle(Color.helixMint)
                if task.canEdit {
                    Text("Changing this task cancels the current run. Actions already started may still finish.")
                        .foregroundStyle(Color.helixOutput)
                }
            }
        } else if task.status == "paused" {
            Text(task.trigger != nil ? "Resuming watches from that moment. Anything that arrived while paused doesn’t start a run." :
                task.repeat == "once" ? "If the time has passed, resuming starts this task as soon as possible." :
                "Resuming skips dates missed while paused.")
                .foregroundStyle(Color.helixOutput)
        }
    }

    private func summary(_ task: PlannerSchedule, split: Bool) -> some View {
        Grid(alignment: .leading, horizontalSpacing: 22, verticalSpacing: 10) {
            if let pending = task.pending {
                let count = pending.count > 1 ? " · \(pending.count) runs combined" : ""
                field("Pending", plannerStamp(pending.latestDue, zone: task.zone) + count)
            }
            if let trigger = task.trigger {
                if trigger.waiting > 0 { field("Waiting", trigger.waiting.formatted() + " new since the last run") }
                field("Runs today", "\(trigger.usedToday) of \(trigger.dailyLimit)")
            }
            if !split { field("Workspace", context.projectName(task.project)) }
            if task.project == PlannerContext.taskFolder, let folder = HelixLocalFolder.task(task.id) {
                GridRow {
                    Text("Files").font(type.regular(12)).foregroundStyle(Color.helixOutput)
                    Button("Show in Finder") { NSWorkspace.shared.open(folder) }.buttonStyle(.link)
                        .accessibilityIdentifier("helix.schedule.folder")
                }
            }
            field("ChatGPT", context.profileName(task.account))
            field("Mode", task.mode == "persistent" ? "Persistent" : "Local continuation")
            if let gmail = task.gmail { field("Gmail", context.mailLabel(gmail)) }
            if !task.ended && task.trigger == nil { field("Mac wake", wakeDescription(task)) }
            if task.trigger == nil && (task.nextDue == nil || task.repeat != "once") {
                field(task.repeat == "once" ? "Scheduled for" : "Start date", task.startDate)
            }
        }
        .textSelection(.enabled)
    }

    private func field(_ label: String, _ value: String) -> some View {
        GridRow(alignment: .firstTextBaseline) {
            Text(label).font(type.regular(12)).foregroundStyle(Color.helixOutput).fixedSize()
            Text(verbatim: value).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    private func wakeDescription(_ task: PlannerSchedule) -> String {
        if task.status == "paused" { return task.wake ? "Paused" : "Off" }
        if !task.wake { return "Off · Run when Mac is available" }
        guard wakeAvailable else { return "Run when Mac is available" }
        guard let due = task.nextDue else { return "No upcoming wake" }
        if context.wake["status"] as? String == "scheduled", let at = context.wake["at"] as? Int64,
           at == due || at == due - 60 {
            let title = context.fixture ? "Simulated for" : "Scheduled for"
            return "\(title) \(plannerStamp(at, zone: task.zone))"
        }
        if context.wake["status"] as? String == "scheduled" {
            return "Requested · only the next wake is scheduled"
        }
        return "Wake requested · awaiting confirmation"
    }

    private func change(_ task: PlannerSchedule, _ command: String) {
        guard !changing else { return }
        changing = true
        let selection = state.selected
        Task {
            defer {
                changing = false
                onChange()
            }
            do {
                let result = try await transport.send("schedule." + command, ["id": task.id, "revision": task.revision])
                if command == "run_now" {
                    guard let run = (result as? PlannerContext.Object)?["run"] as? String else {
                        error = "Couldn’t confirm the launch. Check run history before trying again."
                        return
                    }
                    if visible && state.selected == selection { onRun(run) }
                } else if command == "delete", state.selected == task.id {
                    state.selected = nil
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private struct PlannerInstructions: View {
    @Environment(\.helixType) private var type
    let prompt: String
    @State private var expanded = false
    @State private var copied = false

    var body: some View {
        let long = prompt.count > 350 || prompt.lazy.filter(\.isNewline).prefix(6).count == 6
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Instructions").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : "Copy instructions", id: "schedule.copyInstructions",
                                hint: "Copies the task instructions to the clipboard.", size: 23) {
                    HelixFormat.copy(prompt)
                    copied = true
                }
                .task(id: copied) {
                    guard copied else { return }
                    try? await Task.sleep(for: .seconds(2))
                    if !Task.isCancelled { copied = false }
                }
            }
            Text(verbatim: prompt)
                .font(type.regular(14))
                .lineSpacing(4)
                .textSelection(.enabled)
                .lineLimit(long && !expanded ? 6 : nil)
                .fixedSize(horizontal: false, vertical: true)
            if long {
                Button(expanded ? "Show less" : "Show full instructions") { expanded.toggle() }
                    .accessibilityIdentifier("helix.schedule.expandInstructions")
                    .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                    .buttonStyle(.link)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(Color.helixPanel, in: HelixShape(13))
    }
}
