import SwiftUI
import WebKit

/// One live page per revision. Moving the view into a sheet preserves even
/// unsaved form edits, canvas state, timers and JavaScript closures.
@MainActor
final class ArtifactBrowser: NSObject, ObservableObject, WKNavigationDelegate, WKUIDelegate {
    let web: WKWebView
    private let document: Artifact
    private let controller: WKUserContentController
    private var timeout: Task<Void, Never>?
    private weak var inline: ArtifactMount?
    private weak var expanded: ArtifactMount?
    private(set) var showingExpanded = false
    private(set) var interacted = false
    var onState: ((Artifact.State) -> Void)?
    @Published private(set) var height: CGFloat = 240
    @Published private(set) var loading = true
    @Published private(set) var issue: String?

    init?(document: Artifact, state: Artifact.State) {
        guard case .html(let page) = document.content else { return nil }
        self.document = document
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.preferences.tabFocusesLinks = true
        Self.disableWebRTC(config)
        let messages = PreviewMessages()
        controller = config.userContentController
        controller.add(messages, contentWorld: .defaultClient, name: "preview")
        controller.addUserScript(WKUserScript(source: Self.observe, injectionTime: .atDocumentStart,
                                               forMainFrameOnly: false, in: .defaultClient))
        web = WKWebView(frame: CGRect(x: 0, y: 0, width: 640, height: 240), configuration: config)
        super.init()
        web.navigationDelegate = self
        web.uiDelegate = self
        web.autoresizingMask = [.width, .height]
        messages.browser = self
        let source = page.document(title: document.title, state: state)
        Task { [weak self] in
            do {
                guard let self else { return }
                try await Self.isolate(self.web.configuration)
                self.web.loadHTMLString(source, baseURL: nil)
            } catch { self?.fail("The preview could not be isolated from the network.") }
        }
        timeout = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(12)) } catch { return }
            if self?.loading == true { self?.fail("The preview is taking too long to open.") }
        }
    }

    // WebKit keeps the controller alive through its message handler.
    deinit {
        let controller = controller
        DispatchQueue.main.async { controller.removeAllScriptMessageHandlers() }
    }

    /// The page's content policy covers neither WebRTC nor the connections and
    /// name lookups of link hints, and a page opens without a click. Call
    /// before loading. Without isolation the page must not load.
    private static var cachedRules: WKContentRuleList?

    private static func isolate(_ config: WKWebViewConfiguration) async throws {
        if let cachedRules {
            config.userContentController.add(cachedRules)
            return
        }
        let rules = #"""
        [{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
         {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
         {"trigger":{"url-filter":"^blob:"},"action":{"type":"ignore-previous-rules"}},
         {"trigger":{"url-filter":"^about:"},"action":{"type":"ignore-previous-rules"}}]
        """#
        guard let list = try await WKContentRuleListStore.default()
            .compileContentRuleList(forIdentifier: "helix-artifact-offline", encodedContentRuleList: rules)
        else { throw CocoaError(.featureUnsupported) }
        cachedRules = list
        config.userContentController.add(list)
    }

    /// WebKit has no public switch for WebRTC alone. Lockdown mode also turns
    /// it off, with slower scripts, if this one disappears.
    private static func disableWebRTC(_ config: WKWebViewConfiguration) {
        if config.preferences.responds(to: NSSelectorFromString("_setPeerConnectionEnabled:")) {
            config.preferences.setValue(false, forKey: "peerConnectionEnabled")
        } else {
            config.defaultWebpagePreferences.isLockdownModeEnabled = true
        }
    }

    fileprivate func attach(_ mount: ArtifactMount, large: Bool) {
        if large { expanded = mount } else { inline = mount }
        place()
    }

    fileprivate func detach(_ mount: ArtifactMount) {
        if mount === inline { inline = nil }
        if mount === expanded { expanded = nil }
        place()
    }

    // A dismissed SwiftUI sheet can retain its view hierarchy until later.
    func showExpanded(_ showing: Bool) {
        showingExpanded = showing
        place()
    }

    private func place() {
        let target = showingExpanded ? expanded ?? inline : inline
        guard web.superview !== target else { return }
        // WebKit may suspend layout between windows and leave the returning
        // card blank. Keep it awake until the next layout or final detachment.
        web.configuration.preferences.inactiveSchedulingPolicy = target == nil ? .suspend : .none
        web.removeFromSuperview()
        guard let target else { return }
        web.frame = target.bounds
        target.addSubview(web)
    }

    private func fail(_ reason: String) {
        timeout?.cancel()
        loading = false
        issue = reason
    }

    fileprivate func receive(_ message: WKScriptMessage) {
        // The current web view identifies this exact revision. A replaced
        // page cannot update the next one or supply a different artifact ID.
        guard message.webView === web, !message.frameInfo.isMainFrame,
              let body = message.body as? [String: Any] else { return }
        switch body["kind"] as? String {
        case "interaction": interacted = true
        case "size":
            let preferences = web.configuration.preferences
            if preferences.inactiveSchedulingPolicy == .none { preferences.inactiveSchedulingPolicy = .suspend }
            if loading {
                timeout?.cancel()
                loading = false
            }
            guard !showingExpanded, let points = body["height"] as? Double,
                  points.isFinite, points > 0 else { return }
            let screen = inline?.window?.screen ?? NSScreen.main
            let limit = (screen?.visibleFrame.height ?? 960) * 0.75
            let next = min(limit, max(48, ceil(points)))
            if height != next { height = next }
        case "state":
            guard let text = body["json"] as? String, text.utf8.count <= Artifact.Page.stateLimit,
                  let raw = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
                  let state = try? document.restore(raw) else {
                issue = "Helix couldn’t save the current selection."
                return
            }
            onState?(state)
        case "error":
            fail("A script in the preview reported an error.")
        default:
            break
        }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url?.absoluteString.split(separator: "#").first
        let internalPage = url == "about:blank" || url == "about:srcdoc"
        decisionHandler(internalPage && action.targetFrame != nil && !action.shouldPerformDownload ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo,
                 completionHandler: @escaping @MainActor @Sendable ([URL]?) -> Void) {
        completionHandler(nil)
    }

    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void) {
        decisionHandler(.deny)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        fail("The preview closed unexpectedly.")
    }

    /// The page has no WebKit handlers in its own world. Only typed view
    /// updates from the direct sandboxed frame can reach this observer.
    private static let observe = #"""
    (() => {
      if (window === top || parent !== top || location.href !== 'about:srcdoc') return;
      const post = message => window.webkit.messageHandlers.preview.postMessage(message);
      // Canvas and script state may not have a serialized equivalent.
      for (const name of ['pointerdown', 'input', 'keydown']) {
        addEventListener(name, () => post({kind:'interaction'}), {capture:true, once:true});
      }
      addEventListener('message', event => {
        if (event.source !== window || event.origin !== 'null' || event.data?.type !== 'helix-artifact-state') return;
        const json = event.data.state;
        if (typeof json === 'string' && json.length <= \#(Artifact.Page.stateLimit)) post({kind:'state', json});
      });
      addEventListener('error', event => { if (event.message) post({kind:'error'}) }, {once:true});
      addEventListener('DOMContentLoaded', () => {
        const measure = () => {
          const body = document.body;
          if (!body) return;
          const box = body.getBoundingClientRect();
          const margin = parseFloat(getComputedStyle(body).marginBottom) || 0;
          const height = Math.max(box.height + Math.max(0, box.top) + margin, body.scrollHeight);
          post({kind:'size', height});
        };
        new ResizeObserver(measure).observe(document.body);
        addEventListener('resize', measure);
        measure();
      }, {once:true});
    })();
    """#
}

/// Security: this is the only script message handler for web content. It never
/// reaches the service transport, and `receive` accepts only the fixed kinds
/// size, interaction, state and error. Web content can never send approval commands.
@MainActor
private final class PreviewMessages: NSObject, WKScriptMessageHandler {
    weak var browser: ArtifactBrowser?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        browser?.receive(message)
    }
}

private final class ArtifactMount: NSView {
    var browser: ArtifactBrowser?
}

private struct ArtifactHost: NSViewRepresentable {
    let browser: ArtifactBrowser
    let large: Bool
    @Environment(\.colorScheme) private var scheme

    func makeNSView(context: Context) -> ArtifactMount { ArtifactMount() }

    func updateNSView(_ mount: ArtifactMount, context: Context) {
        if mount.browser !== browser {
            mount.browser?.detach(mount)
            mount.browser = browser
            browser.attach(mount, large: large)
        }
        let name: NSAppearance.Name = scheme == .dark ? .darkAqua : .aqua
        if browser.web.appearance?.name != name { browser.web.appearance = NSAppearance(named: name) }
    }

    static func dismantleNSView(_ mount: ArtifactMount, coordinator: ()) {
        mount.browser?.detach(mount)
    }
}

struct ArtifactWebPreview: View {
    @ObservedObject var browser: ArtifactBrowser
    let large: Bool
    let retry: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 8) {
            if let issue = browser.issue {
                HStack {
                    Label(issue, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.secondary).font(.callout)
                    Spacer()
                    Button("Reload", action: retry)
                }
            }
            ArtifactHost(browser: browser, large: large)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .frame(height: large ? nil : browser.height)
                .clipShape(HelixShape(9))
                .overlay { if browser.loading { ProgressView().controlSize(.small) } }
                .animation(reduceMotion ? nil : .easeInOut(duration: 0.18), value: browser.height)
        }
    }
}
