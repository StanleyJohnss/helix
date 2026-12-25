// This function is installed only in an isolated content world. Keep it self-contained
// so Chromium can serialize it for scripting.executeScript.
function helixPage(request) {
    "use strict";
    const fail = error => ({ok: false, error});
    if (!request || typeof request.origin !== "string" ||
        location.origin !== request.origin ||
        !/^https?:$/.test(location.protocol) || window !== window.top ||
        (request.kind === "request" && document.visibilityState !== "visible")) {
        return fail("The selected page changed. Read this tab again.");
    }
    // JSON for the app cannot carry half of a character, whether the limit cut
    // it here or the page already contained it.
    const cut = (text, limit) => text.slice(0, limit).replace(/\p{Surrogate}/gu, "");
    const label = (element, content) => {
        let name = element.getAttribute("aria-label");
        const ids = !name && element.getAttribute("aria-labelledby");
        if (ids) name = ids.split(/\s+/, 4).map(id => document.getElementById(id)?.innerText).filter(Boolean).join(" ");
        return cut((name || element.labels?.[0]?.innerText || element.getAttribute("alt") ||
            element.getAttribute("title") || element.getAttribute("placeholder") ||
            (content ?? element.innerText) || element.getAttribute("name") || "").trim(), 180);
    };
    const selector = "a[href],button,input:not([type=hidden]),textarea,select,summary,[role=button],[role=link],[role=checkbox],[role=radio],[role=tab],[contenteditable]:not([contenteditable=false])";
    const hidden = "[hidden],[inert],[aria-hidden=true]";
    const omitText = hidden + ",textarea,script,style,noscript,template,[contenteditable]";
    const visibleStyle = element => {
        const box = element.getBoundingClientRect();
        if (box.width < 1 || box.height < 1) return null;
        const style = getComputedStyle(element);
        return style.visibility === "visible" && style.display !== "none" && style.opacity !== "0" ? style : null;
    };
    const controlStyle = el => el.isConnected && !el.closest(hidden) && visibleStyle(el);
    const sensitive = (element, style) => element.type === "password" ||
        /^(current-password|new-password|one-time-code|cc-number|cc-csc)$/.test(element.autocomplete) ||
        /disc|circle|square/.test(style.webkitTextSecurity);
    const editor = el => el.hasAttribute("contenteditable") && el.isContentEditable;
    const disabled = el => !!el.disabled || el.matches(":disabled") || el.getAttribute("aria-disabled") === "true";
    const oversized = value => typeof value === "string" && value.length > 8192;
    const signature = (el, name, value) => JSON.stringify([el.tagName, el.id, el.type, el.form?.action,
        el.form?.method, el.hasAttribute("formaction") ? el.formAction : null, el.getAttribute("formmethod"),
        el.name, el.closest("a[href]")?.href,
        el.getAttribute("role"), name, el.getAttribute("aria-checked"), el.disabled, el.readOnly, el.checked,
        typeof value === "string" ? value : null]);
    const identity = () => {
        const bytes = crypto.getRandomValues(new Uint8Array(16));
        return bytes.toHex ? bytes.toHex() : Array.from(bytes, n => n.toString(16).padStart(2, "0")).join("");
    };
    const state = globalThis.__helixBindings;
    const action = request.action;
    if (action === "scroll") {
        if (!Number.isFinite(request.dy)) return fail("Specify the scroll distance.");
        globalThis.__helixBindings = null;
        window.scrollBy({top: Math.max(-8000, Math.min(8000, request.dy)), behavior: "instant"});
        return {ok: true, y: window.scrollY};
    }
    if (action === "read") {
        const handles = new Map();
        const elements = [];
        globalThis.__helixBindings = {handles, href: location.href, lease: request.lease,
            created: performance.now()};
        let scanned = 0;
        let truncated = false;
        for (const el of document.querySelectorAll(selector)) {
            if (++scanned > 1200 || elements.length >= 160) { truncated = true; break; }
            const style = controlStyle(el);
            if (!style) continue;
            if (sensitive(el, style)) {
                elements.push({role: "protected", label: "User input required"});
                continue;
            }
            const value = el.value;
            const content = editor(el) ? el.innerText : null;
            const role = cut((el.getAttribute("role") || el.type || (content !== null ? "textbox" : el.tagName)).toLowerCase(), 40);
            const item = {role, label: label(el, content), disabled: disabled(el)};
            if (el.matches("input[type=checkbox],input[type=radio]")) item.checked = !!el.checked;
            if (el.matches("input:not([type=file]):not([type=submit]),select,textarea"))
                item.value = cut(value, 1000);
            if (content !== null) item.value = cut(content, 1000);
            // Typing replaces all of the text, including the part not shown here.
            const full = content ?? ("value" in item ? value : "");
            if (full.length > 1000) {
                item.truncated = true;
                item.length = full.length;
            }
            if (el.matches("a[href]")) {
                try {
                    const url = new URL(el.href);
                    if (/^https?:$/.test(url.protocol) && !url.username && !url.password)
                        item.destination = (url.origin + url.pathname).slice(0, 500);
                } catch {}
            }
            if (oversized(value)) {
                item.truncated = true;
            } else if (!item.disabled) {
                item.id = identity();
                handles.set(item.id, {el, signature: signature(el, item.label, content ?? value)});
            }
            elements.push(item);
        }
        const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
        // Reuse only adjacent text and sibling ancestry checks in this synchronous read.
        // Actions always inspect the target again, including after scrolling or focusing it.
        let previousParent, readable, previousContainer, excluded;
        let text = "", node;
        scanned = 0;
        while ((node = walker.nextNode())) {
            if (++scanned > 5000 || text.length >= 30000) { truncated = true; break; }
            const chunk = node.substringData(0, 2000).trim();
            if (!chunk) continue;
            const parent = node.parentElement;
            if (!parent) continue;
            if (parent !== previousParent) {
                const container = parent.parentElement;
                if (container !== previousContainer) {
                    previousContainer = container;
                    excluded = container?.closest(omitText);
                }
                const style = !excluded && !parent.matches(omitText) && visibleStyle(parent);
                readable = style && !sensitive(parent, style);
                previousParent = parent;
            }
            if (readable) text += chunk + "\n";
        }
        return {ok: true, title: cut(document.title, 500), text: cut(text.trim()),
            elements, truncated, y: window.scrollY};
    }
    globalThis.__helixBindings = null;
    if (action === "key" && request.kind === "webkit" && request.element == null) {
        // The native key pair goes to the control that already has focus.
        return {ok: true};
    }
    const saved = state?.handles.get(request.element);
    if (!saved || state.lease !== request.lease || state.href !== location.href ||
        performance.now() - state.created > 120000) {
        return fail("Read this tab again before interacting.");
    }
    const el = saved.el;
    const usable = () => {
        const style = controlStyle(el);
        if (!style || sensitive(el, style) || disabled(el) || state.href !== location.href) return false;
        const value = el.value;
        if (oversized(value)) return false;
        const content = editor(el) ? el.innerText : null;
        return signature(el, label(el, content), content ?? value) === saved.signature;
    };
    if (!usable()) return fail("The control changed. Read the tab again.");
    el.scrollIntoView({block: "nearest", inline: "nearest", behavior: "instant"});
    // A wrapped link has multiple boxes and a sticky header can cover the
    // center. Only accept points whose topmost control is the saved element.
    const reachable = () => {
        const hits = (x, y) => {
            const hit = document.elementFromPoint(x, y);
            return hit === el || hit?.closest(selector) === el;
        };
        for (const box of el.getClientRects()) {
            const left = Math.max(box.left, 0), right = Math.min(box.right, innerWidth);
            const top = Math.max(box.top, 0), bottom = Math.min(box.bottom, innerHeight);
            if (right <= left || bottom <= top) continue;
            const x = (left + right) / 2, y = (top + bottom) / 2;
            if (hits(x, y)) return true;
            if (bottom - top > 2 && (hits(x, top + 1) || hits(x, bottom - 1))) return true;
            if (right - left > 2 && (hits(left + 1, y) || hits(right - 1, y))) return true;
        }
        return false;
    };
    if (!reachable() || !usable()) return fail("The control is covered or out of view.");
    if (action === "key" && request.kind === "webkit") {
        el.focus({preventScroll: true});
        return document.activeElement === el && usable()
            ? {ok: true} : fail("The control did not take focus. Read the tab again.");
    }
    if (action === "click") {
        if (el.matches("input[type=file]") || el.closest("label")?.control?.type === "file")
            return fail("Use upload to let the user choose a file.");
        const link = el.closest("a[href]");
        const destination = link?.href ||
            (["submit", "image"].includes(el.type) && el.form ? (el.getAttribute("formaction") || el.form.action) : "");
        if (destination) {
            let url;
            try { url = new URL(destination, location.href); } catch { return fail("This link is invalid."); }
            if (url.username || url.password) return fail("This link includes credentials.");
            if (url.protocol === "mailto:" || url.protocol === "tel:") {
                // Bind the pending click to the selected anchor in the same isolated world.
                if (link && request.kind === "webkit") {
                    globalThis.__helixSelectedContact = link;
                    try { el.click(); } finally { globalThis.__helixSelectedContact = null; }
                    return {ok: true, clicked: true};
                }
            } else if (url.protocol !== "javascript:" && !/^https?:$/.test(url.protocol)) {
                return fail("Unsupported link.");
            }
        }
        el.click();
        return {ok: true, clicked: true};
    }
    if (action === "upload" && el.matches("input[type=file]")) {
        el.click();
        return {ok: true, pickerRequested: true};
    }
    if (action === "type") {
        const text = request.text;
        const field = el.matches("textarea,select,input") &&
            /^(textarea|text|search|url|tel|email|number|date|select-one|select-multiple)$/.test(el.type);
        if (typeof text !== "string" || text.length > 32000 || el.readOnly || (!field && !editor(el))) {
            return fail("Choose an editable text field or a selection.");
        }
        el.focus({preventScroll:true});
        if (document.activeElement !== el || !usable()) return fail("Focus changed. Read the tab again.");
        if (editor(el)) {
            // Let the engine deliver input events, preserve undo and insert text literally.
            const selection = window.getSelection();
            if (!selection) return fail("Could not focus this editor.");
            selection.selectAllChildren(el);
            if (!selection.rangeCount || !el.contains(selection.anchorNode) || !el.contains(selection.focusNode))
                return fail("Could not select the text in this editor.");
            document.execCommand(text ? "insertText" : "delete", false, text);
            // WebKit ends the text with a line break of its own when the last line is a block.
            const typed = el.innerText;
            return {ok: true, matches: el.isConnected && (typed === text || typed === text + "\n")};
        }
        if (el.matches("select") && !Array.from(el.options).some(option => !option.disabled && option.value === text))
            return fail("This option is unavailable.");
        el.value = text;
        el.dispatchEvent(new Event("input", {bubbles:true, composed:true}));
        if (el.isConnected && state.href === location.href)
            el.dispatchEvent(new Event("change", {bubbles:true}));
        return {ok: true, matches: el.isConnected && el.value === text};
    }
    return fail("Unsupported action for this control.");
}
