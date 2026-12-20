import AppKit
import SwiftUI
#if !HELIX_UI_TESTING
import WebKit // Removal of the retired Usage store only.
#endif

@MainActor
struct HelixUsageControl: View {
    private let account: String?
    private let report: UsageSource?
    private let paused: Bool
    @State private var presented = false
    @State private var hovering = false
    @Environment(\.colorScheme) private var scheme

    init(provider: [String: Any]) {
        let connected = provider["connected"] as? Bool == true && provider["pending_removal"] as? Bool != true
        account = connected ? provider["account"] as? String : nil
        paused = connected && provider["usage_limited"] as? Bool == true
        report = UsageSource.report(for: provider)
    }

    @ViewBuilder private func live<Content: View>(
        @ViewBuilder _ content: @escaping ([UsageSource.Window], Date) -> Content
    ) -> some View {
        if let report {
            TimelineView(.explicit(report.ticks)) { _ in
                let now = Date.now
                content(report.current(at: now), now)
            }
        } else {
            content([], .now)
        }
    }

    private func hint(_ windows: [UsageSource.Window], now: Date) -> String {
        var lines = paused ? ["Helix requests are paused."] : []
        for window in windows {
            var label = window.label + " · " + window.percent + " left"
            if let time = window.countdown(at: now) { label += " · Resets in " + time }
            lines.append(label)
        }
        if lines.isEmpty { return "View ChatGPT usage limits" }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        live { windows, now in
            let external = account != nil && windows.isEmpty && (report?.previous(at: now).isEmpty ?? true)
            let label = external ? "Open ChatGPT usage and limits in your browser" : hint(windows, now: now)
            let lowest = windows.min { $0.remaining < $1.remaining }
            Button {
                #if !HELIX_UI_TESTING
                if external {
                    HelixFormat.manageUsage()
                    return
                }
                #endif
                presented.toggle()
            } label: {
                ViewThatFits(in: .horizontal) {
                    indicator(lowest, now: now, compact: false, external: external)
                    indicator(lowest, now: now, compact: true, external: external)
                    indicator(lowest, now: now, compact: true, external: external, iconOnly: true)
                }
                .frame(height: 25)
                .background(Color.primary.opacity(hovering || presented ? 0.105 : 0.042), in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .help(label)
            .accessibilityLabel("ChatGPT usage")
            .accessibilityValue(label)
            .onHover { hovering = $0 }
        }
        .popover(isPresented: $presented, arrowEdge: .top) { details }
        .onChange(of: account) { presented = false }
    }

    private func indicator(_ limit: UsageSource.Window?, now: Date, compact: Bool, external: Bool, iconOnly: Bool = false) -> some View {
        let warning = paused || (limit?.remaining ?? 100) < 10
        let secondary = scheme == .dark ? Color(red: 0.65, green: 0.71, blue: 0.77) : Color.secondary
        let tint = warning ? Color.orange : secondary
        return HStack(spacing: 6) {
            ZStack {
                if external {
                    Image(systemName: "arrow.up.right").font(.system(size: 10, weight: .medium))
                } else {
                    Circle().stroke(tint.opacity(limit == nil ? 0.56 : 0.26), lineWidth: 1.8)
                }
                if let limit, limit.remaining > 0 {
                    Circle().trim(from: 0, to: limit.remaining / 100)
                        .stroke(tint, style: StrokeStyle(lineWidth: 1.8, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                }
                if !external && (paused || limit?.remaining == 0) { Circle().fill(.orange).frame(width: 4, height: 4) }
            }
            .frame(width: 10, height: 10)
            if let limit, !iconOnly {
                Text(limit.percent).fontWeight(.medium)
                if !compact, let remaining = limit.countdown(at: now) {
                    HStack(spacing: 4) {
                        Image(systemName: "clock.arrow.circlepath").font(.system(size: 10))
                        Text(remaining)
                    }
                    .foregroundStyle(secondary)
                }
            } else if account != nil && !iconOnly {
                Text(paused ? "Paused" : external ? "Usage" : "Limits").foregroundStyle(tint)
            }
        }
        .font(.system(size: 12))
        .monospacedDigit()
        .padding(.horizontal, 8)
        .fixedSize()
    }

    var details: some View {
        live { windows, now in
            VStack(alignment: .leading, spacing: 15) {
                HStack {
                    Text("Usage limits").font(.headline)
                    Spacer()
                    if let report, let latest = windows.map({ $0.observedAt ?? report.observedAt }).max() {
                        Text("Updated \(latest, style: .time)")
                            .foregroundStyle(.secondary).font(.caption).monospacedDigit()
                    }
                }
                if paused {
                    Label("Helix requests are paused.", systemImage: "pause.circle")
                        .foregroundStyle(.orange)
                }
                if !windows.isEmpty {
                    ForEach(windows) { limit in
                        UsageBar(limit: limit, now: now)
                    }
                } else if account == nil {
                    Text("Connect ChatGPT in Settings to see plan limits.")
                        .foregroundStyle(.secondary)
                }
                if let report {
                    let previous = report.previous(at: now)
                    if !previous.isEmpty {
                        Text("Last reported").font(.subheadline.weight(.medium))
                        ForEach(previous) { limit in
                            VStack(alignment: .leading, spacing: 4) {
                                LabeledContent(limit.label, value: limit.percent + " left")
                                Text((limit.observedAt ?? report.observedAt).formatted(date: .abbreviated, time: .shortened))
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                #if HELIX_UI_TESTING
                Label("Isolated test usage", systemImage: "testtube.2").foregroundStyle(.secondary).font(.caption)
                #else
                if account != nil {
                    Divider()
                    Button {
                        presented = false
                        HelixFormat.manageUsage()
                    } label: {
                        Label("Manage usage", systemImage: "arrow.up.right.square")
                    }
                    .buttonStyle(.link)
                    .help("Open ChatGPT Usage in your default browser")
                }
                #endif
            }
            .padding(16)
            .frame(width: 310, alignment: .leading)
        }
    }
}

private struct UsageBar: View {
    let limit: UsageSource.Window
    let now: Date

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(limit.label)
                Spacer()
                Text("\(limit.percent) left").fontWeight(.medium).monospacedDigit()
            }
            GeometryReader { track in
                Capsule().fill(Color.primary.opacity(0.1))
                    .overlay(alignment: .leading) {
                        Capsule().fill(limit.remaining < 10 ? Color.orange : Color.accentColor)
                            .frame(width: track.size.width * limit.remaining / 100)
                    }
            }
            .frame(height: 6)
            .accessibilityHidden(true)
            if let date = limit.resetsAt, let countdown = limit.countdown(at: now) {
                let stamp = date.formatted(.dateTime.month(.abbreviated).day().hour().minute())
                Text("Resets in \(countdown) · \(stamp)")
                    .foregroundStyle(.secondary).font(.callout).monospacedDigit()
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Older builds kept a separate Usage website profile per registration.
/// Only look up the old identifier. Never instantiate a web view or a store.
@MainActor
struct HelixLegacyUsageRemoval: View {
    let account: String
    var body: some View {
        #if HELIX_UI_TESTING
        EmptyView()
        #else
        if !account.isEmpty {
            LegacyRemovalButton(identifier: LegacyUsageStore.identifier(for: account)).id(account)
        }
        #endif
    }
}

#if !HELIX_UI_TESTING
@MainActor
private struct LegacyRemovalButton: View {
    let identifier: UUID
    @State private var exists = false
    @State private var confirm = false
    @State private var busy = false
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if exists {
                Button("Remove old Usage data…") { confirm = true }
                    .disabled(busy)
                    .confirmationDialog("Remove the old Usage sign-in?", isPresented: $confirm) {
                        Button("Remove data", role: .destructive) { remove() }
                    } message: {
                        Text("This removes the old Usage window’s local website data for this account. Your ChatGPT connection, chats and browser stay intact.")
                    }
                if failed {
                    Text("Couldn’t remove the old website data. Close any older copy of Helix and try again.")
                        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .task {
            let present = await WKWebsiteDataStore.allDataStoreIdentifiers.contains(identifier)
            if !Task.isCancelled { exists = present }
        }
    }

    private func remove() {
        guard exists, !busy else { return }
        busy = true
        failed = false
        Task {
            defer { busy = false }
            do {
                if await WKWebsiteDataStore.allDataStoreIdentifiers.contains(identifier) {
                    try await WKWebsiteDataStore.remove(forIdentifier: identifier)
                }
                exists = false
            } catch {
                failed = true
            }
        }
    }
}
#endif
