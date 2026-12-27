import WebKit

/// Each document owns its history. Notify just the open drawer, never an idle tab.
/// Popups inherit the controller, so route by the WebKit view that sent the hint.
@MainActor
final class HelixWebDiagnostics: NSObject, WKScriptMessageHandler {
    static func install(on controller: WKUserContentController) {
        controller.add(HelixWebDiagnostics(), contentWorld: .page, name: "helixDiagnostics")
        controller.addUserScript(WKUserScript(source: capture, injectionTime: .atDocumentStart,
                                              forMainFrameOnly: true, in: .page))
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let tab = message.webView?.navigationDelegate as? HelixWebTab,
              tab.devToolsVisible else { return }
        tab.diagnosticsChanged.send()
    }

    /// Keep the task, lease and other broker fields out of the page world.
    static func read(_ web: WKWebView, request: [String: Any], watch: Bool = false) async throws -> [String: Any] {
        let network = request["action"] as? String == "network"
        var options = request.filter { ["action", "limit", "clear"].contains($0.key) }
        if network {
            options["url_contains"] = request["url_contains"]
            options["status"] = request["status"]
        } else {
            options["level"] = request["level"]
        }
        if watch { options["watch"] = true }
        let script = """
        if (location.href !== address) return {error:"The page changed. Check the selected tab."};
        return window[Symbol.for("org.helix.diagnostics")](options);
        """
        let arguments: [String: Any] = ["options": options, "address": web.url?.absoluteString ?? ""]
        guard let result = try await web.callAsyncJavaScript(script, arguments: arguments,
                in: nil, contentWorld: .page) as? [String: Any] else {
            throw HelixBrowserError("Reload this page to start DevTools.")
        }
        if let error = result["error"] as? String { throw HelixBrowserError(error) }
        let key = network ? "requests" : "entries"
        guard let rows = result[key] as? [[String: Any]], JSONSerialization.isValidJSONObject(rows) else {
            throw HelixBrowserError("The page returned invalid diagnostic data.")
        }
        return ["ok": true, key: rows, "truncated": result["truncated"] as? Bool == true]
    }

    static func stopWatching(_ web: WKWebView) {
        web.evaluateJavaScript("window[Symbol.for('org.helix.diagnostics')]?.({action:'hide'})", completionHandler: nil)
    }

    /// Compile with WebKit, as in the agent's script action. Calling eval in
    /// the page fails on sites that restrict dynamic code. Check expression
    /// syntax without running the input, so a failed command is never retried.
    static func evaluate(_ input: String, at address: String, in web: WKWebView) async throws {
        var expression = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if expression.hasSuffix(";") { expression.removeLast() }
        let candidate = "async () => (\n\(expression)\n)"
        let check = "return true; const run = " + candidate
        let valid = try? await web.callAsyncJavaScript(check, arguments: [:], in: nil, contentWorld: .page)
        let body = valid as? Bool == true ? candidate : "async () => {\n\(input)\n}"
        let script = """
        if (location.href !== address) return false;
        window[Symbol.for("org.helix.diagnostics")]({action:"evaluate", expression, run: \(body)});
        return true;
        """
        let args = ["address": address, "expression": input]
        guard try await web.callAsyncJavaScript(script, arguments: args, in: nil, contentWorld: .page) as? Bool == true else {
            throw HelixBrowserError("The page changed. Check it before running JavaScript.")
        }
    }

    // Bound both the number of records and each preview. Never keep a reference
    // to a logged object, request body or completed response in the history.
    private static let capture = #"""
    (() => {
        const key = Symbol.for("org.helix.diagnostics");
        if (window[key]) return;
        const cut = (s, n = 2048) => (s.length > n ? s.slice(0, n) + "…" : s).replace(/\p{Surrogate}/gu, "�");
        let watching, pending = false, serial = 0;
        const changed = kind => {
            if (watching !== kind || pending) return;
            pending = true;
            setTimeout(() => {
                pending = false;
                if (watching) window.webkit?.messageHandlers?.helixDiagnostics?.postMessage(null);
            }, 80);
        };
        const previews = new WeakMap();
        const buffer = (kind, capacity) => {
            let rows = [], dropped = false;
            return {
                add(data) {
                    if (rows.length === capacity) {
                        previews.get(rows.shift())?.();
                        dropped = true;
                    }
                    const row = {id: ++serial, timestamp: Date.now(), ...data};
                    rows.push(row);
                    changed(kind);
                    return row;
                },
                contains(row) { return rows.includes(row); },
                read({level, status, url_contains, limit, clear, watch}) {
                    if (limit != null && (!Number.isSafeInteger(limit) || limit < 1))
                        return {error: "Use a positive integer for limit."};
                    if (clear != null && typeof clear !== "boolean")
                        return {error: "Use true or false for clear."};
                    if (watch) watching = kind;
                    const matches = rows.filter(row => (level == null || row.level === level) &&
                        (status == null || row.status === status) &&
                        (url_contains == null || row.url.includes(url_contains)));
                    const items = limit == null ? matches : matches.slice(-limit);
                    const truncated = dropped || items.length < matches.length;
                    if (clear) {
                        const removed = new Set(items);
                        rows = rows.filter(row => !removed.has(row));
                        for (const item of removed) previews.get(item)?.();
                        if (!rows.length) dropped = false;
                        changed(kind);
                    }
                    return {[kind === "console" ? "entries" : "requests"]: items, truncated};
                }
            };
        };
        const logs = buffer("console", 500), network = buffer("network", 200);
        // Avoid invoking getters or toJSON on a page's logged objects.
        function describe(value, depth = 0) {
            try {
                if (value === null || typeof value !== "object") return cut(String(value));
                if (value instanceof Error) return cut(String(value) + (value.stack ? "\n" + value.stack : ""));
                if (value instanceof Element) return "<" + value.localName + ">";
                if (depth > 1) return "…";
                const array = Array.isArray(value), parts = [];
                for (const name in value) {
                    const property = Object.getOwnPropertyDescriptor(value, name);
                    if (!property) continue;
                    if (parts.length === 12) { parts.push("…"); break; }
                    const text = "value" in property ? describe(property.value, depth + 1) : "[Getter]";
                    parts.push((array ? "" : cut(name) + ": ") + text);
                }
                return cut((array ? "[" : "{") + parts.join(", ") + (array ? "]" : "}"));
            } catch { return "[Object]"; }
        }
        function write(level, args) {
            let text = "";
            for (const value of args) {
                text += (text ? " " : "") + describe(value);
                if (text.length > 4096) break;
            }
            logs.add({level, text: cut(text, 4096)});
        }
        const levels = ["log", "info", "warn", "error"];
        for (const level of levels) {
            const original = console[level];
            console[level] = function (...args) {
                const result = original.apply(this, args);
                try { write(level, args); } catch {}
                return result;
            };
        }
        addEventListener("error", e => write("error", [e.error ?? e.message, e.filename, e.lineno]));
        addEventListener("unhandledrejection", e => write("error", ["Unhandled rejection", e.reason]));

        const headers = source => {
            const lines = [];
            let size = 0;
            for (const [name, value] of new Headers(source)) {
                lines.push(name + ": " + value);
                if ((size += name.length + value.length + 3) > 2048) break;
            }
            return cut(lines.join("\n"));
        };
        const body = value => {
            if (value == null) return "";
            if (typeof value === "string" || value instanceof URLSearchParams) return cut(String(value));
            if (value instanceof FormData) {
                let text = "";
                for (const [name, entry] of value) {
                    text += name + "=" + (typeof entry === "string" ? entry : entry.name) + "\n";
                    if (text.length > 2048) break;
                }
                return cut(text);
            }
            if (value instanceof Blob) return "[" + value.type + " · " + value.size + " bytes]";
            if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) return "[" + value.byteLength + " bytes]";
            return describe(value);
        };
        const start = (kind, method, url, request_headers, data) => {
            try { url = new URL(url, document.baseURI).href; } catch { url = String(url); }
            return network.add({kind, method: cut(String(method).toUpperCase(), 64), url: cut(url),
                request_headers: cut(request_headers), request_body: body(data)});
        };
        function finish(row, since, status, response_headers, error = "") {
            row.duration_ms = Math.round(performance.now() - since);
            row.status = status;
            row.response_headers = cut(response_headers);
            if (error || status >= 400) row.error = error || "HTTP " + status;
            changed("network");
        }
        // Tee only a short prefix. Reading clone().text() would buffer the
        // entire download and would never finish on an event stream.
        async function preview(row, message, field) {
            const type = message.headers.get("content-type") || "";
            if (!message.body || !/^(text\/|.*(?:json|xml|javascript|urlencoded))/i.test(type)) return;
            const reader = message.clone().body.getReader();
            const cancel = () => reader.cancel().catch(() => {});
            previews.get(row)?.();
            previews.set(row, cancel);
            try {
                const decoder = new TextDecoder();
                let bytes = 0, text = "";
                while (bytes < 2048) {
                    const {done, value} = await reader.read();
                    if (done) break;
                    text += decoder.decode(value.subarray(0, 2048 - bytes), {stream:true});
                    bytes += value.length;
                    row[field] = cut(text + (bytes >= 2048 ? "…" : ""));
                    changed("network");
                }
            } finally {
                if (previews.get(row) === cancel) previews.delete(row);
                cancel();
            }
        }
        const fetch = window.fetch;
        window.fetch = function (input, init) {
            const since = performance.now();
            let row;
            try {
                const request = input instanceof Request ? input : null;
                // Let the native call be the only one to run options getters.
                const option = name => init == null ? undefined : Object.getOwnPropertyDescriptor(init, name)?.value;
                const data = option("body");
                row = start("fetch", option("method") ?? request?.method ?? "GET", request?.url ?? input,
                    headers(option("headers") ?? request?.headers), data);
                if (request && data == null) preview(row, request, "request_body").catch(() => {});
            } catch {}
            const original = fetch.apply(this, arguments);
            if (!row) return original;
            return original.then(response => {
                try {
                    finish(row, since, response.status, headers(response.headers));
                    if (network.contains(row)) preview(row, response, "response_body").catch(() => {});
                } catch {}
                return response;
            }, error => {
                finish(row, since, 0, "", describe(error));
                throw error;
            });
        };
        const xhr = XMLHttpRequest.prototype, {open, setRequestHeader, send} = xhr;
        const requests = new WeakMap();
        xhr.open = function (method, url) {
            const result = open.apply(this, arguments);
            requests.get(this)?.end?.("abort");
            requests.set(this, {method, url, headers: ""});
            return result;
        };
        xhr.setRequestHeader = function (name, value) {
            const result = setRequestHeader.apply(this, arguments);
            const request = requests.get(this);
            if (request) request.headers = cut(request.headers + name + ": " + value + "\n");
            return result;
        };
        xhr.send = function (data) {
            const request = requests.get(this);
            if (!request || request.end) return send.apply(this, arguments);
            const since = performance.now();
            let row;
            try { row = start("xhr", request.method, request.url, request.headers.trim(), data); }
            catch { return send.apply(this, arguments); }
            const controller = new AbortController();
            request.end = error => {
                controller.abort();
                requests.delete(this);
                if (error) { finish(row, since, 0, "", error); return; }
                try {
                    finish(row, since, this.status, this.getAllResponseHeaders());
                    row.response_body = body(this.response);
                } catch {}
            };
            // Capture before onload can reopen the same XHR for a new request.
            for (const name of ["load", "error", "timeout", "abort"])
                this.addEventListener(name, () => request.end(name === "load" ? "" : name),
                    {capture:true, signal:controller.signal});
            try { return send.apply(this, arguments); }
            catch (error) { request.end(describe(error)); throw error; }
        };
        Object.defineProperty(window, key, {value(options) {
            if (options.action === "hide") { watching = null; return; }
            if (options.action === "evaluate") {
                write("info", ["›", options.expression]);
                options.run().then(result => write("log", [result]), error => write("error", [error]));
                return;
            }
            if (options.action === "console") {
                if (options.level != null && !levels.includes(options.level))
                    return {error: "Use log, info, warn or error for level."};
                return logs.read(options);
            }
            if (options.status != null && !Number.isInteger(options.status))
                return {error: "Use a numeric HTTP status."};
            if (options.url_contains != null && typeof options.url_contains !== "string")
                return {error: "Use text for url_contains."};
            return network.read(options);
        }});
    })();
    """#
}
