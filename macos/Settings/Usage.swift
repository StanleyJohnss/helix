import AppKit
import SwiftUI
import WebKit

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
        guard let input else { return "—" }
        if let window, window > 0 { return "\(input.formatted()) of \(window.formatted())" }
        return input.formatted()
    }

    var cache: String? {
        guard let cached else { return nil }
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
    enum Meter: String { case usage, context }
    static let panelWidth: CGFloat = 310
    typealias Compaction = @MainActor () async throws -> Bool
    private let account: String?
    typealias CheckLimits = @MainActor () async throws -> Void
    private let check: CheckLimits?
    private let report: UsageReadings
    private let accountName: String
    private let paused: Bool
    private let showUsage: (() -> Void)?
    private let reset: Date?
    private let runs: [HelixObject]
    private let reading: ContextReading
    let compact: Compaction?
    private let showMemory: (() -> Void)?
    @Binding private var selected: Meter?
    @ObservedObject private var website = UsageWebsite.shared
    @Environment(\.helixWindowVisible) private var visible
    @State private var active = NSApp.isActive
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    // A late dismissal must not close the panel the user just switched to.
    private func presented(_ meter: Meter) -> Binding<Bool> {
        Binding(get: { selected == meter }, set: { open in
            if open { selected = meter }
            else if selected == meter { selected = nil }
        })
    }

    init(provider: HelixObject, context: HelixObject, runs: [HelixObject], selected: Binding<Meter?>,
         compact: Compaction?, check: CheckLimits? = nil, showUsage: (() -> Void)? = nil, showMemory: (() -> Void)? = nil) {
        let connected = provider.flag("connected") && !provider.flag("pending_removal")
        account = connected ? provider["account"] as? String : nil
        paused = connected && provider.flag("usage_limited")
        report = UsageReadings(provider: provider, website: UsageWebsite.shared.report)
        accountName = HelixAccountNames.shared.name(for: provider)
        self.check = check
        let seconds = provider.number("usage_resets_at")
        reset = seconds > 0 ? Date(timeIntervalSince1970: Double(seconds)) : nil
        self.showUsage = showUsage
        self.runs = runs
        _selected = selected
        reading = ContextReading(context)
        self.compact = compact
        self.showMemory = showMemory
    }

    private func hint(_ windows: [UsageSource.Window], now: Date) -> String {
        var lines = [report.fromWebsite(at: now) ? "Usage · ChatGPT website" : "Usage · ChatGPT plan"]
        if paused { lines.append("Helix requests are paused.") }
        for window in windows {
            var label = window.label + " · " + window.percent + " left"
            if let time = window.countdown(at: now) { label += " · Resets in " + time }
            lines.append(label)
        }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        let refresh = visible && active ? website.nextRefresh(for: account) : nil
        HStack(spacing: 0) {
            if account != nil || !runs.isEmpty {
                TimelineView(.explicit(report.ticks)) { _ in
                    let now = Date.now
                    let windows = report.current(at: now)
                    let limit = windows.min { $0.remaining < $1.remaining }
                    MeterButton(meter: .usage, title: "Usage", value: limit.map { $0.percent + " left" },
                                hint: account == nil ? "Usage for this chat" : hint(windows, now: now),
                                warning: paused || (limit?.remaining ?? 100) < 10, open: presented(.usage)) {
                        HelixGlyph(.gauge, size: 16)
                    }
                }
                .anchorPreference(key: MeterAnchors.self, value: .bounds) { [.usage: $0] }
            }
            if reading.input != nil || selected == .context {
                MeterButton(meter: .context, title: "Context", value: reading.share, hint: reading.hint,
                            warning: (reading.fraction ?? 0) >= 0.85, open: presented(.context)) {
                    gauge
                }
                .anchorPreference(key: MeterAnchors.self, value: .bounds) { [.context: $0] }
            }
        }
        .onChange(of: account) { selected = nil }
        .onAppear { active = NSApp.isActive }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in active = true }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in active = false }
        .task(id: refresh) {
            if let refresh { await website.refreshWhenDue(refresh) }
        }
    }

    func panel(_ anchors: MeterAnchors.Value) -> some View {
        GeometryReader { room in
            if let selected, let anchor = anchors[selected] {
                MeterPopover(button: room[anchor], width: room.size.width, open: presented(selected)) {
                    switch selected {
                    case .usage: usageDetails
                    case .context: contextDetails
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("helix.meter." + selected.rawValue)
                .accessibilityLabel(selected == .usage ? "Usage details" : "Context details")
                .accessibilityAction(.escape) { self.selected = nil }
                .id(selected)
                .transition(.scale(scale: 0.96, anchor: .bottom).combined(with: .opacity))
            }
        }
        .helixMotion(HelixMotion.quick, value: selected)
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
                if reading.input != nil {
                    legend
                    measure("Input tokens", value: reading.tokens)
                    if let cache = reading.cache { measure("Cached input", value: cache) }
                    Text(reading.reference ? "Last request · Astra reference window" : "Last request")
                        .foregroundStyle(.secondary).font(.callout)
                }
            }
            .monospacedDigit()
            CompactContext(action: compact, showMemory: showMemory.map { show in
                { selected = nil; show() }
            })
        }
        .meterPanel()
    }

    var usageDetails: some View {
        let chat = ChatUsage(runs)
        return TimelineView(.explicit(report.ticks)) { _ in
            let now = Date.now
            let windows = report.current(at: now)
            let hasPlan = paused || !windows.isEmpty || check != nil
            VStack(alignment: .leading, spacing: 10) {
                if hasPlan {
                    HStack {
                        Text("ChatGPT limits").font(.headline)
                        Spacer()
                        if report.fromWebsite(at: now), let date = windows.first?.observedAt {
                            Text("Web · \(date, style: .time)").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    if windows.isEmpty, let account, let check {
                        MissingPlanReading(account: account, name: accountName, check: check).id(account)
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
                }
                ResetNoticeRow(hasPlan: hasPlan, selected: $selected)
                if let chat {
                    if hasPlan { Divider() }
                    chatDetails(chat)
                }
                if account != nil || showUsage != nil {
                    if hasPlan || chat != nil { Divider() }
                    usageActions
                }
            }
            .meterPanel()
        }
        .onAppear {
            ResetMonitor.shared.refresh()
            if let account { UsageWebsite.shared.refresh(account, maxAge: 60) }
        }
    }

    private var usageActions: some View {
        HStack(spacing: 8) {
            if account != nil {
                Button {
                    #if !HELIX_UI_TESTING
                    selected = nil
                    HelixFormat.manageUsage()
                    #endif
                } label: {
                    HStack(spacing: 5) {
                        Text("Manage usage")
                        Image(systemName: "arrow.up.right").font(.caption).accessibilityHidden(true)
                    }
                }
                .help("Open ChatGPT usage in your default browser")
                .accessibilityIdentifier("helix.meter.manage")
                #if HELIX_UI_TESTING
                .disabled(true)
                #endif
            }
            if let showUsage {
                Button("Details…") {
                    selected = nil
                    showUsage()
                }
                .fixedSize()
                .help("Show chat usage details")
                .accessibilityIdentifier("helix.meter.details")
                .accessibilityLabel("Chat usage details")
                .accessibilityHint("Shows a breakdown of usage for this chat.")
            }
        }
        .buttonStyle(UsageActionStyle())
    }

    private func chatDetails(_ chat: ChatUsage) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("This chat").font(.headline)
                Spacer()
                if chat.partial {
                    Text("Partial data").font(.callout).foregroundStyle(.secondary)
                }
            }
            measure("Input tokens", value: chat.input?.formatted() ?? "—")
            measure("Cached input", value: chat.cached?.formatted() ?? "—")
            measure("Cache hit rate", value: chat.share?.formatted(.percent.precision(.fractionLength(0...1))) ?? "—")
            measure("Output tokens", value: chat.output?.formatted() ?? "—")
            measure("Est. token cost", value: chat.estimate.map(Self.dollars) ?? "—")
            if chat.estimate != nil {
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

    private var usedShade: Color { (reading.fraction ?? 0) >= 0.85 ? .helixAmber : .helixMint }
    private var cachedShade: Color { usedShade.opacity(0.8) }

    private var contextBar: some View {
        let used = min(1, max(0, reading.fraction ?? 0))
        let cached = used * min(1, max(0, reading.cacheShare ?? 0))
        let mark = reading.limit.flatMap { limit in reading.window.map { Double(limit) / Double($0) } }
        return GeometryReader { track in
            ZStack(alignment: .leading) {
                Color.helixTint
                if used > 0 {
                    usedShade.frame(width: max(4, track.size.width * used))
                }
                if cached > 0 {
                    // The seam distinguishes cached input even when both shades look alike.
                    Color.helixPopover.overlay(cachedShade)
                        .frame(width: track.size.width * cached)
                        .overlay(alignment: .trailing) {
                            if cached < used { Color.helixPopover.frame(width: 1) }
                        }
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

    private var legend: some View {
        func short(_ count: Int64) -> String { count.formatted(.number.notation(.compactName)) }
        func key(_ shade: Color, _ text: String) -> some View {
            HStack(spacing: 5) {
                RoundedRectangle(cornerRadius: 2).fill(shade).frame(width: 6, height: 6).accessibilityHidden(true)
                Text(text)
            }
        }
        return HStack(spacing: 12) {
            key(usedShade, "Used")
            if reading.cached != nil { key(cachedShade, "Cached") }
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
                .contentTransition(.numericText())
                .helixMotion(HelixMotion.quick, value: value)
        }
    }
}

@MainActor
private struct ResetNoticeRow: View {
    let hasPlan: Bool
    @Binding var selected: HelixUsageControl.Meter?
    @ObservedObject private var resets = ResetMonitor.shared
    @State private var lastTick = Date.now
    @State private var hovering = false

    var body: some View {
        if let notice = resets.presentation(at: .now) {
            let next = min(notice.expiresAt, lastTick + 60)
            if hasPlan { Divider() }
            HStack(spacing: 4) {
                if let url = notice.link {
                    Button {
                        #if !HELIX_UI_TESTING
                        selected = nil
                        NSWorkspace.shared.open(url)
                        #endif
                    } label: {
                        HStack(spacing: 6) {
                            if notice.kind == .banked {
                                Circle().fill(Color.helixMint).frame(width: 6, height: 6).accessibilityHidden(true)
                            }
                            Text(notice.text)
                            if notice.kind == .scheduled {
                                Image(systemName: "arrow.up.right").font(.caption).accessibilityHidden(true)
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: 22, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(hovering ? Color.helixConversation : .helixMuted)
                    .onHover { hovering = $0 }
                    .help(notice.kind == .banked ? "Open ChatGPT Usage" : "Open the reset announcement")
                } else {
                    Text(notice.text).frame(maxWidth: .infinity, alignment: .leading)
                }
                if notice.dismissible {
                    HelixIconButton("xmark", "Dismiss reset notice", id: "usage.reset.dismiss",
                                    hint: "Hides this notice without changing reset alerts.", size: 22, glyphSize: 12) {
                        resets.dismiss(notice.id)
                    }
                }
            }
            .font(.system(size: 12))
            .lineLimit(1)
            .minimumScaleFactor(0.9)
            .foregroundStyle(Color.helixMuted)
            .task(id: next) {
                // Personal readings can expire before a reset announcement does.
                do { try await Task.sleep(for: .seconds(next.timeIntervalSinceNow)) } catch { return }
                lastTick = .now
            }
            if !hasPlan { Divider() }
        }
    }
}

@MainActor
private struct MissingPlanReading: View {
    let account: String
    let name: String
    let check: HelixUsageControl.CheckLimits
    @ObservedObject private var website = UsageWebsite.shared
    @State private var checking = true
    @State private var failed = false

    var body: some View {
        let linked = website.account == account && website.linked
        VStack(alignment: .leading, spacing: 5) {
            if linked && website.checking {
                Text("Checking ChatGPT Usage…")
            } else if linked, let message = website.message {
                Text(message)
            } else if checking {
                Text("Checking limits…")
            } else {
                Text(failed ? "Couldn’t check limits." : "ChatGPT didn’t report a balance.")
            }
            if !linked || (!website.checking && website.message != nil) {
                Button(linked ? "Reconnect Usage…" : "Sign in to see limits…") {
                    website.show(account, name: name)
                }
                .buttonStyle(UsageActionStyle())
                .accessibilityIdentifier("helix.meter.usage.signIn")
                .accessibilityHint("Opens a separate window to connect ChatGPT Usage.")
            }
        }
        .font(.callout).foregroundStyle(.secondary)
        .task {
            do { try await check() } catch { failed = true }
            checking = false
        }
    }
}

private extension View {
    func meterPanel() -> some View {
        font(.system(size: 13))
            .padding(16)
            .frame(width: HelixUsageControl.panelWidth, alignment: .leading)
            .background(Color.helixSurface)
    }
}

private struct UsageActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @State private var hovering = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
            .background(configuration.isPressed ? Color.helixPress : (hovering && enabled ? .helixSelection : .helixTint),
                        in: HelixShape(8, .continuous))
            .opacity(enabled ? 1 : 0.45)
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
    }
}

private struct MeterButton<Icon: View>: View {
    let meter: HelixUsageControl.Meter
    let title: String
    let value: String?
    let hint: String
    let warning: Bool
    @Binding var open: Bool
    @ViewBuilder let icon: () -> Icon
    @State private var hovering = false

    private func reading(_ text: String) -> some View {
        HStack(spacing: 6) {
            icon()
            Text(text)
        }
        .fixedSize()
        .padding(.horizontal, 8)
    }

    var body: some View {
        Button { open.toggle() } label: {
            ViewThatFits(in: .horizontal) {
                reading([title, value].compactMap { $0 }.joined(separator: " "))
                if let value { reading(value) }
                icon().frame(width: 28)
            }
            .font(.system(size: 12)).monospacedDigit()
            .foregroundStyle(warning ? Color.helixAmber : (open || hovering ? .helixConversation : .helixMuted))
            .frame(minHeight: 30)
            .background(open ? Color.helixSelection : hovering ? .helixHover : .clear,
                        in: HelixShape(8, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(hint)
        .accessibilityLabel(title)
        .accessibilityIdentifier("helix.composer." + meter.rawValue)
        .accessibilityValue((open ? "Expanded, " : "Collapsed, ") + hint)
        .accessibilityHint(open ? "Hides the details. Escape also closes them." : "Shows details above the message field.")
        .onHover { hovering = $0 }
        .helixMotion(HelixMotion.quick, value: open)
        .onChange(of: open) { _, open in if !open { hovering = false } }
        .onDisappear { hovering = false }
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
                .accessibilityIdentifier("helix.meter.compact")
                if let showMemory {
                    Spacer()
                    Button("Working memory", action: showMemory)
                        .help("Open working notes and version history")
                        .accessibilityIdentifier("helix.meter.memory")
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            if let message {
                Text(message).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The limits ChatGPT reported for the selected account, for Settings.
@MainActor
struct HelixPlanLimits: View {
    let provider: HelixObject
    @ObservedObject private var website = UsageWebsite.shared

    var body: some View {
        let report = UsageReadings(provider: provider, website: website.report)
        TimelineView(.explicit(report.ticks)) { _ in
            let now = Date.now
            let windows = report.current(at: now)
            if !windows.isEmpty {
                Divider()
                VStack(alignment: .leading, spacing: 16) {
                    if report.fromWebsite(at: now), let date = windows.first?.observedAt {
                        Text("ChatGPT Usage · \(date, style: .time)").font(.callout).foregroundStyle(.secondary)
                    }
                    ForEach(windows) { UsageBar(limit: $0, now: now) }
                }
                .padding(.top, 14)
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
                    Capsule().fill(Color.helixTint)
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

extension LegacyUsageStore {
    @MainActor static func contains(_ identifier: UUID) async -> Bool {
        // On a cold launch WebKit can dispatch to an uninitialized run loop
        // if the class-level lookup is the first WebKit call in the process.
        let bootstrap = WKWebsiteDataStore.nonPersistent()
        defer { withExtendedLifetime(bootstrap) {} }
        return await WKWebsiteDataStore.allDataStoreIdentifiers.contains(identifier)
    }
}

/// Older builds kept a separate Usage website profile per registration.
/// Only look up the old identifier. Never open the account's store or a web view.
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
                    .padding(.top, 12)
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
            let present = await LegacyUsageStore.contains(identifier)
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
                if await LegacyUsageStore.contains(identifier) {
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
