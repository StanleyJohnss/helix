import AppKit
import SwiftUI

@MainActor
struct ScheduledTasksView: View {
    let transport: Transport
    let onChange: () -> Void
    let onRun: (String) -> Void
    let onSettings: (String) -> Void
    let onNewProject: (() -> Void)?
    private let context: PlannerContext
    private let tasks: [PlannerSchedule]?
    private let threadCount: Int

    @State private var selected: String?
    @State private var editor: PlannerDraft?
    @State private var cancelling: PlannerSchedule?
    @State private var changing = false
    @State private var error: String?
    @State private var historyVersion = 0
    @State private var agentStatus = HelixServices.Registration.checking
    @State private var wakeStatus = HelixServices.Registration.checking
    @State private var running: Bool?
    @State private var check = 0

    init(transport: Transport, snapshot: [String: Any], onChange: @escaping () -> Void,
         onRun: @escaping (String) -> Void, onSettings: @escaping (String) -> Void,
         onNewProject: (() -> Void)? = nil) {
        self.transport = transport
        self.onChange = onChange
        self.onRun = onRun
        self.onSettings = onSettings
        self.onNewProject = onNewProject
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
                if let task = tasks.first(where: { $0.id == selected }) {
                    detail(task)
                } else {
                    overview(tasks)
                }
            } else {
                ContentUnavailableView("Couldn’t load scheduled tasks", systemImage: "calendar.badge.exclamationmark")
                Button("Reload", action: onChange).padding()
            }
            Divider()
            serviceStatus
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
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
            ScheduleEditor(draft: draft, context: context, wakeAvailable: wakeAvailable, transport: transport) { id in
                selected = id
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
                    Text(message).foregroundStyle(.red).textSelection(.enabled)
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
                .help("Manage background runs and Mac wake")
                .accessibilityLabel("Manage background runs and Mac wake")
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 12)
    }

    private func overview(_ tasks: [PlannerSchedule]) -> some View {
        let current = tasks.filter { !$0.ended }
        let ended = tasks.filter(\.ended)
        return VStack(spacing: 0) {
            if tasks.isEmpty {
                ContentUnavailableView {
                    Label("No scheduled tasks", systemImage: "calendar.badge.clock")
                } description: {
                    Text("Run a task once, daily, on weekdays, or weekly.\nHelix combines missed runs when your Mac wakes.")
                } actions: {
                    createTask
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                HStack {
                    Text("Upcoming").font(.title2.weight(.semibold))
                    Spacer()
                    createTask
                }
                .padding(.horizontal, 22)
                .padding(.vertical, 14)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        if current.isEmpty {
                            Text("No upcoming runs").foregroundStyle(.secondary).padding(.vertical)
                        }
                        ForEach(current.sorted(by: { ($0.nextDue ?? .max) < ($1.nextDue ?? .max) })) { task in
                            row(task)
                        }
                        if !ended.isEmpty {
                            Text("Past tasks")
                                .font(.title3.weight(.semibold))
                                .padding(.top, 24)
                                .padding(.bottom, 8)
                            ForEach(ended) { task in row(task) }
                        }
                    }
                    .padding(.horizontal, 22)
                    .padding(.bottom, 24)
                }
            }
        }
    }

    @ViewBuilder private var createTask: some View {
        if context.canCreate {
            Button {
                editor = PlannerDraft(context: context)
            } label: {
                Label("New task", systemImage: "plus")
            }
            .buttonStyle(.borderedProminent)
        } else if context.projects.isEmpty {
            if let onNewProject {
                Button("Create project…", action: onNewProject)
                    .help("Create a project, then return here to schedule its first task")
            } else {
                Text("Create a project in the sidebar first.").foregroundStyle(.secondary)
            }
        } else {
            Button(context.connected ? "Review ChatGPT plan…" : "Connect ChatGPT…") { onSettings("chatgpt") }
        }
    }

    private func row(_ task: PlannerSchedule) -> some View {
        VStack(spacing: 0) {
            Button {
                selected = task.id
            } label: {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: task.repeat == "once" ? "calendar" : "arrow.triangle.2.circlepath")
                        .frame(width: 22)
                        .font(.title3)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 5) {
                        Text(task.title).font(.headline).lineLimit(2)
                        Text(context.projectName(task.project) + " · " + task.timing)
                            .foregroundStyle(.secondary)
                        if let next = task.nextDue {
                            Text("Next · \(plannerStamp(next, zone: task.zone))")
                        }
                        if let last = task.last {
                            Text("Last run · \(last.status.capitalized)" + (last.delay.isEmpty ? "" : " · " + last.delay))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(.callout)
                    .multilineTextAlignment(.leading)
                    Spacer(minLength: 2)
                    status(task)
                    Image(systemName: "chevron.right").foregroundStyle(.tertiary)
                }
                .padding(.vertical, 14)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Divider()
        }
    }

    private func status(_ task: PlannerSchedule) -> some View {
        let issue = task.status == "active" ? context.accessIssue(for: task) : nil
        let blocked = task.blocked != nil || issue != nil
        let label = issue != nil ? "Needs setup" : blocked ? "Waiting" : task.status.capitalized
        return Label(label, systemImage: blocked ? "exclamationmark.circle" :
                        task.status == "paused" ? "pause.circle" :
                        task.ended ? "clock.arrow.circlepath" : "clock")
            .font(.callout)
            .foregroundStyle(blocked ? Color.orange : .secondary)
            .help(issue?.message ?? task.blocked ?? label)
    }

    private func detail(_ task: PlannerSchedule) -> some View {
        VStack(spacing: 0) {
            HStack {
                Button {
                    selected = nil
                } label: {
                    Label("All tasks", systemImage: "chevron.left")
                }
                .buttonStyle(.borderless)
                Spacer()
                if changing { ProgressView().controlSize(.small) }
                if task.canEdit {
                    Button("Edit…") { editor = PlannerDraft(context: context, source: task) }
                    let paused = task.status == "paused"
                    Button(paused ? "Resume" : "Pause") { change(task, paused ? "resume" : "pause") }
                }
                if !task.ended {
                    Button("Cancel task…", role: .destructive) { cancelling = task }
                }
            }
            .disabled(changing)
            .padding(.horizontal, 22)
            .padding(.vertical, 14)
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(task.title).font(.title.weight(.semibold)).textSelection(.enabled)
                        Spacer()
                        status(task)
                    }
                    Text(task.prompt).textSelection(.enabled)
                    Divider()
                    summary(task)
                    Divider()
                    PlannerHistory(task: task, transport: transport, onRun: onRun)
                        .id([task.id, task.last?.runId, task.last?.status, String(historyVersion)])
                }
                .frame(maxWidth: 700, alignment: .leading)
                .padding(.horizontal, 22)
                .padding(.vertical, 14)
                .frame(maxWidth: .infinity)
            }
        }
    }

    private func summary(_ task: PlannerSchedule) -> some View {
        let access = PlannerDraft.access.filter { task.grants.contains($0.0) }.map(\.1)
        return VStack(alignment: .leading, spacing: 10) {
            Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 10) {
                field("Project", context.projectName(task.project))
                field("Profile", context.profileName(task.account))
                field("Schedule", task.timing)
                if let next = task.nextDue {
                    field("Next run", plannerStamp(next, zone: task.zone) + " · " + task.zone)
                }
                if let pending = task.pending {
                    let count = pending.count > 1 ? " · \(pending.count) runs combined" : ""
                    field("Pending", plannerStamp(pending.latestDue, zone: task.zone) + count)
                }
                if !task.ended { field("Mac wake", wakeDescription(task)) }
                field("Mode", task.mode == "persistent" ? "Persistent" : "Local continuation")
                field("Tools", access.isEmpty ? "None" : access.joined(separator: ", "))
                if let topic = task.topic { field("Public topic", topic) }
                if let gmail = task.gmail { field("Gmail", gmail) }
            }
            if let issue = context.accessIssue(for: task) {
                Label(issue.message, systemImage: "exclamationmark.triangle")
                Button(issue.pane == "gmail" ? "Gmail settings…" : "ChatGPT settings…") {
                    onSettings(issue.pane)
                }
            } else if let reason = task.blocked {
                Label(reason, systemImage: "exclamationmark.triangle")
            }
            if task.canEdit && task.activeRun != nil {
                Text("Editing or pausing this task cancels the current run. Actions already started may still finish.")
                    .foregroundStyle(.secondary)
            }
            if task.status == "paused" {
                Text(task.repeat == "once" ? "If the time has passed, resuming starts this task as soon as possible." :
                    "Resuming skips dates missed while paused.")
                    .foregroundStyle(.secondary)
            }
        }
        .textSelection(.enabled)
    }

    private func field(_ label: String, _ value: String) -> some View {
        GridRow(alignment: .firstTextBaseline) {
            Text(label).foregroundStyle(.secondary).fixedSize()
            Text(value).fixedSize(horizontal: false, vertical: true)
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
        Task {
            defer {
                changing = false
                onChange()
            }
            do {
                _ = try await transport.send("schedule." + command, ["id": task.id, "revision": task.revision])
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
