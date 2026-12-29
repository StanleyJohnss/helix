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
        try await wait("ui.questionLabel.textContent === 'Question · North Star'")
        // Reply HTML and unknown URL schemes must not become interactive DOM.
        try await wait("ui.messages.textContent.includes('<button>') && !ui.messages.querySelector('button,a')")
        try await wait("ui.messages.firstElementChild.querySelector('time').dateTime === new Date(2000).toISOString()")
        try await wait("progress({status:'running',stage:'thinking'}) === 'Thinking'")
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
        // An edit outside the loaded page must not move its first ID or
        // make Load Earlier skip the messages between two pages.
        try await perform("ui.earlier.click()")
        try await wait("server.before === 10 && ui.messages.textContent.includes('Previously unseen') && !ui.earlier.disabled")
        try await wait("ui.messages.textContent.split('Original prompt').length === 2")
        try await perform("ui.decisionBody.querySelector('.primary').click()")
        try await wait("server.actions.length === 1 && !ui.decision.disabled")
        try await wait("""
            server.actions[0].cmd === 'answer' && server.actions[0].args.thread === 't' &&
            server.actions[0].args.run === 'agent' && server.actions[0].args.question === 'q' &&
            server.actions[0].args.answers.when === 'Ещё рано'
            """)
        // Following a long run keeps a page and its opening prompt. A
        // collapsed activity allocates paragraphs only when opened.
        try await perform("""
            scrollToEnd();
            mergeHistory({events_after:11,page_events:4,runs:snapshot.runs,
              events:Array.from({length:12},(_,n)=>({id:12+n,run:'r',kind:'tool',text:'Step '+n})).concat([
                {id:24,run:'agent',kind:'tool',text:'Review'},
                {id:25,run:'child-0',kind:'tool',text:'Check'},
                {id:26,run:'r',kind:'job',text:'Agent finished',data:{child:'agent',status:'completed'}}
              ])});
            renderEvents()
            """)
        try await wait("page.length === 4 && earlier && ui.messages.textContent.includes('Original prompt')")
        try await wait("ui.messages.querySelector('details') && !ui.messages.querySelector('details p')")
        try await perform("ui.messages.querySelector('details').open = true")
        try await wait("ui.messages.querySelectorAll('details p').length === 4")
        try await wait("""
            ui.messages.textContent.includes('North Star · Review') &&
            ui.messages.textContent.includes('Origami · Check') &&
            ui.messages.textContent.includes('North Star · Finished')
            """)
        // A removed worktree cannot send a pending edit to the main copy.
        try await perform("""
            snapshot.questions = [];
            root().status = 'completed';
            thread().project = 'b';
            thread().worktree = {id:'tree',branch:'feature'};
            render();
            ui.message.value = 'Fix the build';
            ui.message.dispatchEvent(new Event('input'));
            thread().worktree = null;
            render()
            """)
        try await wait("ui.send.disabled && !ui.retarget.hidden && ui.targetNote.textContent.includes('feature')")
        // A completed legacy chat needs an explicit new effort before sending.
        try await perform("""
            ui.message.value = ''; ui.message.dispatchEvent(new Event('input'));
            root().mode = 'persistent';
            ui.message.value = 'Continue'; ui.message.dispatchEvent(new Event('input'))
            """)
        guard try await web.evaluateJavaScript("ui.send.disabled && !ui.retarget.hidden && ui.retarget.textContent.includes('default effort')") as? Bool == true else {
            print("A legacy chat reused its previous mode or changed effort without a choice.")
            exit(1)
        }
        try await perform("ui.retarget.click()")
        try await wait("!ui.send.disabled && ui.message.value === 'Continue' && drafts.get(draftId()).mode === 'local'")
        // A switched profile must not silently inherit a draft that was
        // meant for the previous ChatGPT account, model and project.
        try await perform("navigate({view:'new'})")
        try await wait("!ui.newPage.hidden && online && !reading")
        try await perform("""
            ui.message.value = 'План для команды';
            ui.message.dispatchEvent(new Event('input'));
            server.account = 'other';
            server.revision++;
            refresh()
            """)
        try await wait("snapshot.provider.account === 'other' && !reading")
        guard try await web.evaluateJavaScript("ui.send.disabled && ui.message.value === 'План для команды'") as? Bool == true else {
            print("A changed account inherited the existing draft.")
            exit(1)
        }
        try await wait("!ui.retarget.hidden && ui.targetNote.textContent.includes('original')")
        // A standalone draft survives a different project filter. A fresh
        // composer, in contrast, starts in the selected project.
        try await perform("navigate({view:'list'}); ui.projectFilter.value='b'; ui.newButton.click()")
        try await wait("ui.project.value === '' && ui.message.value === 'План для команды' && ui.send.disabled")
        try await perform("ui.retarget.click()")
        try await wait("!ui.send.disabled && ui.newModel.textContent.includes('other')")
        try await perform("""
            ui.message.value = ''; ui.message.dispatchEvent(new Event('input'));
            navigate({view:'list'}); ui.projectFilter.value='b'; ui.newButton.click()
            """)
        try await wait("ui.project.value === 'b' && !ui.message.value")
        // A revoked browser drops its rendered transcript and open decision.
        try await perform("server.revoked = true; refresh()")
        try await wait("!ui.pairPage.hidden && !ui.messages.childElementCount && !ui.decisionBody.childElementCount")
        print("Remote reply rendering, pending answers across updates and device revocation passed.")
    }

    private static let service = #"""
    Object.defineProperty(document, 'hidden', {value: false});
    window.EventSource = class { close() {} };
    window.server = {actions: [], revision: 1, revoked: false, account: 'original'};
    window.fetch = async (path, request) => {
      const reply = (data, status = 200) => new Response(JSON.stringify(data), {status});
      if (server.revoked) return reply({}, 401);
      if (path === '/api/action') {
        server.actions.push(JSON.parse(request.body));
        throw new TypeError('Lost reply');
      }
      const query = new URL(path, location.href).searchParams;
      const selected = query.get('thread');
      const prompt = {id:2,run:'r',kind:'user',text:'Original prompt',at:6,data:{sent_at:2}};
      if (path.startsWith('/api/history?')) {
        server.before = Number(query.get('before'));
        return reply({thread:selected,has_earlier:false,events:[
          prompt,{id:4,at:5,run:'r',kind:'assistant',text:'Previously unseen'}]});
      }
      if (query.get('cursor') === String(server.revision)) return reply({unchanged:true, cursor:server.revision});
      const delta = query.get('lists_after') === '1' && query.get('run_deltas') === 'true';
      return reply({
        provider: {account:server.account, label:server.account, model:'fixture-model', connected:true},
        cursor: server.revision, thread: selected, projects: [{id:'b',name:'Project B'}], threads: [{id:'t', updated:1, title:'Test'}],
        runs: [{id:'r', thread:'t', status:'waiting'},
          {id:'agent', thread:'t', parent:'r',status:'running',name:'North Star'},
          {id:'child-0', thread:'t', parent:'r',status:'completed'}],
        ...(delta ? {lists_after:1, runs_after:1, events_after:10, threads:[], runs:[]} : {}),
        has_earlier: true, kept: [prompt],
        events: delta ? [{id:1,at:1,run:'r',kind:'tool',text:'Older edit'},
          {id:10,at:10,run:'r',kind:'assistant',text:'Updated'},
          {id:11,at:11,run:'r',kind:'tool',text:'Later'}] :
          [{id:10, at:10, run:'r', kind:'assistant', text:'<button>Allow</button> [open](file:///test)'}],
        questions: [{id:'q', run:'agent', thread:'t', status:'open', items:[
          {id:'when', title:'Release?', options:['Today', 'Later'], recommended:'Today'}]}]
      });
    };
    """#
}
