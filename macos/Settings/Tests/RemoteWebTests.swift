import AppKit
import WebKit

/// Exercise the shipped client against synthetic replies. No network, remote
/// listener, device credentials or user history are involved.
@main @MainActor
struct RemoteWebTests {
    static func main() async throws {
        _ = NSApplication.shared.setActivationPolicy(.prohibited)
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.userContentController.addUserScript(.init(source: service,
            injectionTime: .atDocumentStart, forMainFrameOnly: true))
        let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 320, height: 568), configuration: configuration)
        let page = try String(contentsOfFile: "../../src/remote/app.html", encoding: .utf8)
        let policy = #"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'">"#
        web.loadHTMLString(page.replacingOccurrences(of: "<head>", with: "<head>" + policy),
                           baseURL: URL(string: "http://127.0.0.1/")!)

        func wait(_ condition: String) async throws {
            let limit = ContinuousClock.now.advanced(by: .seconds(10))
            while true {
                if !web.isLoading,
                   try await web.evaluateJavaScript("Boolean(\(condition))") as? Bool == true { return }
                precondition(ContinuousClock.now < limit, "Remote check failed: \(condition)")
                try await Task.sleep(for: .milliseconds(20))
            }
        }
        func perform(_ js: String) async throws {
            _ = try await web.evaluateJavaScript(js + "; void 0")
        }

        try await wait("document.querySelector('#chats button')")
        try await perform("ui.chats.firstChild.click()")
        try await wait("ui.decisionBody.querySelector('textarea')")
        // Reply HTML and unknown URL schemes must not become interactive DOM.
        try await wait("ui.messages.textContent.includes('<button>') && !ui.messages.querySelector('button,a')")
        // A recommendation is not consent. An in-place update keeps typed
        // answers and the owner of an unanswered request.
        try await wait("ui.decisionBody.querySelector('.primary').disabled")
        try await perform("""
            const draft = ui.decisionBody.querySelector('textarea');
            draft.value = 'Ещё рано';
            draft.dispatchEvent(new Event('input'));
            server.revision++;
            refresh()
            """)
        try await wait("ui.messages.textContent.includes('Updated') && draft === ui.decisionBody.querySelector('textarea')")
        try await perform("ui.decisionBody.querySelector('.primary').click()")
        try await wait("server.actions.length === 1 && !ui.decision.disabled")
        try await wait("""
            server.actions[0].cmd === 'answer' && server.actions[0].args.thread === 't' &&
            server.actions[0].args.run === 'agent' && server.actions[0].args.question === 'q' &&
            server.actions[0].args.answers.when === 'Ещё рано'
            """)
        // A revoked browser drops its rendered transcript and open decision.
        try await perform("server.revoked = true; refresh()")
        try await wait("!ui.pairPage.hidden && !ui.messages.childElementCount && !ui.decisionBody.childElementCount")
        print("Remote reply rendering, pending answers across updates and device revocation passed.")
    }

    private static let service = #"""
    Object.defineProperty(document, 'hidden', {value: false});
    window.EventSource = class { close() {} };
    window.server = {actions: [], revision: 1, revoked: false};
    window.fetch = async (path, request) => {
      const reply = (data, status = 200) => new Response(JSON.stringify(data), {status});
      if (server.revoked) return reply({}, 401);
      if (path === '/api/action') {
        server.actions.push(JSON.parse(request.body));
        throw new TypeError('Lost reply');
      }
      const query = new URL(path, location.href).searchParams;
      const selected = query.get('thread');
      if (query.get('cursor') === String(server.revision)) return reply({unchanged:true, cursor:server.revision});
      const delta = query.get('lists_after') === '1' && query.get('run_deltas') === 'true';
      return reply({
        cursor: server.revision, thread: selected, projects: [], threads: [{id:'t', updated:1, title:'Test'}],
        runs: [{id:'r', thread:'t', status:'waiting'}, {id:'agent', thread:'t', parent:'r'}],
        ...(delta ? {lists_after:1, runs_after:1, events_after:10, threads:[], runs:[]} : {}),
        events: [{id:10, at:1, run:'r', kind:'assistant', text: delta ?
          'Updated' : '<button>Allow</button> [open](file:///test)'}],
        questions: [{id:'q', run:'agent', thread:'t', status:'open', items:[
          {id:'when', title:'Release?', options:['Today', 'Later'], recommended:'Today'}]}]
      });
    };
    """#
}
