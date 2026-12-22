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
    typealias CheckLimits = @MainActor () async throws -> Bool
    private let account: String?
    private let report: UsageSource?
    private let paused: Bool
    private let check: CheckLimits?
    private let reset: Date?
    private let chat: HelixObject
    private let reading: ContextReading
    private let compact: Compaction?
    private let showMemory: (() -> Void)?
    @State private var contextOpen = false
    @State private var usageOpen = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(provider: HelixObject, context: HelixObject, compact: Compaction?,
         check: CheckLimits? = nil, showMemory: (() -> Void)? = nil) {
        let connected = provider.flag("connected") && !provider.flag("pending_removal")
        account = connected ? provider["account"] as? String : nil
        paused = connected && provider.flag("usage_limited")
        report = UsageSource.report(for: provider)
        let seconds = provider.number("usage_resets_at")
        reset = seconds > 0 ? Date(timeIntervalSince1970: Double(seconds)) : nil
        self.check = check
        chat = context.object("chat_usage")
        reading = ContextReading(context)
        self.compact = compact
        self.showMemory = showMemory
    }

    private func hint(_ windows: [UsageSource.Window], now: Date) -> String {
        var lines = ["Usage · ChatGPT plan"]
        if paused { lines.append("Helix requests are paused.") }
        for window in windows {
            var label = window.label + " · " + window.percent + " left"
            if let time = window.countdown(at: now) { label += " · Resets in " + time }
            lines.append(label)
        }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        HStack(spacing: 0) {
            if account != nil || !chat.isEmpty {
                TimelineView(.explicit(report?.ticks ?? [.now])) { _ in
                    let now = Date.now
                    let windows = report?.current(at: now) ?? []
                    let limit = windows.min { $0.remaining < $1.remaining }
                    MeterButton(title: "Usage", value: limit.map { $0.percent + " left" },
                                hint: account == nil ? "Usage for this chat" : hint(windows, now: now),
                                warning: paused || (limit?.remaining ?? 100) < 10, open: $usageOpen) {
                        HelixGlyph(.gauge, size: 16)
                    }
                }
                .popover(isPresented: $usageOpen, arrowEdge: .top) { usageDetails }
            }
            if reading.input != nil || contextOpen {
                MeterButton(title: "Context", value: reading.share, hint: reading.hint,
                            warning: (reading.fraction ?? 0) >= 0.85, open: $contextOpen) {
                    gauge
                }
                .popover(isPresented: $contextOpen, arrowEdge: .top) { contextDetails }
            }
        }
        .onChange(of: account) { usageOpen = false; contextOpen = false }
    }

    private var gauge: some View {
        let fraction = min(1, max(0, reading.fraction ?? 0))
        return Capsule().fill(Color.helixPress)
            .overlay(alignment: .leading) {
                Capsule().fill(fraction >= 0.85 ? Color.helixAmber : Color.helixOutput)
                    .frame(width: fraction > 0.001 ? max(4, 22 * fraction) : 0)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: fraction)
            }
            .frame(width: 22, height: 4)
            .accessibilityHidden(true)
    }

    var contextDetails: some View {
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
                { contextOpen = false; show() }
            })
        }
        .meterPanel()
    }

    var usageDetails: some View {
        VStack(alignment: .leading, spacing: 13) {
            if let account {
                PlanReading(report: report, paused: paused, reset: reset, check: check)
                    .id(account)
            }
            if !chat.isEmpty {
                if account != nil { Divider() }
                chatDetails
            }
            if account != nil {
                Divider()
                Button {
                    #if !HELIX_UI_TESTING
                    usageOpen = false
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
        .meterPanel()
    }

    private var chatDetails: some View {
        let share = (chat["cache_share"] as? NSNumber)?.doubleValue
        func count(_ key: String) -> String {
            guard let value = (chat[key] as? NSNumber)?.int64Value else { return "—" }
            return value.formatted()
        }
        let estimate = (chat["estimated_cost_usd"] as? NSNumber)?.doubleValue
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("This chat").font(.headline)
                Spacer()
                if chat.number("missing") > 0 {
                    Text("Partial data").font(.callout).foregroundStyle(.secondary)
                }
            }
            measure("Input tokens", value: count("input_tokens"))
            measure("Cached input", value: count("cached_tokens"))
            measure("Cache hit rate", value: share?.formatted(.percent.precision(.fractionLength(0...1))) ?? "—")
            measure("Output tokens", value: count("output_tokens"))
            measure("Est. token cost", value: estimate.map(Self.dollars) ?? "—")
            if estimate != nil {
                Text("At Standard API rates").font(.callout).foregroundStyle(.secondary)
            }
        }
        .monospacedDigit()
    }

    private static func dollars(_ amount: Double) -> String {
        let style = FloatingPointFormatStyle<Double>.Currency.currency(code: "USD")
        guard amount > 0 && amount < 0.01 else { return amount.formatted(style) }
        let small = style.precision(.fractionLength(2...4))
        return amount < 0.0001 ? "<" + 0.0001.formatted(small) : amount.formatted(small)
    }

    private static var cachedShade: Color { .helixMint.opacity(0.55) }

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

private extension View {
    func meterPanel() -> some View {
        font(.system(size: 13))
            .padding(16)
            .frame(width: 310, alignment: .leading)
            .background(Color.helixSurface)
    }
}

private struct MeterButton<Icon: View>: View {
    let title: String
    let value: String?
    let hint: String
    let warning: Bool
    @Binding var open: Bool
    @ViewBuilder let icon: () -> Icon
    @State private var hovering = false

    var body: some View {
        Button { open.toggle() } label: {
            HStack(spacing: 6) {
                icon()
                ViewThatFits(in: .horizontal) {
                    Text([title, value].compactMap { $0 }.joined(separator: " ")).fixedSize()
                    if let value { Text(value).fixedSize() }
                    Color.clear.frame(width: 0, height: 1)
                }
            }
            .font(.system(size: 12)).monospacedDigit()
            .foregroundStyle(warning ? Color.helixAmber : Color.helixMuted)
            .padding(.horizontal, 8)
            .frame(minHeight: 28)
            .background(open ? Color.helixSelection : hovering ? .helixHover : .clear,
                        in: HelixShape(8, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .help(hint)
        .accessibilityLabel(title)
        .accessibilityValue(hint)
        .onHover { hovering = $0 }
        .onChange(of: open) { _, open in if !open { hovering = false } }
        .onDisappear { hovering = false }
    }
}

@MainActor
private struct PlanReading: View {
    let report: UsageSource?
    let paused: Bool
    let reset: Date?
    let check: HelixUsageControl.CheckLimits?
    @State private var checking = false
    @State private var message: String?

    private var refresh: some View {
        Button {
            guard let check, !checking else { return }
            checking = true
            message = nil
            Task {
                defer { checking = false }
                do {
                    let reported = try await check()
                    if !reported { message = "ChatGPT returned no limit data." }
                } catch { message = "Couldn’t check limits. Try again." }
            }
        } label: {
            if checking {
                ProgressView().controlSize(.small)
            } else {
                Image(systemName: "arrow.clockwise")
            }
        }
        .frame(width: 18, height: 18)
        .buttonStyle(.plain)
        .help("Check limits with ChatGPT")
        .accessibilityLabel(checking ? "Checking limits" : "Check limits")
        .disabled(checking || check == nil)
    }

    var body: some View {
        TimelineView(.explicit(report?.ticks ?? [.now])) { _ in
            let now = Date.now
            let windows = report?.current(at: now) ?? []
            let previous = report?.previous(at: now) ?? []
            VStack(alignment: .leading, spacing: 13) {
                HStack {
                    Text("ChatGPT limits").font(.headline)
                    Spacer()
                    if let report, let latest = windows.map({ $0.observedAt ?? report.observedAt }).max() {
                        Text("Updated \(latest, style: .time)")
                            .foregroundStyle(.secondary).font(.caption).monospacedDigit()
                    }
                    refresh
                }
                if paused {
                    Label {
                        if let reset, reset > now {
                            Text("Requests paused until " + reset.formatted(date: .abbreviated, time: .shortened))
                        } else {
                            Text("Helix requests are paused.")
                        }
                    } icon: { Image(systemName: "pause.circle") }
                    .foregroundStyle(Color.helixAmber)
                }
                ForEach(windows) { limit in
                    UsageBar(limit: limit, now: now, fill: .helixMint)
                }
                if let report, !previous.isEmpty {
                    Text("Last reported").font(.subheadline.weight(.medium))
                    ForEach(previous) { limit in
                        VStack(alignment: .leading, spacing: 4) {
                            LabeledContent(limit.label, value: limit.percent + " left")
                            Text((limit.observedAt ?? report.observedAt)
                                .formatted(date: .abbreviated, time: .shortened))
                                .font(.callout).foregroundStyle(.secondary)
                        }
                    }
                }
                if let message {
                    Text(message).foregroundStyle(.secondary).font(.callout)
                } else if !paused && windows.isEmpty && previous.isEmpty {
                    Text(checking ? "Checking limits…" : "No limits reported")
                        .foregroundStyle(.secondary).font(.callout)
                }
            }
        }
        .onChange(of: report?.observedAt) { message = nil }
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
    var fill: Color = .helixOutput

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
                        Capsule().fill(limit.remaining < 10 ? Color.helixAmber : fill)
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
