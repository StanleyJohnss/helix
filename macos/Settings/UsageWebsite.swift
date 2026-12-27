import AppKit
import Combine
import SwiftUI
import WebKit

/// This web session belongs to the interface. It has no connection to the
/// agent browser, the service's OAuth credentials or request admission.
@MainActor
final class UsageWebsite: NSObject, ObservableObject, NSWindowDelegate, WKNavigationDelegate {
    static let shared = UsageWebsite()
    private static let url = URL(string: "https://chatgpt.com/settings/usage")!
    @Published private(set) var report: UsageSource?
    @Published private(set) var checking = false
    @Published private(set) var message: String?
    @Published private(set) var account: String?
    @Published private(set) var linked = false
    @Published fileprivate var host = ""
    @Published fileprivate var preview: UsageSource?
    private var window: NSWindow?
    private var web: WKWebView?
    private var observation: AnyCancellable?
    private var scan: Task<Void, Never>?
    private var timeout: Task<Void, Never>?
    private var lastAttempt = Date.distantPast
    private var retryAfter = Date.distantPast

    private func key(_ id: String) -> String { "UsageWebsite." + id }

    private func storeID(_ id: String) -> UUID? {
        UserDefaults.standard.string(forKey: key(id)).flatMap(UUID.init(uuidString:))
    }

    func select(_ id: String?) {
        #if !HELIX_UI_TESTING
        guard account != id else { return }
        window?.close()
        detach()
        report = nil
        message = nil
        account = id
        linked = id.flatMap(storeID) != nil
        lastAttempt = .distantPast
        retryAfter = .distantPast
        #endif
    }

    func disconnect(_ id: String) {
        #if !HELIX_UI_TESTING
        let identifier = storeID(id)
        UserDefaults.standard.removeObject(forKey: key(id))
        if account == id {
            window?.close()
            detach()
            linked = false
            report = nil
            message = nil
        }
        if let identifier { clear(identifier) }
        #endif
    }

    private func clear(_ identifier: UUID) {
        Task {
            let store = WKWebsiteDataStore(forIdentifier: identifier)
            await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
        }
    }

    /// Start a fresh isolated session for a new connection. A cancelled
    /// sign-in never changes a previously confirmed account or its cookies.
    func show(_ id: String, name: String) {
        #if !HELIX_UI_TESTING
        guard !id.isEmpty else { return }
        select(id)
        if let window {
            window.makeKeyAndOrderFront(nil)
            return
        }
        detach()
        let page = makePage(UUID())
        let panel = NSWindow(contentRect: page.frame, styleMask: [.titled, .closable, .resizable],
                             backing: .buffered, defer: false)
        panel.title = "Connect ChatGPT Usage · " + name
        panel.minSize = .init(width: 760, height: 550)
        panel.isReleasedWhenClosed = false
        panel.delegate = self
        let view = NSHostingView(rootView: UsageLogin(source: self, page: page))
        view.sizingOptions = []
        panel.contentView = view
        window = panel
        panel.center()
        panel.makeKeyAndOrderFront(nil)
        load()
        #endif
    }

    fileprivate func confirm() {
        guard let account, let page = web, window != nil, !page.isLoading, UsagePage.isUsage(page.url),
              let preview, preview.account == account, !preview.current(at: .now).isEmpty,
              let identifier = page.configuration.websiteDataStore.identifier else { return }
        let old = storeID(account)
        UserDefaults.standard.set(identifier.uuidString, forKey: key(account))
        linked = true
        report = preview
        lastAttempt = .now
        message = nil
        window?.close()
        if let old, old != identifier { clear(old) }
    }

    func windowWillClose(_ notification: Notification) {
        guard let closing = notification.object as? NSWindow, closing === window else { return }
        let temporary = web?.configuration.websiteDataStore.identifier
        window?.contentView = nil
        window = nil
        detach()
        if let temporary, temporary != account.flatMap(storeID) { clear(temporary) }
        message = nil
    }

    func refresh(_ id: String, maxAge: TimeInterval) {
        #if !HELIX_UI_TESTING
        guard id == account, linked, window == nil, !checking, let identifier = storeID(id),
              Date.now >= retryAfter, Date.now.timeIntervalSince(lastAttempt) >= 10 else { return }
        if let report, !report.current(at: .now).isEmpty, Date.now.timeIntervalSince(report.observedAt) < maxAge { return }
        lastAttempt = .now
        _ = makePage(identifier)
        load()
        #endif
    }

    private func makePage(_ identifier: UUID) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = WKWebsiteDataStore(forIdentifier: identifier)
        let page = WKWebView(frame: NSRect(x: 0, y: 0, width: 1050, height: 760), configuration: config)
        web = page
        page.navigationDelegate = self
        observation = page.publisher(for: \.url).sink { [weak self, weak page] url in
            guard let self, let page, self.web === page else { return }
            self.host = url?.host ?? ""
            self.preview = nil
            self.scan?.cancel()
            if !page.isLoading && UsagePage.isUsage(url) { self.read(page) }
        }
        return page
    }

    private func detach() {
        scan?.cancel()
        timeout?.cancel()
        observation = nil
        web?.navigationDelegate = nil
        web?.stopLoading()
        web = nil
        preview = nil
        checking = false
    }

    fileprivate func load() {
        guard let web else { return }
        guard Date.now >= retryAfter else {
            message = "Try again after " + retryAfter.formatted(date: .omitted, time: .standard) + "."
            return
        }
        scan?.cancel()
        checking = true
        preview = nil
        message = nil
        timeout?.cancel()
        timeout = Task { [weak self, weak web] in
            do { try await Task.sleep(for: .seconds(30)) } catch { return }
            if let self, self.web === web { self.fail("ChatGPT Usage took too long to load.") }
        }
        web.load(URLRequest(url: Self.url, cachePolicy: .reloadIgnoringLocalCacheData))
    }

    private func fail(_ text: String) {
        message = text
        timeout?.cancel()
        checking = false
        if window == nil { detach() }
    }

    func webView(_ page: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        guard page === web else { return }
        scan?.cancel()
        preview = nil
        checking = true
        message = nil
    }

    func webView(_ page: WKWebView, didFinish navigation: WKNavigation!) {
        guard page === web else { return }
        if UsagePage.isUsage(page.url) { read(page) }
        else if window == nil {
            report = nil
            fail("Sign in again to refresh ChatGPT Usage.")
        } else { fail("Sign in to ChatGPT, then open Usage.") }
    }

    private func read(_ page: WKWebView) {
        guard let account else { return }
        scan?.cancel()
        let date = Date.now
        scan = Task { [weak self, weak page] in
            // The settings dialog hydrates after the main document finishes.
            for delay in [0, 250, 500, 1000, 2000, 4000, 6000] {
                do { try await Task.sleep(for: .milliseconds(delay)) } catch { return }
                guard let self, let page, page === self.web else { return }
                if page.isLoading { continue }
                let windows = try? await UsagePage.read(page, observedAt: date)
                guard !Task.isCancelled, page === self.web, self.account == account else { return }
                guard let windows, !windows.isEmpty else { continue }
                let reading = UsageSource(account: account, observedAt: date, windows: windows)
                self.timeout?.cancel()
                self.message = nil
                self.checking = false
                if self.window == nil {
                    self.report = reading
                    self.detach()
                } else {
                    self.preview = reading
                }
                return
            }
            self?.fail("No limits found. Check your sign-in and open Usage again.")
        }
    }

    func webView(_ page: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        guard page === web else { decisionHandler(.cancel); return }
        if response.isForMainFrame, let http = response.response as? HTTPURLResponse,
           http.statusCode == 429 || http.statusCode >= 500 {
            let seconds = http.value(forHTTPHeaderField: "Retry-After").flatMap(Double.init) ?? 60
            retryAfter = Date.now + max(60, seconds)
            decisionHandler(.cancel)
            fail("ChatGPT Usage is temporarily unavailable. Try again later.")
        } else { decisionHandler(.allow) }
    }

    func webView(_ page: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        if page === web, (error as NSError).code != NSURLErrorCancelled {
            fail("Couldn’t load ChatGPT Usage.")
        }
    }

    func webView(_ page: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        webView(page, didFail: navigation, withError: error)
    }

    func webViewWebContentProcessDidTerminate(_ page: WKWebView) {
        if page === web { fail("ChatGPT Usage stopped responding.") }
    }
}

private struct UsagePageView: NSViewRepresentable {
    let page: WKWebView
    func makeNSView(context: Context) -> WKWebView { page }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

private struct UsageLogin: View {
    @ObservedObject var source: UsageWebsite
    let page: WKWebView

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    Text(source.host).font(.headline)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("helix.usage.login.host")
                    if let preview = source.preview {
                        Text(preview.windows.map { $0.label + " · " + $0.percent + " left" }.joined(separator: "  "))
                            .accessibilityIdentifier("helix.usage.login.preview")
                    } else {
                        Text(source.message ?? "Checking limits…").foregroundStyle(.secondary)
                            .accessibilityIdentifier("helix.usage.login.status")
                    }
                    Text("Check that the account and workspace match Helix. Helix can’t verify them.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Open Usage", action: source.load).buttonStyle(.helixSoft)
                    .accessibilityIdentifier("helix.usage.login.open")
                    .accessibilityHint("Loads the ChatGPT Usage page in this window.")
                Button("Use these limits", action: source.confirm)
                    .buttonStyle(.helixPrimary).disabled(source.preview == nil)
                    .accessibilityIdentifier("helix.usage.login.confirm")
                    .accessibilityHint("Connects these limits to the selected Helix account.")
            }
            .padding()
            Divider().accessibilityHidden(true)
            UsagePageView(page: page)
        }
        .background(Color.helixSurface)
    }
}

@MainActor
struct HelixUsageConnection: View {
    let account: String
    let name: String
    @ObservedObject private var source = UsageWebsite.shared
    @State private var wantsSignIn = false

    var body: some View {
        let enabled = source.account == account && source.linked
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Toggle("Show limits from ChatGPT Usage", isOn: Binding(get: { enabled || wantsSignIn }, set: { on in
                    wantsSignIn = on
                    if !on && enabled { source.disconnect(account) }
                })).toggleStyle(.checkbox)
                .accessibilityIdentifier("helix.settings.usage.link")
                .accessibilityHint(enabled ? "Turning this off clears the separate Usage sign-in."
                                    : wantsSignIn ? "Hides the sign-in option."
                                    : "Shows the option to sign in to ChatGPT Usage.")
                Spacer()
                if enabled || wantsSignIn {
                    Button(enabled ? "Reconnect…" : "Sign in…") {
                        source.show(account, name: name)
                    }.buttonStyle(.link)
                    .accessibilityIdentifier("helix.settings.usage.signIn")
                    .accessibilityHint("Opens a separate window to connect ChatGPT Usage.")
                }
            }
            Group {
                if enabled {
                    Text(source.message ?? "Helix refreshes Usage automatically. Turn off to clear this web sign-in.")
                } else if wantsSignIn {
                    Text("Sign in to the same ChatGPT account and workspace, then choose Use these limits.")
                } else {
                    Text("Without a separate sign-in, your remaining limits may be unavailable.")
                }
            }
            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("helix.settings.usage.status")
        }
        .onChange(of: enabled) { wantsSignIn = false }
        .task(id: account) { source.refresh(account, maxAge: 60) }
        #if HELIX_UI_TESTING
        .disabled(true)
        #endif
    }
}
