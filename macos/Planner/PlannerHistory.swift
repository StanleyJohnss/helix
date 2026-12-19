import SwiftUI

@MainActor
struct PlannerHistory: View {
    let task: PlannerSchedule
    let transport: Transport
    let onRun: (String) -> Void

    @State private var records: [PlannerRun] = []
    @State private var more = true
    @State private var loading = false
    @State private var error: String?
    private let pageSize = 30

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Run history").font(.title3.weight(.semibold))
                Spacer()
                if task.last != nil {
                    Button {
                        records.removeAll()
                        more = true
                        Task { await load() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(loading)
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Refresh run history")
                    .help("Refresh run history")
                }
            }
            if task.last == nil {
                Text("No runs yet").foregroundStyle(.secondary)
            } else {
                ForEach(records) { run in
                    entry(run)
                    Divider()
                }
                if loading {
                    ProgressView().controlSize(.small)
                } else if let error {
                    Text(error).foregroundStyle(.red).textSelection(.enabled)
                    Button("Try again") { Task { await load() } }
                } else if more && !records.isEmpty {
                    Button("Show earlier runs") { Task { await load() } }
                }
            }
        }
        .task { if records.isEmpty && task.last != nil { await load() } }
    }

    private func entry(_ run: PlannerRun) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Text(run.status.capitalized).font(.headline)
                if !run.delay.isEmpty { Text(run.delay).foregroundStyle(.secondary) }
                Spacer()
                Button("View chat") { onRun(run.id) }
                    .accessibilityHint("Open this run in its project")
            }
            if let result = run.result, !result.isEmpty {
                Text(verbatim: result)
                    .font(.body)
                    .lineLimit(5)
                    .textSelection(.enabled)
                    .padding(.vertical, 3)
            }
            if run.count > 1 {
                Text("First missed · \(plannerStamp(run.firstDue, zone: run.zone))")
            }
            Text("Due · \(plannerStamp(run.latestDue, zone: run.zone))")
            Text("Started · \(plannerStamp(run.actual, zone: run.zone, seconds: true))")
            Text("\(run.zone) · Revision \(run.revision)").foregroundStyle(.secondary)
        }
        .font(.callout)
    }

    private func load() async {
        guard !loading, more else { return }
        loading = true
        error = nil
        defer { loading = false }
        do {
            let response = try await transport.send("schedule.history", [
                "id": task.id, "offset": records.count, "limit": pageSize
            ])
            let page = try plannerDecode([PlannerRun].self, response)
            try Task.checkCancellation()
            let known = Set(records.map(\.id))
            records.append(contentsOf: page.filter { !known.contains($0.id) })
            more = page.count == pageSize
        } catch is CancellationError {
            return
        } catch {
            self.error = error.localizedDescription
        }
    }
}
