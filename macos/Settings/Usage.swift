import AppKit
import Combine
import SwiftUI
import WebKit

// This web view is intentionally independent of the browser broker. Only a
// user opening Usage can start it, and the agent has no command path to it.
@MainActor
final class HelixUsageWindow: NSObject, ObservableObject, NSWindowDelegate, WKNavigationDelegate, WKUIDelegate {
    static let shared = HelixUsageWindow()
    @Published private(set) var reading: WebAllowance?
    @Published private(set) var expired = false
    @Published fileprivate var automatic = false
    @Published fileprivate var busy = false
    @Published fileprivate var message: String?
    @Published fileprivate var profile: PlanStatus?
    @Published fileprivate var retryAt = Date.distantPast
    @Published fileprivate var origin = ""
    @Published fileprivate var clearingAccounts: Set<String> = []
    @Published fileprivate var documentDate: Date?
    private var account: String?
    private var window: NSWindow?
    private var web: WKWebView?
    private weak var transport: Transport?
    private var observer: AnyCancellable?
    private var gates: [String: UsageRefreshGate] = [:]
    private var readingTask: Task<Void, Never>?
    private var expiry: Task<Void, Never>?
    private var loading: Task<Void, Never>?
    private var automaticTask: Task<Void, Never>?
    private var lastRefresh = Date.distantPast
    private var measuredThisSession = false

    func update(provider: [String: Any]) {
        let selected = provider["connected"] as? Bool == true ? provider["account"] as? String : nil
        if account != selected {
            stop()
            account = selected
        }
        if window != nil { profile = decode(provider) }
    }

    private func decode(_ object: [String: Any]) -> PlanStatus? {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return try? JSONDecoder().decode(PlanStatus.self, from: data)
    }

    func show(transport: Transport, provider: [String: Any]) {
        #if !HELIX_UI_TESTING
        update(provider: provider)
        guard let account, !account.isEmpty, !clearingAccounts.contains(account) else { return }
        if let window {
            window.makeKeyAndOrderFront(nil)
            if window.isMiniaturized { window.deminiaturize(nil) }
            if expired { Task { [weak self] in self?.refresh() } }
            return
        }

        self.transport = transport
        profile = decode(provider)
        retryAt = gates[account]?.earliest ?? .distantPast
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = WKWebsiteDataStore(forIdentifier: UsageSource.storeID(for: account))
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        let web = WKWebView(frame: .zero, configuration: configuration)
        web.navigationDelegate = self
        web.uiDelegate = self
        web.allowsBackForwardNavigationGestures = false
        web.allowsLinkPreview = false
        self.web = web
        observer = web.publisher(for: \.url).sink { [weak self, weak web] url in
            guard let self, let web, self.web === web else { return }
            self.origin = url?.host ?? ""
            self.invalidateReading()
            if UsageSource.route(url) == .usage {
                if !web.isLoading { self.readVisibleCards(web) }
            } else if url != nil {
                self.measuredThisSession = false
                self.message = "Finish signing in, then refresh Usage."
            }
        }

        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1080, height: 736),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.title = "ChatGPT usage"
        window.minSize = NSSize(width: 815, height: 515)
        window.delegate = self
        let host = NSHostingView(rootView: UsageDetail(source: self, web: web))
        host.sizingOptions = []
        window.contentView = host
        self.window = window
        window.center()
        window.makeKeyAndOrderFront(nil)
        Task { [weak self] in self?.refresh() }
        #endif
    }

    func windowWillClose(_ notification: Notification) {
        detach()
    }

    func stop() {
        window?.close()
        invalidateReading()
        account = nil
    }

    private func detach() {
        readingTask?.cancel()
        loading?.cancel()
        automaticTask?.cancel()
        observer = nil
        web?.navigationDelegate = nil
        web?.uiDelegate = nil
        web?.stopLoading()
        web = nil
        documentDate = nil
        measuredThisSession = false
        window?.contentView = nil
        window = nil
        origin = ""
        message = nil
        profile = nil
        automatic = false
        busy = false
    }

    private func invalidateReading() {
        readingTask?.cancel()
        expiry?.cancel()
        reading = nil
        expired = false
    }

    private var visible: Bool {
        guard let window else { return false }
        return window.isVisible && !window.isMiniaturized && !NSApp.isHidden
            && window.occlusionState.contains(.visible)
    }

    func windowDidChangeOcclusionState(_ notification: Notification) {
        guard visible, let web, !busy else { return }
        if web.url == nil && message == nil {
            refresh()
        } else if reading == nil && message == nil {
            readVisibleCards(web)
        }
    }

    fileprivate func autoRefresh(_ enabled: Bool) {
        automaticTask?.cancel()
        guard enabled else { return }
        automaticTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(60)) } catch { break }
                guard let self, self.visible, !self.busy, let web = self.web, !web.isLoading,
                      UsageSource.route(web.url) == .usage, self.measuredThisSession, self.retryAt <= Date(),
                      Date().timeIntervalSince(self.lastRefresh) >= 55 else { continue }
                self.refresh()
            }
        }
    }

    fileprivate func refresh() {
        #if !HELIX_UI_TESTING
        guard visible, !busy, let account, let transport, let web, !web.isLoading else { return }
        guard gates[account, default: UsageRefreshGate()].begin(now: Date()) else {
            message = "Refresh is paused. Try again after \(retryAt.formatted(date: .omitted, time: .standard))."
            return
        }
        retryAt = gates[account]?.earliest ?? .distantPast
        busy = true
        message = nil
        lastRefresh = Date()
        loading = Task { [weak self, weak web] in
            do {
                let result = try await transport.send("provider.status") as? [String: Any]
                guard let self, let web, self.web === web, !Task.isCancelled else { return }
                guard let result, result["account"] as? String == account, result["connected"] as? Bool == true else {
                    self.stop()
                    return
                }
                self.profile = self.decode(result)
                guard self.visible else { self.busy = false; return }
                self.invalidateReading()
                web.load(URLRequest(url: UsageSource.page, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30))
            } catch {
                guard let self, self.web === web, !Task.isCancelled else { return }
                self.busy = false
                self.message = "Couldn’t verify the Helix account. Refresh to try again."
                self.invalidateReading()
            }
        }
        #endif
    }

    fileprivate func cancel() {
        loading?.cancel()
        web?.stopLoading()
        invalidateReading()
        measuredThisSession = false
        documentDate = nil
        busy = false
        message = "Loading stopped. Refresh to try again."
    }

    func clearWebSession(for id: String) {
        #if !HELIX_UI_TESTING
        guard clearingAccounts.insert(id).inserted else { return }
        if account == id { stop() }
        let identifier = UsageSource.storeID(for: id)
        Task {
            defer { clearingAccounts.remove(id) }
            guard await WKWebsiteDataStore.allDataStoreIdentifiers.contains(identifier) else { return }
            let store = WKWebsiteDataStore(forIdentifier: identifier)
            await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
        }
        #endif
    }

    fileprivate func clearCurrentWebSession() {
        if let account { clearWebSession(for: account) }
    }

    private func failed(_ note: String, retryAfter: String? = nil) {
        invalidateReading()
        documentDate = nil
        busy = false
        message = note
        guard let account else { return }
        gates[account, default: UsageRefreshGate()].failed(now: Date(), retryAfter: retryAfter)
        retryAt = gates[account]?.earliest ?? .distantPast
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard web === webView, let frame = action.targetFrame, !action.shouldPerformDownload else {
            decisionHandler(.cancel)
            message = "That action needs a browser. Open Usage in your browser to continue."
            return
        }
        if !frame.isMainFrame {
            decisionHandler(["https", "about", "blob"].contains(action.request.url?.scheme ?? "") ? .allow : .cancel)
            return
        }
        guard UsageSource.route(action.request.url) != .blocked else {
            decisionHandler(.cancel)
            busy = false
            message = "This window only supports ChatGPT Usage and sign-in. Try your browser."
            return
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        guard webView === web else { decisionHandler(.cancel); return }
        guard response.isForMainFrame else { decisionHandler(.allow); return }
        guard UsageSource.route(response.response.url) != .blocked else {
            decisionHandler(.cancel)
            busy = false
            message = "Open Usage in your browser to continue."
            return
        }
        if let http = response.response as? HTTPURLResponse,
           http.statusCode == 429 || http.statusCode >= 500 {
            decisionHandler(.cancel)
            failed(http.statusCode == 429 ? "ChatGPT asked us to wait before refreshing." : "ChatGPT Usage is temporarily unavailable.",
                   retryAfter: http.value(forHTTPHeaderField: "Retry-After"))
            return
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        guard webView === web else { return }
        invalidateReading()
        documentDate = nil
        busy = true
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard webView === web else { return }
        busy = false
        documentDate = Date()
        guard UsageSource.route(webView.url) == .usage else {
            message = "Sign in to the same account and workspace, then refresh Usage."
            return
        }
        if let account { gates[account]?.success() }
        message = nil
        readVisibleCards(webView)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        guard webView === web, (error as NSError).code != NSURLErrorCancelled else { return }
        failed("The Usage page couldn’t load. Try again or open it in your browser.")
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        self.webView(webView, didFail: navigation, withError: error)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        guard webView === web else { return }
        failed("The Usage page stopped responding. Refresh to reopen it.")
    }

    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) {
        decisionHandler(.deny)
    }

    fileprivate func readVisibleCards(_ web: WKWebView) {
        guard self.web === web, let account, visible, let documentDate, UsageSource.route(web.url) == .usage else { return }
        guard Date().timeIntervalSince(documentDate) < 300 else {
            message = "Refresh Usage for current limits."
            return
        }
        readingTask?.cancel()
        readingTask = Task { [weak self, weak web] in
            // Hydration can finish after didFinish. This only checks visible DOM.
            for delay in [200, 600, 1500, 3200] {
                do { try await Task.sleep(for: .milliseconds(delay)) } catch { return }
                guard let self, let web, self.web === web, self.visible, !web.isLoading else { return }
                let limits = (try? await UsageSource.read(web)) ?? []
                guard !Task.isCancelled, self.web === web, self.visible else { return }
                if !limits.isEmpty {
                    self.message = nil
                    let snapshot = WebAllowance(account: account, limits: limits, observed: documentDate)
                    guard snapshot.current(for: account, now: Date()) else {
                        self.invalidateReading()
                        self.expired = true
                        self.message = "Refresh Usage for current limits."
                        return
                    }
                    self.measuredThisSession = true
                    self.expired = false
                    self.reading = snapshot
                    self.expiry?.cancel()
                    self.expiry = Task { [weak self] in
                        do { try await Task.sleep(for: .seconds(max(0, snapshot.validUntil.timeIntervalSinceNow))) } catch { return }
                        self?.reading = nil
                        self?.expired = true
                        if self?.window != nil { self?.message = "Refresh Usage for current limits." }
                    }
                    return
                }
            }
            self?.measuredThisSession = false
            self?.invalidateReading()
            self?.message = "No labeled limits in view. Check the page or scroll to your plan limits."
        }
    }
}

@MainActor
struct HelixUsageControl: View {
    let transport: Transport
    let provider: [String: Any]
    @ObservedObject private var source = HelixUsageWindow.shared
    @State private var presented = false
    @State private var hovering = false
    @Environment(\.colorScheme) private var scheme
    #if HELIX_UI_TESTING
    private static let fixtureStart = Date()
    #endif

    init(transport: Transport, provider: [String: Any]) {
        self.transport = transport
        self.provider = provider
    }

    private var connected: Bool { provider["connected"] as? Bool == true }
    private var paused: Bool { provider["usage_limited"] as? Bool == true }
    private var reading: WebAllowance? {
        guard connected, let account = provider["account"] as? String else { return nil }
        #if HELIX_UI_TESTING
        guard let limits = try? UsageSource.decode(provider["fixture_usage"]), !limits.isEmpty else { return nil }
        let measured = WebAllowance(account: account, limits: limits, observed: Self.fixtureStart)
        #else
        guard let measured = source.reading else { return nil }
        #endif
        return measured.current(for: account, now: Date()) ? measured : nil
    }

    private func hint(_ sample: WebAllowance?, now: Date) -> String {
        var lines: [String] = []
        if paused { lines.append("Helix requests are paused.") }
        if let sample {
            #if HELIX_UI_TESTING
            lines.append("Isolated test usage")
            #else
            lines.append("ChatGPT web usage · Separate sign-in")
            #endif
            for limit in sample.limits {
                var label = limit.period.label + " · " + limit.percent + " left"
                if let date = sample.resets[limit.period], let time = UsageReset.countdown(until: date, now: now) {
                    label += " · Resets in " + time
                } else if let reset = limit.reset {
                    label += " · Resets " + reset
                }
                lines.append(label)
            }
        } else {
            lines.append(source.expired ? "Refresh Usage for current limits" : "Check ChatGPT usage limits")
        }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        TimelineView(.everyMinute) { tick in
            let sample = reading
            let label = hint(sample, now: tick.date)
            Button { presented = true } label: {
                ViewThatFits(in: .horizontal) {
                    indicator(sample, now: tick.date, compact: false)
                    indicator(sample, now: tick.date, compact: true)
                }
                .frame(height: 25)
                .background(Color.primary.opacity(hovering || presented ? 0.105 : 0.042), in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(source.clearingAccounts.contains(provider["account"] as? String ?? ""))
            .help(label)
            .accessibilityLabel("ChatGPT usage")
            .accessibilityValue(label)
            .onHover { hovering = $0 }
        }
        .popover(isPresented: $presented, arrowEdge: .top) { details }
    }

    private func indicator(_ sample: WebAllowance?, now: Date, compact: Bool) -> some View {
        let limit = sample?.limiting
        let warning = paused || (limit?.remaining ?? 100) < 10
        let secondary = scheme == .dark ? Color(red: 0.65, green: 0.71, blue: 0.77) : Color.secondary
        let tint = warning ? Color.orange : secondary
        return HStack(spacing: 6) {
            if source.expired && !paused {
                Image(systemName: "arrow.clockwise").foregroundStyle(secondary)
            } else {
                ZStack {
                    Circle().stroke(tint.opacity(limit == nil ? 0.56 : 0.26), lineWidth: 1.8)
                    if let limit, limit.remaining > 0 {
                        Circle().trim(from: 0, to: limit.remaining / 100)
                            .stroke(tint, style: StrokeStyle(lineWidth: 1.8, lineCap: .round))
                            .rotationEffect(.degrees(-90))
                    }
                    if paused || limit?.remaining == 0 { Circle().fill(.orange).frame(width: 4, height: 4) }
                }
                .frame(width: 10, height: 10)
            }
            if let limit {
                Text(limit.percent).fontWeight(.medium)
                if !compact, let reset = sample?.resets[limit.period],
                   let remaining = UsageReset.countdown(until: reset, now: now) {
                    HStack(spacing: 4) {
                        Image(systemName: "clock.arrow.circlepath").font(.system(size: 10))
                        Text(remaining)
                    }
                    .foregroundStyle(secondary)
                }
            } else if connected {
                Text(paused ? "Paused" : "Limits").foregroundStyle(tint)
            }
        }
        .font(.system(size: 12, design: .monospaced))
        .padding(.horizontal, 8)
        .fixedSize()
    }

    var details: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Usage limits").font(.headline)
            if paused { SettingsWarning(message: "Helix requests are paused.") }
            #if HELIX_UI_TESTING
            Label("Isolated test usage", systemImage: "testtube.2").foregroundStyle(.secondary)
            if let reading { UsageBars(reading: reading) }
            #else
            if let reading {
                UsageBars(reading: reading)
                Text("From the separate ChatGPT web sign-in. Check the account and workspace on the page.")
                    .font(.callout).foregroundStyle(.secondary)
            } else if connected {
                if source.expired {
                    Text("The last reading expired. Refresh Usage to see the current balance and reset time.")
                        .foregroundStyle(.secondary)
                } else if source.busy {
                    ProgressView("Checking usage…").controlSize(.small)
                } else if let message = source.message {
                    SettingsWarning(message: message)
                } else {
                    Text("Open Usage and sign in to the same account. The indicator shows the lowest remaining allowance visible on that page.")
                        .foregroundStyle(.secondary)
                }
            } else {
                Text("Connect ChatGPT in Settings to view your limits here.").foregroundStyle(.secondary)
            }
            HStack {
                if connected {
                    Button(source.expired ? "Refresh Usage" : paused ? "Manage usage" : "Open Usage") {
                        presented = false
                        source.show(transport: transport, provider: provider)
                    }
                    .buttonStyle(.borderedProminent)
                }
                Button("Open in Browser") { NSWorkspace.shared.open(UsageSource.page) }
                    .buttonStyle(.link)
            }
            #endif
        }
        .padding(16).frame(width: 310, alignment: .leading)
    }
}

private struct UsageBars: View {
    let reading: WebAllowance

    var body: some View {
        ForEach(reading.limits) { limit in
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text(limit.period.label)
                    Spacer()
                    Text("\(limit.percent) left").fontWeight(.medium).monospacedDigit()
                }
                ProgressView(value: limit.remaining, total: 100)
                    .tint(limit.remaining < 10 ? .orange : .accentColor)
                    .accessibilityLabel(limit.period.label)
                    .accessibilityValue("\(limit.percent) remaining")
                if let date = reading.resets[limit.period] {
                    TimelineView(.everyMinute) { tick in
                        if let countdown = UsageReset.countdown(until: date, now: tick.date) {
                            let stamp = date.formatted(date: .abbreviated, time: .shortened)
                            Text("Resets in \(countdown) · \(stamp)")
                                .foregroundStyle(.secondary).font(.callout).monospacedDigit()
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                } else if let reset = limit.reset {
                    Text("Resets \(reset)").foregroundStyle(.secondary).font(.callout)
                }
            }
        }
        Text("Checked \(reading.observed, style: .time)").foregroundStyle(.secondary).font(.caption)
    }
}

private struct UsageWebView: NSViewRepresentable {
    let web: WKWebView
    func makeNSView(context: Context) -> WKWebView { web }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

@MainActor
private struct UsageDetail: View {
    @ObservedObject var source: HelixUsageWindow
    let web: WKWebView
    @State private var clearing = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Label(source.origin.isEmpty ? "ChatGPT Usage" : source.origin, systemImage: "globe")
                    .fontWeight(.medium)
                if source.busy { ProgressView().controlSize(.small) }
                Spacer()
                Toggle("Refresh every minute", isOn: $source.automatic)
                    .toggleStyle(.checkbox)
                    .help("Only while the Usage page is visible.")
                    .onChange(of: source.automatic) { source.autoRefresh(source.automatic) }
                if source.busy {
                    Button("Stop") { source.cancel() }.frame(minWidth: 106)
                } else {
                    TimelineView(.periodic(from: .now, by: 1)) { tick in
                        let wait = max(0, source.retryAt.timeIntervalSince(tick.date).rounded(.up))
                        Button(wait > 3600 ? "Try later" : wait > 0 ? "Refresh in \(Int(wait))s" : "Refresh") { source.refresh() }
                            .disabled(wait > 0)
                            .frame(minWidth: 106)
                    }
                }
                Button("Open in Browser") { NSWorkspace.shared.open(UsageSource.page) }
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
            Divider()
            HStack(spacing: 0) {
                UsageWebView(web: web).frame(maxWidth: .infinity, maxHeight: .infinity)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Web limits").font(.headline)
                        Text("Sign in separately and check the account and workspace. Helix reads only the limits visible on the Usage page.")
                            .font(.callout).foregroundStyle(.secondary)
                        if let reading = source.reading { UsageBars(reading: reading) }
                        if let message = source.message { SettingsWarning(message: message) }
                        if UsageSource.route(web.url) == .usage && source.documentDate != nil && !source.busy {
                            Button("Read visible limits") { source.readVisibleCards(web) }
                        }
                        Divider()
                        Text("Helix account").font(.headline)
                        if let profile = source.profile {
                            Text(profile.label ?? "ChatGPT").textSelection(.enabled)
                            if profile.usage_limited {
                                SettingsWarning(message: "Helix requests are paused. Review the limit, then resume in ChatGPT settings in Helix.")
                            }
                            ReportedUsage(summary: profile.usage)
                        }
                        Divider()
                        Button("Clear web sign-in…") { clearing = true }
                            .confirmationDialog("Clear the Usage web sign-in?", isPresented: $clearing) {
                                Button("Clear sign-in", role: .destructive) { source.clearCurrentWebSession() }
                            } message: {
                                Text("The Usage window will close. Your Helix account and browser stay connected.")
                            }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(18)
                }
                .frame(width: 258)
            }
        }
    }
}
