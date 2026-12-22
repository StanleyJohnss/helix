import AppKit
import SwiftUI

/// What the page keeps while it stays open. The session owns it, so rebuilding
/// the window for a new theme does not reset it.
@MainActor final class PlannerViewState: ObservableObject {
    @Published var selected: String?
    @Published var query = PlannerQuery()
    @Published var listPosition: String?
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
    @State private var cancelling: PlannerSchedule?
    @State private var deleting: PlannerSchedule?
    @State private var changing = false
    @State private var visible = false
    @State private var error: String?
    @State private var historyVersion = 0
    @State private var agentStatus = HelixServices.Registration.checking
    @State private var wakeStatus = HelixServices.Registration.checking
    @State private var running: Bool?
    @State private var check = 0

    init(state: PlannerViewState, transport: Transport, snapshot: [String: Any], onChange: @escaping () -> Void,
         onRun: @escaping (String) -> Void, onSettings: @escaping (String) -> Void) {
        self.state = state
        self.transport = transport
        self.onChange = onChange
        self.onRun = onRun
        self.onSettings = onSettings
        context = PlannerContext(snapshot)
        tasks = try? plannerDecode([PlannerSchedule].self, snapshot["schedules"] ?? [])
        threadCount = (snapshot["threads"] as? [PlannerContext.Object])?.count ?? 0
    }

    private var wakeAvailable: Bool {
        (wakeStatus == .enabled || context.fixture) && context.wake["ok"] as? Bool == true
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
                                        selected: $state.selected, scrollPosition: $state.listPosition, changing: changing,
                                        runNow: { change($0, "run_now") }, delete: { deleting = $0 },
                                        setActive: { change($0, $1 ? "resume" : "pause") }) { createTask }
                                .frame(width: listWidth)
                        }
                        if let task {
                            if split { Color.helixLine.frame(width: 1) }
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
            Divider()
            serviceStatus
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear { visible = true }
        .onDisappear { visible = false }
        .task(id: check) {
            agentStatus = HelixServices.agentRegistration
            wakeStatus = HelixServices.wakeRegistration
            let connected = await transport.serviceRunning()
            if !Task.isCancelled { running = connected }
        }
        .onChange(of: threadCount) { previous, current in
            if current < previous { historyVersion += 1 }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            check += 1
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
    }

    private var serviceSummary: String {
        if context.fixture { return "Test mode · System changes disabled" }
        guard let running else { return "Checking Helix service…" }
        guard running else { return "Can’t reach Helix service" }
        if agentStatus == .enabled { return "Helix service running" }
        return "Service running. Open Helix after each Mac login."
    }

    @ViewBuilder private var registrationLabels: some View {
        let wake = wakeStatus == .enabled && !wakeAvailable ? .unconfirmed : wakeStatus
        Text("Start at macOS login · \(agentStatus.rawValue)")
        Text("Wake this Mac · \(wake.rawValue)")
    }

    private var serviceStatus: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: running == true ? "clock.badge.checkmark" : "clock")
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(serviceSummary)
                if !context.fixture {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 16) { registrationLabels }
                        VStack(alignment: .leading, spacing: 3) { registrationLabels }
                    }
                    .foregroundStyle(.secondary)
                }
                if let message = context.wake["error"] as? String,
                   context.wake["status"] as? String == "error" {
                    Text(message).foregroundStyle(Color.helixBad).textSelection(.enabled)
                } else if wakeAvailable, context.wake["status"] as? String == "scheduled",
                          let at = context.wake["at"] as? Int64 {
                    let title = context.fixture ? "Simulated wake" : "Next Mac wake"
                    Text("\(title) · \(plannerStamp(at, zone: TimeZone.current.identifier)) local")
                        .foregroundStyle(.secondary)
                }
            }
            .font(.callout)
            Spacer(minLength: 0)
            Button("Manage…") { onSettings("background") }
                .buttonStyle(.link)
                .help("Manage background runs and Mac wake")
                .accessibilityLabel("Manage background runs and Mac wake")
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 10)
    }

    @ViewBuilder private var createTask: some View {
        if context.canCreate {
            Button {
                editor = PlannerDraft(context: context)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "plus")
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
        } else {
            Button(context.connected ? "Review plan…" : "Connect ChatGPT…") { onSettings("chatgpt") }
        }
    }

    private func detail(_ task: PlannerSchedule, split: Bool) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                if split {
                    Label(context.projectName(task.project), systemImage: "folder")
                        .lineLimit(1)
                        .help(context.projectName(task.project))
                } else {
                    Button {
                        state.selected = nil
                    } label: {
                        Label("All tasks", systemImage: "chevron.left")
                    }
                    .buttonStyle(.plain)
                }
                Spacer(minLength: 0)
                if changing { ProgressView().controlSize(.small) }
                if task.canRunNow {
                    Button { change(task, "run_now") } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "play.fill").font(.system(size: 10))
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
                }
                if task.canEdit {
                    let paused = task.status == "paused"
                    Button(paused ? "Resume" : "Pause") { change(task, paused ? "resume" : "pause") }
                        .buttonStyle(.plain)
                    Button {
                        editor = PlannerDraft(context: context, source: task)
                    } label: {
                        Label("Edit", systemImage: "pencil")
                    }
                    .buttonStyle(.plain)
                }
                if task.canDelete {
                    Button(role: .destructive) { deleting = task } label: {
                        Label("Delete task…", systemImage: "trash")
                    }
                    .buttonStyle(.plain)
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
                }
                if split {
                    HelixIconButton("xmark", "Close task details") { state.selected = nil }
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
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityAddTraits(.isHeader)
                            .textSelection(.enabled)
                        Label("\(task.timing) · \(task.zone)", systemImage: "calendar")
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
                    .buttonStyle(.link)
                    .foregroundStyle(Color.helixMint)
                if task.canEdit {
                    Text("Changing this task cancels the current run. Actions already started may still finish.")
                        .foregroundStyle(Color.helixOutput)
                }
            }
        } else if task.status == "paused" {
            Text(task.repeat == "once" ? "If the time has passed, resuming starts this task as soon as possible." :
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
            if !split { field("Workspace", context.projectName(task.project)) }
            if task.project == PlannerContext.taskFolder, let folder = HelixLocalFolder.task(task.id) {
                GridRow {
                    Text("Files").font(type.regular(12)).foregroundStyle(Color.helixOutput)
                    Button("Show in Finder") { NSWorkspace.shared.open(folder) }.buttonStyle(.link)
                }
            }
            field("ChatGPT", context.profileName(task.account))
            field("Mode", task.mode == "persistent" ? "Persistent" : "Local continuation")
            if let gmail = task.gmail { field("Gmail", context.mailLabel(gmail)) }
            if !task.ended { field("Mac wake", wakeDescription(task)) }
            if task.nextDue == nil || task.repeat != "once" {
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
                HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : "Copy instructions", size: 23) {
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
                    .buttonStyle(.link)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(Color.helixPanel, in: HelixShape(13))
    }
}
