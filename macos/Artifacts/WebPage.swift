import Foundation

extension Artifact.Page {
    /// Use the same opaque-origin frame in WebKit and in an exported document.
    /// The outer document includes no executable markup supplied by the model.
    func document(title: String, state: Artifact.State) -> String {
        let policy = """
        default-src 'none'; script-src 'unsafe-inline' data: blob:; style-src 'unsafe-inline' data:; \
        img-src data: blob:; font-src data: blob:; media-src data: blob:; worker-src blob:; \
        base-uri 'none'; form-action 'none'; connect-src 'none'
        """
        let sheet = css.isEmpty ? "" : """
        <link rel="stylesheet" href="data:text/css;charset=utf-8;base64,\(Data(css.utf8).base64EncodedString())">
        """
        let script = js.isEmpty ? "" : """
        <script src="data:text/javascript;charset=utf-8;base64,\(Data(js.utf8).base64EncodedString())"></script>
        """
        let child = """
        <!doctype html><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(policy); frame-src 'none'">
        <meta name="viewport" content="width=device-width,initial-scale=1">
        <style>
        :root { color-scheme:light dark; font:14px system-ui,sans-serif }
        body { margin:0; color:CanvasText }
        input,select,button,textarea { font:inherit }
        </style>
        \(sheet)
        <script>
        (() => {
          const bytes = Uint8Array.from(atob('\(state.pageJSON.base64EncodedString())'), c => c.charCodeAt(0));
          let current = JSON.parse(new TextDecoder().decode(bytes));
          window.helixArtifact = {
            get state() { return current },
            save(value, selection = '') {
              if (!value || typeof value !== 'object' || Array.isArray(value))
                throw new TypeError('Save a JSON object.');
              const encode = new TextEncoder();
              if (typeof selection !== 'string' || encode.encode(selection).length > 512)
                throw new TypeError('Use a selection label of at most 512 bytes.');
              const state = JSON.stringify({version: 1, value, selection});
              if (encode.encode(state).length > \(Self.stateLimit))
                throw new RangeError('Saved state exceeds 128 KiB.');
              current = JSON.parse(state).value;
              window.postMessage({type: 'helix-artifact-state', state}, '*');
            }
          };
        })()
        </script>
        \(html)
        \(script)
        """
        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(policy); frame-src about:">
        <meta name="viewport" content="width=device-width,initial-scale=1">
        <title>\(artifactEscaped(title))</title>
        <style>
        :root { color-scheme:light dark }
        html,body,iframe { display:block; border:0; margin:0; width:100%; height:100% }
        </style></head><body>
        <iframe sandbox="allow-scripts" referrerpolicy="no-referrer" title="\(artifactEscaped(title))"
        srcdoc="\(artifactEscaped(child))"></iframe></body></html>
        """
    }
}
