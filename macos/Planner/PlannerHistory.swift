import SwiftUI

@MainActor
struct PlannerHistory: View {
    let task: PlannerSchedule
    let transport: Transport
    let onRun: (String) -> Void

    @State private var records: [PlannerRun] = []
    @State private var more = true
    @State private var loading = false
    @State private var error: (message: String, reload: Bool)?
    private let pageSize = 30

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Run history").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                if task.last != nil {
                    HelixIconButton("arrow.clockwise", "Refresh run history", id: "schedule.refresh",
                                    hint: "Loads the latest runs of this task.", size: 23) {
                        Task { await load(reload: true) }
                    }
                    .disabled(loading)
                }
            }
            if task.last == nil {
                Text(task.ended ? "No saved runs." : "Each run opens a new chat.")
                    .foregroundStyle(Color.helixOutput)
            } else {
                ForEach(records) { run in
                    PlannerRunEntry(run: run, onRun: onRun)
                    Divider()
                }
                if loading {
                    ProgressView().controlSize(.small).helixStatus("schedule.history.progress", "Loading run history")
                } else if let error {
                    Text(error.message).foregroundStyle(Color.helixBad).textSelection(.enabled)
                    Button("Try again") { Task { await load(reload: error.reload) } }
                        .accessibilityIdentifier("helix.schedule.history.retry")
                        .accessibilityLabel("Retry loading run history")
                } else if more && !records.isEmpty {
                    Button("Show earlier runs") { Task { await load() } }
                        .accessibilityIdentifier("helix.schedule.history.more")
                } else if records.isEmpty {
                    Text("No saved runs.").foregroundStyle(Color.helixOutput)
                }
            }
        }
        .task { if records.isEmpty && task.last != nil { await load() } }
    }

    private func load(reload: Bool = false) async {
        guard !loading, reload || more else { return }
        loading = true
        error = nil
        defer { loading = false }
        do {
            let response = try await transport.send("schedule.history", [
                "id": task.id, "offset": reload ? 0 : records.count, "limit": pageSize
            ])
            let page = try plannerDecode([PlannerRun].self, response)
            try Task.checkCancellation()
            if reload {
                records = page
            } else {
                let known = Set(records.map(\.id))
                records.append(contentsOf: page.filter { !known.contains($0.id) })
            }
            more = page.count == pageSize
        } catch is CancellationError {
            return
        } catch {
            self.error = (error.localizedDescription, reload)
        }
    }
}

private struct PlannerRunEntry: View {
    let run: PlannerRun
    let onRun: (String) -> Void

    private var symbol: String {
        switch run.status {
        case "completed": "checkmark.circle"
        case "failed": "exclamationmark.circle"
        case "cancelled": "minus.circle"
        case "paused": "pause.circle"
        case "waiting": "hourglass"
        default: "clock"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Label(run.status.capitalized, systemImage: symbol)
                    .accessibilityIdentifier("helix.schedule.history.status.\(run.id)")
                    .accessibilityLabel("\(run.status.capitalized)")
                    .foregroundStyle(run.status == "failed" ? Color.helixAmber : Color.helixConversation)
                    .fixedSize()
                Text(plannerStamp(run.actual, zone: run.zone))
                    .foregroundStyle(Color.helixOutput)
                Spacer(minLength: 0)
                Button("View chat") { onRun(run.id) }
                    .buttonStyle(.link)
                    .foregroundStyle(Color.helixMint)
                    .fixedSize()
                    .accessibilityHint("Open the conversation for this run")
                    .accessibilityIdentifier("helix.schedule.history.chat." + run.id)
                    .accessibilityLabel("View chat for \(plannerStamp(run.actual, zone: run.zone))")
            }
            if run.manual == true {
                Text(run.trigger == nil ? "Manual run" : "Manual run · \(run.delay)").font(.callout).foregroundStyle(Color.helixOutput)
            } else if !run.delay.isEmpty {
                Text(run.delay).font(.callout).foregroundStyle(Color.helixOutput)
            }
            if let result = run.result, !result.isEmpty {
                Text(verbatim: result)
                    .lineSpacing(3)
                    .lineLimit(4)
                    .textSelection(.enabled)
            }
            DisclosureGroup("Timing and usage") {
                VStack(alignment: .leading, spacing: 5) {
                    if run.count > 1 {
                        Text("\(run.trigger == nil ? "First missed" : "First arrival") · \(plannerStamp(run.firstDue, zone: run.zone))")
                    }
                    if run.manual != true && run.trigger == nil {
                        Text("Due · \(plannerStamp(run.latestDue, zone: run.zone))")
                    }
                    Text("Started · \(plannerStamp(run.actual, zone: run.zone, seconds: true))")
                    Text("\(run.zone) · Revision \(run.revision)")
                    if let usage = run.usage {
                        if usage.input > 0 || usage.output > 0 {
                            Text("\(usage.input.formatted()) input tokens (\(usage.cached.formatted()) cached) · \(usage.output.formatted()) output tokens")
                                .monospacedDigit()
                        }
                        if usage.missing > 0 { Text("Some usage data is missing.") }
                    }
                }
                .padding(.vertical, 6)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .font(.callout)
            .foregroundStyle(Color.helixOutput)
        }
    }
}
