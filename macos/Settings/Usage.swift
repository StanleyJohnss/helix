import AppKit
import SwiftUI
#if !HELIX_UI_TESTING
import WebKit // Removal of the retired Usage store only.
#endif

/// The last model request is a measurement, not a running token count.
/// In particular a local edit cannot predict the next provider reading.
private struct ContextReading {
    let input: Int64?
    let cached: Int64?
    let cacheShare: Double?
    let window: Int64?
    /// Room the service keeps free before it calls the window nearly full.
    let limit: Int64?
    let reference: Bool

    init(_ state: HelixObject) {
        let last = state.object("last_request")
        input = (last["input_tokens"] as? NSNumber)?.int64Value
        cached = (last["cached_tokens"] as? NSNumber)?.int64Value
        cacheShare = (last["cache_share"] as? NSNumber)?.doubleValue
        window = (last["context_window"] as? NSNumber)?.int64Value
        let reserve = (last["reserve"] as? NSNumber)?.int64Value
        limit = window.flatMap { size in reserve.flatMap { $0 > 0 && $0 < size ? size - $0 : nil } }
        reference = last.string("window_source") == "reference"
    }

    var fraction: Double? {
        guard let input, let window, window > 0 else { return nil }
        return Double(input) / Double(window)
    }

    private func percent(_ ratio: Double) -> String {
        if ratio > 0 && ratio < 0.001 { return "<0.1%" }
        return ratio.formatted(.percent.precision(.fractionLength(0...1)))
    }

    var used: String? { fraction.map { percent($0) + " used" } }
    var share: String? { fraction?.formatted(.percent.precision(.fractionLength(0))) }

    var tokens: String {
        guard let input else { return "Not reported" }
        if let window, window > 0 { return "\(input.formatted()) of \(window.formatted())" }
        return input.formatted()
    }

    var cache: String {
        guard let cached else { return "Not reported" }
        guard let cacheShare else { return cached.formatted() }
        return "\(cached.formatted()) · " + percent(cacheShare)
    }

    var hint: String {
        guard input != nil else { return "Context window" }
        return ["Last input · \(tokens) tokens", used].compactMap { $0 }.joined(separator: " · ")
    }
}

@MainActor
struct HelixUsageControl: View {
    typealias Compaction = @MainActor () async throws -> Bool
    private let account: String?
    private let report: UsageSource?
    private let paused: Bool
    private let reading: ContextReading
    private let compact: Compaction?
    private let showMemory: (() -> Void)?
    @State private var presented = false
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(provider: HelixObject, context: HelixObject, compact: Compaction?, showMemory: (() -> Void)? = nil) {
        let connected = provider.flag("connected") && !provider.flag("pending_removal")
        account = connected ? provider["account"] as? String : nil
        paused = connected && provider.flag("usage_limited")
        report = UsageSource.report(for: provider)
        reading = ContextReading(context)
        self.compact = compact
        self.showMemory = showMemory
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
        var lines = [reading.hint]
        if paused { lines.append("Helix requests are paused.") }
        for window in windows {
            var label = window.label + " · " + window.percent + " left"
            if let time = window.countdown(at: now) { label += " · Resets in " + time }
            lines.append(label)
        }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        live { windows, now in
            let label = hint(windows, now: now)
            // Hidden until the first request: there is nothing to measure yet.
            if paused || presented || !windows.isEmpty || reading.input != nil {
                Button {
                    presented.toggle()
                } label: {
                    HStack(spacing: 7) {
                        let limit = windows.min { $0.remaining < $1.remaining }
                        gauge(limit)
                        if let limit {
                            Text(limit.percent)
                                .font(.system(size: 12)).monospacedDigit()
                                .foregroundStyle(paused || limit.remaining < 10 ? Color.helixAmber : Color.helixMuted)
                        } else {
                            // Named, because the number is otherwise the plan limit left.
                            Text(["Context", reading.share].compactMap { $0 }.joined(separator: " "))
                                .font(.system(size: 12)).monospacedDigit()
                                .foregroundStyle(paused ? Color.helixAmber : Color.helixMuted)
                        }
                    }
                    .padding(.horizontal, 8)
                    .frame(minHeight: 28)
                    .background(presented ? Color.helixSelection : hovering ? .helixHover : .clear,
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .fixedSize()
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .focusEffectDisabled()
                .help(label)
                .accessibilityLabel("Context window and usage")
                .accessibilityValue(label)
                .onHover { hovering = $0 }
                .onChange(of: presented) { _, open in if !open { hovering = false } }
                .onDisappear { hovering = false }
            }
        }
        .popover(isPresented: $presented, arrowEdge: .top) { details }
        .onChange(of: account) { presented = false }
    }

    /// The plan limit left, the same value as the number beside it. Without
    /// limits, the context the last request used. Amber when either runs out.
    private func gauge(_ limit: UsageSource.Window?) -> some View {
        let context = reading.fraction ?? 0
        let fraction = min(1, max(0, limit.map { Double($0.remaining) / 100 } ?? context))
        let low = context >= 0.85 || (limit?.remaining ?? 100) < 10
        return Capsule().fill(Color.helixPress)
            .overlay(alignment: .leading) {
                Capsule().fill(low ? Color.helixAmber : Color.helixOutput)
                    .frame(width: fraction > 0.001 ? max(4, 22 * fraction) : 0)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: fraction)
            }
            .frame(width: 22, height: 4)
            .accessibilityHidden(true)
    }

    var details: some View {
        live { windows, now in
            let previous = report?.previous(at: now) ?? []
            VStack(alignment: .leading, spacing: 13) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Context window").font(.headline)
                        Spacer()
                        if let used = reading.used { Text(used).fontWeight(.medium) }
                    }
                    contextBar
                    if let input = reading.input {
                        legend(input)
                        measure("Input tokens", value: reading.tokens)
                        Text(reading.reference ? "Last request · Astra reference window" : "Last request")
                            .foregroundStyle(.secondary).font(.callout)
                    } else {
                        Text("No input tokens reported yet.").foregroundStyle(.secondary)
                    }
                }
                .monospacedDigit()
                CompactContext(action: compact, showMemory: showMemory.map { show in
                    { presented = false; show() }
                })
                if paused || !windows.isEmpty || !previous.isEmpty {
                    Divider()
                    HStack {
                        Text("ChatGPT limits").font(.headline)
                        Spacer()
                        if let report, let latest = windows.map({ $0.observedAt ?? report.observedAt }).max() {
                            Text("Updated \(latest, style: .time)")
                                .foregroundStyle(.secondary).font(.caption).monospacedDigit()
                        }
                    }
                    if paused {
                        Label("Helix requests are paused.", systemImage: "pause.circle")
                            .foregroundStyle(Color.helixAmber)
                    }
                    ForEach(windows) { limit in
                        UsageBar(limit: limit, now: now)
                    }
                    if let report, !previous.isEmpty {
                        Text("Last reported").font(.subheadline.weight(.medium))
                        ForEach(previous) { limit in
                            VStack(alignment: .leading, spacing: 4) {
                                measure(limit.label, value: limit.percent + " left")
                                Text((limit.observedAt ?? report.observedAt)
                                    .formatted(date: .abbreviated, time: .shortened))
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if account != nil {
                    Divider()
                    if !paused && windows.isEmpty && previous.isEmpty {
                        Text("Plan limit percentages appear here when returned by ChatGPT.")
                            .foregroundStyle(.secondary).font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Button {
                        #if !HELIX_UI_TESTING
                        presented = false
                        HelixFormat.manageUsage()
                        #endif
                    } label: {
                        HStack(spacing: 5) {
                            Text("Manage usage")
                            Image(systemName: "arrow.up.right").font(.caption)
                        }
                    }
                    .buttonStyle(.link)
                    .help("Open ChatGPT usage in your default browser")
                    #if HELIX_UI_TESTING
                    .disabled(true)
                    #endif
                }
            }
            .font(.system(size: 13))
            .padding(16)
            .frame(width: 310, alignment: .leading)
            .background(Color.helixSurface)
        }
    }

    private static let cachedShade = Color.helixMint.opacity(0.55)

    private var contextBar: some View {
        let used = min(1, max(0, reading.fraction ?? 0))
        let cached = used * min(1, max(0, reading.cacheShare ?? 0))
        let full = used >= 0.85
        let mark = reading.limit.flatMap { limit in reading.window.map { Double(limit) / Double($0) } }
        return GeometryReader { track in
            ZStack(alignment: .leading) {
                Color.helixLine
                if used > 0 {
                    (full ? Color.helixAmber : .helixMint)
                        .frame(width: max(4, track.size.width * used))
                }
                if cached > 0 {
                    // The cached part of the input is the lighter shade.
                    Color.helixPopover.opacity(0.45)
                        .frame(width: track.size.width * cached)
                }
            }
            .clipShape(Capsule())
            .overlay(alignment: .leading) {
                if let mark { Self.marker.offset(x: track.size.width * mark) }
            }
        }
        .frame(height: 6)
        .accessibilityHidden(true)
    }

    private static var marker: some View {
        Capsule().fill(Color.helixMuted).frame(width: 1.5, height: 11)
    }

    private func legend(_ input: Int64) -> some View {
        func short(_ count: Int64) -> String { count.formatted(.number.notation(.compactName)) }
        func key(_ shade: Color, _ text: String) -> some View {
            HStack(spacing: 5) {
                RoundedRectangle(cornerRadius: 2).fill(shade).frame(width: 6, height: 6).accessibilityHidden(true)
                Text(text)
            }
        }
        return HStack(spacing: 12) {
            key(.helixMint, "Used " + short(input))
            if let cached = reading.cached {
                key(Self.cachedShade, "Cached " + short(cached)).help("Cached input: " + reading.cache)
            }
            Spacer(minLength: 0)
            if let limit = reading.limit { Text("Near limit at " + short(limit)) }
        }
        .font(.system(size: 11))
        .foregroundStyle(Color.helixMuted)
        .lineLimit(1)
        .accessibilityElement(children: .combine)
    }

    private func measure(_ label: String, value: String) -> some View {
        HStack {
            Text(label).foregroundStyle(Color.helixOutput)
            Spacer(minLength: 6)
            Text(value).multilineTextAlignment(.trailing)
        }
    }
}

private struct CompactContext: View {
    let action: HelixUsageControl.Compaction?
    let showMemory: (() -> Void)?
    @State private var busy = false
    @State private var message: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Button {
                    guard let action, !busy else { return }
                    busy = true
                    Task {
                        defer { busy = false }
                        do {
                            message = try await action() ? "Context compacted. Token counts update on the next request."
                                : "The context is already compact."
                        } catch { message = error.localizedDescription }
                    }
                } label: {
                    Label(busy ? "Compacting…" : "Compact context", systemImage: "arrow.down.right.and.arrow.up.left")
                }
                .disabled(busy || action == nil)
                .help("Use saved instructions, notes and source links on the next request. The original chat stays available.")
                if let showMemory {
                    Spacer()
                    Button("Working memory", action: showMemory).buttonStyle(.link)
                }
            }
            if let message {
                Text(message).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The limits ChatGPT reported for the selected account, for Settings.
@MainActor
struct HelixPlanLimits: View {
    private let report: UsageSource?

    init(provider: HelixObject) { report = UsageSource.report(for: provider) }

    var body: some View {
        if let report {
            TimelineView(.explicit(report.ticks)) { _ in
                let now = Date.now
                let windows = report.current(at: now)
                if !windows.isEmpty {
                    Divider()
                    VStack(alignment: .leading, spacing: 16) {
                        ForEach(windows) { UsageBar(limit: $0, now: now) }
                    }
                    .padding(.top, 14)
                }
            }
        }
    }
}

private struct UsageBar: View {
    let limit: UsageSource.Window
    let now: Date

    /// The share of the window still to run, to compare with what is left.
    private var time: Double? {
        guard let reset = limit.resetsAt, let minutes = limit.windowMinutes, reset > now else { return nil }
        return min(1, reset.timeIntervalSince(now) / Double(minutes * 60))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(limit.label)
                Spacer()
                Text("\(limit.percent) left").fontWeight(.medium).monospacedDigit()
            }
            GeometryReader { track in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.helixLine)
                    if limit.remaining > 0 {
                        Capsule().fill(limit.remaining < 10 ? Color.helixAmber : Color.helixOutput)
                            .frame(width: max(4, track.size.width * limit.remaining / 100))
                    }
                }
                .clipShape(Capsule())
                .overlay(alignment: .leading) {
                    if let time {
                        Capsule().fill(Color.helixMuted).frame(width: 1.5, height: 11)
                            .offset(x: track.size.width * time)
                    }
                }
            }
            .frame(height: 6)
            .help(time == nil ? "" : "The line marks the time left in this window")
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
