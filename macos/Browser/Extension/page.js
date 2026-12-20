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
    const label = element => {
        const labelled = (element.getAttribute("aria-labelledby") || "").split(/\s+/)
            .slice(0, 4).map(id => document.getElementById(id)?.innerText).filter(Boolean).join(" ");
        return (element.getAttribute("aria-label") || labelled ||
            element.labels?.[0]?.innerText || element.getAttribute("alt") ||
            element.getAttribute("title") || element.getAttribute("placeholder") ||
            element.innerText || element.getAttribute("name") || "").trim().slice(0, 180);
    };
    const hidden = element => {
        if (!element?.isConnected || element.closest("[hidden],[inert],[aria-hidden=true]")) return true;
        const box = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        return style.visibility !== "visible" || style.display === "none" ||
            style.opacity === "0" || box.width < 1 || box.height < 1;
    };
    const sensitive = element => element.type === "password" ||
        /^(current-password|new-password|one-time-code|cc-number|cc-csc)$/.test(element.autocomplete) ||
        /disc|circle|square/.test(getComputedStyle(element).webkitTextSecurity);
    const editor = el => el.hasAttribute("contenteditable") && el.isContentEditable;
    const signature = el => JSON.stringify([el.tagName, el.id, el.type, el.form?.action,
        el.form?.method, el.name, el.closest("a[href]")?.href, el.getAttribute("role"), label(el),
        el.getAttribute("aria-checked"), el.disabled, el.readOnly, el.checked,
        editor(el) ? el.innerText : typeof el.value === "string" ? el.value.slice(0, 8192) : null]);
    const identity = () => Array.from(crypto.getRandomValues(new Uint8Array(16)))
        .map(n => n.toString(16).padStart(2, "0")).join("");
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
        const selector = "a[href],button,input:not([type=hidden]),textarea,select,summary,[role=button],[role=link],[role=checkbox],[role=radio],[role=tab],[contenteditable]:not([contenteditable=false])";
        let scanned = 0;
        let truncated = false;
        for (const el of document.querySelectorAll(selector)) {
            if (++scanned > 1200 || elements.length >= 160) { truncated = true; break; }
            if (hidden(el)) continue;
            const role = (el.getAttribute("role") || el.type || (editor(el) ? "textbox" : el.tagName)).toLowerCase().slice(0, 40);
            if (sensitive(el)) {
                elements.push({role: "protected", label: "User input required"});
                continue;
            }
            const id = identity();
            const disabled = !!el.disabled || el.getAttribute("aria-disabled") === "true";
            const item = {id, role, label: label(el), disabled};
            if (el.matches("input[type=checkbox],input[type=radio]")) item.checked = !!el.checked;
            if (el.matches("input:not([type=file]):not([type=submit]),select,textarea"))
                item.value = el.value.slice(0, 1000);
            if (editor(el)) item.value = el.innerText.slice(0, 1000);
            if (el.matches("a[href]")) {
                try {
                    const url = new URL(el.href);
                    if (/^https?:$/.test(url.protocol) && !url.username && !url.password)
                        item.destination = (url.origin + url.pathname).slice(0, 500);
                } catch {}
            }
            if (typeof el.value === "string" && el.value.length > 8192) {
                delete item.id;
                item.truncated = true;
            } else if (!disabled) handles.set(id, {el, signature: signature(el)});
            elements.push(item);
        }
        const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
        let text = "", node;
        scanned = 0;
        while ((node = walker.nextNode())) {
            if (++scanned > 5000 || text.length >= 30000) { truncated = true; break; }
            const parent = node.parentElement;
            if (!parent || parent.closest("textarea,script,style,noscript,template,[contenteditable]")) continue;
            const chunk = node.nodeValue.slice(0, 2000).trim();
            if (chunk && !hidden(parent) && !sensitive(parent)) text += chunk + "\n";
        }
        return {ok: true, title: document.title.slice(0, 500), text: text.trim(),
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
    const usable = () => !hidden(el) && !sensitive(el) && signature(el) === saved.signature &&
        !el.disabled && el.getAttribute("aria-disabled") !== "true" && state.href === location.href;
    if (!usable()) return fail("The control changed. Read the tab again.");
    el.scrollIntoView({block: "nearest", inline: "nearest", behavior: "instant"});
    const r = el.getBoundingClientRect();
    const x = (Math.max(r.left, 0) + Math.min(r.right, innerWidth)) / 2;
    const y = (Math.max(r.top, 0) + Math.min(r.bottom, innerHeight)) / 2;
    const hit = document.elementFromPoint(x, y);
    if (!hit || !el.contains(hit) || !usable()) return fail("The control is covered or out of view.");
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
            return {ok: true, matches: el.isConnected && el.innerText === text};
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
