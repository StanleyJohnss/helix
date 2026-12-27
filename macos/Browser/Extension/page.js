// This function is installed only in an isolated content world. Keep it
// self-contained for Chrome's first scripting.executeScript per document.
function helixPage(request) {
    "use strict";
    const fail = error => ({ok: false, error});
    // Chrome checks the selected tab in its own window in worker.js. A
    // covered window or another desktop can leave that same page hidden.
    if (!request || typeof request.origin !== "string" ||
        location.origin !== request.origin ||
        !/^https?:$/.test(location.protocol) || window !== window.top) {
        return fail("The selected page changed. Read this tab again.");
    }
    if (request.kind === "request") globalThis.__helixAdapter = helixPage;
    // JSON for the app cannot carry half of a character, whether the limit cut
    // it here or the page already contained it.
    const cut = (text, limit) => text.slice(0, limit).replace(/\p{Surrogate}/gu, "");
    const label = (element, content) => {
        let name = element.getAttribute("aria-label");
        const ids = !name && element.getAttribute("aria-labelledby");
        if (ids) name = ids.split(/\s+/, 4).map(id => document.getElementById(id)?.innerText).filter(Boolean).join(" ");
        const owner = !name && element.labels?.[0];
        if (owner) {
            name = owner.innerText;
            // A wrapping label can include all option names in WebKit.
            if (element.localName === "select" && owner.contains(element))
                name = name.replace(element.innerText, "").trim();
        }
        if (!name && element.localName === "input" && /^(button|submit|reset)$/.test(element.type))
            name = element.value;
        if (!name && element instanceof SVGElement)
            name = element.querySelector("title,text")?.textContent;
        return cut((name || element.getAttribute("alt") ||
            element.getAttribute("title") || element.getAttribute("placeholder") ||
            (content ?? element.innerText) || element.getAttribute("name") || "").trim(), 180);
    };
    const selector = "a[href],button,input:not([type=hidden]),textarea,select,summary,[contenteditable]:not([contenteditable=false])," +
        "[role=button],[role=link],[role=checkbox],[role=radio],[role=tab],[role=switch],[role=combobox],[role=option]," +
        "[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio],[role=treeitem]";
    const hidden = "[hidden],[inert],[aria-hidden=true]";
    const omitText = hidden + ",textarea,script,style,noscript,template,[contenteditable]";
    const visibleStyle = element => {
        const box = element.getBoundingClientRect();
        if (box.width < 1 || box.height < 1) return null;
        const style = getComputedStyle(element);
        return style.visibility === "visible" && style.display !== "none" && style.opacity !== "0" ? style : null;
    };
    const controlStyle = el => el.isConnected && !el.closest(hidden) && visibleStyle(el);
    const toggle = el => el.localName === "input" && (el.type === "checkbox" || el.type === "radio");
    const targetStyle = (el, labelsFor = field => field.labels) => {
        const style = controlStyle(el);
        if (style || !toggle(el)) return style;
        // Styled checkboxes and radios often expose only their label.
        for (const owner of labelsFor(el)) {
            const visible = controlStyle(owner);
            if (visible) return visible;
        }
    };
    const ariaStates = ["checked", "pressed", "selected", "expanded"];
    const states = (el, flags = {}) => {
        for (const name of ariaStates) {
            const value = el.getAttribute("aria-" + name);
            if (value === "true" || value === "false") flags[name] = value === "true";
            else if (value === "mixed") flags[name] = value;
        }
        if (toggle(el)) {
            flags.checked = el.checked;
            if (el.indeterminate) flags.indeterminate = true;
        }
        return flags;
    };
    // The field purpose follows optional section and address tokens. A
    // trailing webauthn token still belongs to the same protected field.
    const privatePurpose = /(?:^|\s)(?:current-password|new-password|one-time-code|cc-number|cc-csc)(?:\s+webauthn)?\s*$/i;
    const sensitive = (element, style) => element.type === "password" ||
        privatePurpose.test(element.autocomplete || element.getAttribute("autocomplete")) ||
        /disc|circle|square/.test(style.webkitTextSecurity);
    const editor = el => el.hasAttribute("contenteditable") && el.isContentEditable;
    const disabled = el => !!el.disabled || el.matches(":disabled") || el.getAttribute("aria-disabled") === "true";
    const oversized = value => typeof value === "string" && value.length > 8192;
    const choiceOf = option => {
        const choice = {value: option.value};
        if (option.label !== choice.value) choice.label = option.label;
        const parent = option.parentElement;
        if (parent?.localName === "optgroup" && parent.label) choice.group = parent.label;
        if (option.matches(":disabled")) choice.disabled = true;
        return choice;
    };
    const sameChoice = (a, b) => a.value === b.value && a.label === b.label && a.group === b.group;
    const href = link => {
        if (!link || typeof link.href === "string") return link?.href;
        // SVG anchors expose the relative string separately from the page base.
        const raw = link.getAttribute("href");
        try { return new URL(raw, link.baseURI).href; } catch { return raw; }
    };
    const signature = (el, name, value, flags = states(el)) => JSON.stringify([el.tagName, el.id, el.type, el.form?.action,
        el.form?.method, el.hasAttribute("formaction") ? el.formAction : null, el.getAttribute("formmethod"),
        el.name, href(el.closest("a[href]")),
        el.getAttribute("role"), name, el.disabled, el.readOnly, el.getAttribute("aria-checked"),
        flags.checked, flags.indeterminate, flags.selected, flags.pressed,
        // Focusing an editable combobox can open its suggestion list.
        flags.expanded != null && !editableText(el) ? flags.expanded : null,
        typeof value === "string" ? value : null,
        el.localName === "select" ? Array.from(el.selectedOptions, choiceOf) : null]);
    const state = globalThis.__helixBindings;
    const action = request.action;
    const editableText = el => editor(el) || (el.matches("textarea,input") &&
        /^(textarea|text|search|url|tel|email|number)$/.test(el.type));
    // Only an actual click on the active editor can authorize typing without
    // a handle. Keep this one-use binding in WebKit's isolated content world.
    const rememberFocus = el => {
        if (request.kind !== "webkit" || !el || document.activeElement !== el ||
            !editableText(el) || el.readOnly || disabled(el)) return;
        const style = controlStyle(el);
        if (!style || sensitive(el, style) || oversized(el.value)) return;
        const content = editor(el) ? el.innerText : null;
        const focused = {el, signature: signature(el, label(el, content), content ?? el.value)};
        globalThis.__helixBindings = {focused, href: location.href, lease: request.lease, created: performance.now()};
    };
    if (action === "rememberFocus" && request.kind === "webkit") {
        globalThis.__helixBindings = null;
        const hit = globalThis.__helixPressed?.deref();
        globalThis.__helixPressed = null;
        const field = document.activeElement;
        if (hit && document.elementFromPoint(request.x, request.y) === hit &&
            (field?.contains(hit) || hit.closest("label")?.control === field)) rememberFocus(field);
        return {ok: true};
    }
    if (action === "scroll") {
        const dx = request.dx ?? 0, dy = request.dy ?? 0;
        if ((request.dx == null && request.dy == null) || !Number.isFinite(dx) || !Number.isFinite(dy))
            return fail("Specify the scroll distance.");
        let target = window;
        if (request.x != null || request.y != null) {
            const {x, y, viewport} = request;
            if (!viewport || !Number.isFinite(x) || !Number.isFinite(y) ||
                x < 0 || y < 0 || x >= viewport.width || y >= viewport.height)
                return fail("Specify x and y inside the viewport.");
            const hit = document.elementFromPoint(x / viewport.zoom, y / viewport.zoom);
            if (!hit) return fail("The scroll point is outside the page.");
            // Pick one scrollport and stay in it at the edge. A repeated
            // scroll at the same point must not displace the outer page.
            const allows = overflow => /^(auto|scroll|overlay)$/.test(overflow);
            for (let el = hit; el && el !== document.scrollingElement; el = el.parentElement) {
                const style = getComputedStyle(el);
                if ((dy && allows(style.overflowY) && el.scrollHeight > el.clientHeight) ||
                    (dx && allows(style.overflowX) && el.scrollWidth > el.clientWidth)) {
                    target = el;
                    break;
                }
            }
        }
        globalThis.__helixBindings = null;
        globalThis.__helixPointer?.dismiss();
        const nested = target !== window;
        const position = () => nested ? {x: target.scrollLeft, y: target.scrollTop} : {x: window.scrollX, y: window.scrollY};
        const before = position();
        target.scrollBy({left: dx, top: nested ? dy : Math.max(-8000, Math.min(8000, dy)), behavior: "instant"});
        const {x, y} = position();
        return {ok: true, y: window.scrollY, scroll: {nested, x, y, moved: x !== before.x || y !== before.y}};
    }
    if (action === "read") {
        // A full view after a click can include a fresh empty answer field.
        // Preserve a valid read or click-to-type binding.
        const blanks = request.kind === "webkit" && request.empty_fields === true;
        if (blanks && state?.lease === request.lease && (state.focused || state.handles?.size)) return {ok: true};
        const handles = new Map();
        const elements = [];
        const readableControls = new Set();
        globalThis.__helixBindings = {handles, href: location.href, lease: request.lease,
            created: performance.now()};
        const limit = 160;
        const candidates = document.querySelectorAll(blanks ? "input,textarea" : selector);
        const controls = [], offscreen = [];
        const inView = el => {
            const r = el.getBoundingClientRect();
            return r.width >= 1 && r.height >= 1 && r.right > 0 && r.bottom > 0 &&
                r.left < innerWidth && r.top < innerHeight;
        };
        // Looking up .labels on every hidden checkbox scans the whole
        // document repeatedly in WebKit. Build one index for a long form.
        let labelsByControl;
        const toggleLabels = el => {
            if (candidates.length <= limit) return Array.from(el.labels);
            if (!labelsByControl) {
                labelsByControl = new Map();
                for (const owner of document.querySelectorAll("label")) {
                    const field = owner.control;
                    if (!field || !toggle(field)) continue;
                    if (!labelsByControl.has(field)) labelsByControl.set(field, []);
                    labelsByControl.get(field).push(owner);
                }
            }
            return labelsByControl.get(el) ?? [];
        };
        let truncated = false;
        for (let i = 0; i < candidates.length; i++) {
            if (controls.length === limit) { truncated = true; break; }
            const el = candidates[i];
            if (blanks && (!editableText(el) || el.value || el.readOnly || disabled(el))) continue;
            const visible = candidates.length <= limit || inView(el) || (toggle(el) && toggleLabels(el).some(inView));
            if (!visible && (blanks || offscreen.length === limit)) { truncated = true; continue; }
            const style = targetStyle(el, toggleLabels);
            if (!style) continue;
            if (blanks) {
                if (sensitive(el, style)) continue;
                const box = el.getBoundingClientRect();
                const x = (Math.max(0, box.left) + Math.min(innerWidth, box.right)) / 2;
                const y = (Math.max(0, box.top) + Math.min(innerHeight, box.bottom)) / 2;
                if (document.elementFromPoint(x, y) !== el) continue;
            }
            (visible ? controls : offscreen).push({el, style, i});
        }
        // Keep the current viewport reachable in long forms. Fill any
        // remaining space with earlier controls, preserving document order.
        if (offscreen.length) {
            const room = limit - controls.length;
            if (offscreen.length > room) truncated = true;
            controls.push(...offscreen.slice(0, room));
            controls.sort((a, b) => a.i - b.i);
        }
        // Draw the same 16 random bytes per ID in one call per read.
        const bytes = crypto.getRandomValues(new Uint8Array(controls.length * 16));
        const ids = bytes.toHex ? bytes.toHex() : Array.from(bytes, n => n.toString(16).padStart(2, "0")).join("");
        let optionBudget = 30000;
        for (const {el, style} of controls) {
            if (sensitive(el, style)) {
                elements.push({role: "protected", label: "User input required"});
                continue;
            }
            readableControls.add(el);
            const value = el.value;
            const content = editor(el) ? el.innerText : null;
            const role = cut((el.getAttribute("role") || el.type || (content !== null ? "textbox" : el.tagName)).toLowerCase(), 40);
            const item = states(el, {role, label: label(el, content), disabled: disabled(el)});
            const input = el.localName === "input";
            if (el.readOnly) item.readonly = true;
            if (el.required) item.required = true;
            if ((input && el.type !== "file" && el.type !== "submit") || el.localName === "select" || el.localName === "textarea")
                item.value = cut(value, 1000);
            // Collapsed dropdowns have no visible option text in a WebKit
            // walk. Share the same text budget across all their choices.
            if (el.localName === "select") {
                item.options = [];
                for (const option of el.options) {
                    const choice = choiceOf(option);
                    if (el.multiple && option.selected) choice.selected = true;
                    const size = JSON.stringify(choice).length;
                    if (size > optionBudget) { item.options_truncated = true; break; }
                    optionBudget -= size;
                    item.options.push(choice);
                }
            }
            if (content !== null) item.value = cut(content, 1000);
            // Typing replaces all of the text, including the part not shown here.
            const full = content ?? ("value" in item ? value : "");
            if (full.length > 1000) {
                item.truncated = true;
                item.length = full.length;
            }
            if (el.localName === "a" && el.hasAttribute("href")) {
                try {
                    const url = new URL(href(el));
                    if (/^https?:$/.test(url.protocol) && !url.username && !url.password)
                        item.destination = (url.origin + url.pathname).slice(0, 500);
                } catch {}
            }
            if (oversized(value)) {
                item.truncated = true;
            } else if (!item.disabled) {
                const offset = handles.size * 32;
                item.id = ids.slice(offset, offset + 32);
                handles.set(item.id, {el, signature: signature(el, item.label, content ?? value, item),
                    options: item.options, truncated: item.options_truncated});
            }
            elements.push(item);
        }
        if (blanks) return {ok: true, elements};
        const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
        // Reuse control visibility only for its own text in this synchronous
        // read. Always check text exclusions and revalidate before input.
        let previousParent, readable, previousContainer, excluded;
        let text = "", node;
        let scanned = 0;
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
                readable = !excluded && !parent.matches(omitText);
                if (readable && !readableControls.has(parent)) {
                    const style = visibleStyle(parent);
                    readable = style && !sensitive(parent, style);
                }
                previousParent = parent;
            }
            if (readable) text += chunk + "\n";
        }
        const result = {ok: true, title: cut(document.title, 500), text: cut(text.trim()),
            elements, truncated, y: window.scrollY};
        // Embedded documents have their own controls. Report just the
        // viewport crop, in the same points that snapshot and click accept.
        if (request.kind === "webkit" && request.viewport) {
            const {width, height, zoom} = request.viewport, regions = [];
            for (const el of document.querySelectorAll("canvas,iframe")) {
                if (regions.length === limit) { result.truncated = true; break; }
                if (!controlStyle(el)) continue;
                const box = el.getBoundingClientRect();
                const x = Math.max(0, Math.floor(box.left * zoom)), y = Math.max(0, Math.floor(box.top * zoom));
                const w = Math.min(width, Math.ceil(box.right * zoom)) - x;
                const h = Math.min(height, Math.ceil(box.bottom * zoom)) - y;
                if (w < 1 || h < 1) continue;
                regions.push({kind: el.localName, label: label(el, ""), rect: {x, y, width: w, height: h}});
            }
            if (regions.length) result.regions = regions;
        }
        return result;
    }
    const inspect = action === "inspect" && request.kind === "webkit";
    const describe = el => {
        const protectedField = sensitive(el, getComputedStyle(el));
        return globalThis.__helixDescribe(el, protectedField ? "" : label(el), protectedField);
    };
    if (inspect && request.selector != null) {
        if (request.element != null || typeof request.selector !== "string" || !request.selector.trim())
            return fail("Choose a CSS selector or an element ID.");
        const limit = request.limit ?? 20;
        if (!Number.isSafeInteger(limit) || limit < 1) return fail("Use a positive integer for limit.");
        let matches;
        try { matches = document.querySelectorAll(request.selector); }
        catch { return fail("Invalid CSS selector."); }
        const elements = [];
        for (const el of matches) {
            if (elements.length === limit) break;
            elements.push(describe(el));
        }
        return {ok:true, elements, truncated: elements.length < matches.length};
    }
    if (!inspect) globalThis.__helixBindings = null;
    if (action === "key" && request.kind === "webkit" && request.element == null) {
        // The native key pair goes to the control that already has focus.
        return {ok: true};
    }
    const atCursor = action === "type" && request.kind === "webkit" && request.element == null;
    const saved = atCursor ? state?.focused : state?.handles?.get(request.element);
    if (atCursor && (!saved || document.activeElement !== saved.el))
        return fail("Click the field first or pass a fresh elements[].id as element.");
    if (!saved || state.lease !== request.lease || state.href !== location.href ||
        performance.now() - state.created > 120000) {
        return fail("Read this tab again before interacting.");
    }
    const el = saved.el;
    const usable = () => {
        const style = targetStyle(el);
        if (!style || sensitive(el, style) || disabled(el) || state.href !== location.href ||
            (atCursor && document.activeElement !== el)) return false;
        const value = el.value;
        if (oversized(value)) return false;
        const content = editor(el) ? el.innerText : null;
        return signature(el, label(el, content), content ?? value) === saved.signature;
    };
    if (!usable()) return fail("The control changed. Read the tab again.");
    if (inspect) return {ok:true, elements:[describe(el)]};
    el.scrollIntoView({block: "nearest", inline: "nearest", behavior: "instant"});
    // A wrapped link has multiple boxes and a sticky header can cover the
    // center. Only accept points whose topmost control is the saved element.
    const reachable = (target = el) => {
        const hitPoint = (x, y) => {
            const hit = document.elementFromPoint(x, y);
            return hit === target || hit?.closest(target === el ? selector : selector + ",label") === target ? {x, y} : null;
        };
        for (const box of target.getClientRects()) {
            const left = Math.max(box.left, 0), right = Math.min(box.right, innerWidth);
            const top = Math.max(box.top, 0), bottom = Math.min(box.bottom, innerHeight);
            if (right <= left || bottom <= top) continue;
            const x = (left + right) / 2, y = (top + bottom) / 2;
            const point = hitPoint(x, y) ||
                (bottom - top > 2 && (hitPoint(x, top + 1) || hitPoint(x, bottom - 1))) ||
                (right - left > 2 && (hitPoint(left + 1, y) || hitPoint(right - 1, y)));
            if (point) return point;
        }
        return null;
    };
    let point = toggle(el) && !controlStyle(el) ? null : reachable();
    let clickTarget = el;
    if (!point && action === "click" && toggle(el)) {
        for (const owner of el.labels) {
            if (owner.control !== el || !controlStyle(owner)) continue;
            owner.scrollIntoView({block: "nearest", inline: "nearest", behavior: "instant"});
            point = reachable(owner);
            if (point) { clickTarget = owner; break; }
        }
    }
    if (!point || !usable()) return fail("The control is covered or out of view.");
    const success = data => {
        // A form can be filled from one read. Consume the edited field,
        // keeping the original expiry and each other control's signature.
        // A later use still checks the exact node, value and destination.
        if (data?.matches && state.handles?.delete(request.element) && state.handles.size)
            globalThis.__helixBindings = state;
        const result = {ok: true, ...data};
        if (request.kind === "webkit") result._pointer = point;
        else if (request.kind === "request" && !document.hidden) {
            // A marker failure must never turn a completed click into a retry.
            try {
                const pointer = globalThis.__helixPointer ??= makePointer();
                pointer.show(point, action === "click");
            } catch {}
        }
        return result;
    };
    const focus = () => {
        el.focus({preventScroll: true});
        if (document.activeElement !== el || !usable()) return false;
        // A field can move when its focus styles take effect.
        point = reachable() ?? point;
        return true;
    };
    if (action === "key" && request.kind === "webkit") {
        return focus() ? success() : fail("The control did not take focus. Read the tab again.");
    }
    if (action === "click") {
        if (el.matches("input[type=file]") || el.closest("label")?.control?.type === "file")
            return fail("Use upload to let the user choose a file.");
        const click = () => {
            if (typeof clickTarget.click === "function") return clickTarget.click();
            // SVG controls have no HTMLElement.click() in WebKit.
            clickTarget.dispatchEvent(new MouseEvent("click", {
                bubbles: true, cancelable: true, composed: true, view: window, detail: 1,
                clientX: point.x, clientY: point.y
            }));
        };
        const link = el.closest("a[href]");
        const destination = href(link) ||
            (["submit", "image"].includes(el.type) && el.form ? (el.getAttribute("formaction") || el.form.action) : "");
        if (destination) {
            let url;
            try { url = new URL(destination, location.href); } catch { return fail("This link is invalid."); }
            if (url.username || url.password) return fail("This link includes credentials.");
            if (url.protocol === "mailto:" || url.protocol === "tel:") {
                // Bind the pending click to the selected anchor in the same isolated world.
                if (link && request.kind === "webkit") {
                    globalThis.__helixSelectedContact = link;
                    try { click(); } finally { globalThis.__helixSelectedContact = null; }
                    return success({clicked: true});
                }
            } else if (url.protocol !== "javascript:" && !/^https?:$/.test(url.protocol)) {
                return fail("Unsupported link.");
            }
        }
        if (request.kind === "webkit" && editableText(el) && !focus())
            return fail("The control did not take focus. Read the tab again.");
        click();
        rememberFocus(el);
        return success({clicked: true});
    }
    if (action === "upload" && el.matches("input[type=file]")) {
        el.click();
        return success({pickerRequested: true});
    }
    if (action === "type" || action === "select") {
        const pick = action === "select";
        if (pick && !el.matches("select")) return fail("Select requires a dropdown. Use type for a text field.");
        let text = pick ? request.value ?? request.text : request.text;
        if (pick && request.text != null && request.text !== text)
            return fail("Pass one option value.");
        const formatted = el.localName === "input" && /^(number|date|time|datetime-local|month|week)$/.test(el.type);
        if (typeof text !== "string" || text.length > 32000 || el.readOnly ||
            (!formatted && !editableText(el) && !el.matches("select"))) {
            return fail("Choose an editable text field or a selection.");
        }
        if (formatted && text && !atCursor) {
            // Invalid assignments silently clear these controls. Check the
            // browser's own conversion before touching an autosaving form.
            const candidate = document.createElement("input");
            candidate.type = el.type;
            candidate.value = text;
            if (!candidate.value) return fail("Invalid " + el.type + " value. The field was not changed.");
            text = candidate.value;
        }
        if (!focus()) return fail("Focus changed. Read the tab again.");
        if (atCursor) {
            if (!document.execCommand("insertText", false, text))
                return fail("This field did not accept insertion. Read the field before retrying.");
            return success({inserted: true});
        }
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
            return success({matches: el.isConnected && (typed === text || typed === text + "\n")});
        }
        let chosen;
        if (el.matches("select")) {
            // Setting .value picks the first match, even in a disabled group.
            const option = Array.prototype.find.call(el.options, item => item.value === text);
            if (!option || option.matches(":disabled") || (pick && request.label != null && option.label !== request.label))
                return fail("This option is unavailable. Check the dropdown’s values.");
            // Dependent menus can reuse a value for a different choice after
            // a previous edit. Check the option the agent actually saw.
            const prior = saved.options.find(item => item.value === text);
            chosen = choiceOf(option);
            if (prior ? prior.disabled || !sameChoice(prior, chosen) : !saved.truncated)
                return fail("This option changed. Read the dropdown again before choosing.");
        }
        el.value = text;
        el.dispatchEvent(new Event("input", {bubbles:true, composed:true}));
        if (el.isConnected && state.href === location.href)
            el.dispatchEvent(new Event("change", {bubbles:true}));
        const matches = el.isConnected && el.value === text && (!chosen ||
            (el.selectedOptions.length === 1 && sameChoice(chosen, choiceOf(el.selectedOptions[0]))));
        return success({matches});
    }
    return fail("Unsupported action for this control.");

    // Chrome has no native Helix view. Match HelixAgentPointer in a temporary
    // shadow tree outside the page body, without taking focus or pointer input.
    function makePointer() {
        const host = document.createElement("div");
        host.inert = true;
        host.setAttribute("aria-hidden", "true");
        host.style.cssText = `all:initial!important;position:fixed!important;pointer-events:none!important;
            z-index:2147483647!important;left:0!important;top:0!important;transform-origin:0 0!important`;
        const tree = host.attachShadow({mode: "closed"});
        const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        svg.setAttribute("viewBox", "-30 -30 60 60");
        svg.style.cssText = "position:absolute;left:-30px;top:-30px;width:60px;height:60px";
        tree.append(svg);
        const shape = (name, attributes) => {
            const part = document.createElementNS(svg.namespaceURI, name);
            for (const [key, value] of Object.entries(attributes)) part.setAttribute(key, value);
            svg.append(part);
            return part;
        };
        const mint = "#56E2BA", ink = "#082124";
        const ring = shape("circle", {r: 15, fill: ink, "fill-opacity": .14, stroke: mint, "stroke-width": 2});
        ring.style.cssText = "transform-box:fill-box;transform-origin:center";
        for (const [stroke, width] of [["white", 4], [ink, 2]]) {
            shape("path", {d: "M0 0 L2 21 L7 16 L12 25 L16 23 L11 14 L19 13 Z",
                fill: mint, stroke, "stroke-width": width, "stroke-linejoin": "round"});
        }
        let timer, pulse, fade;
        const dismiss = () => {
            clearTimeout(timer);
            document.removeEventListener("visibilitychange", dismiss);
            window.removeEventListener("pagehide", dismiss);
            host.remove();
            globalThis.__helixPointer = null;
        };
        document.addEventListener("visibilitychange", dismiss);
        window.addEventListener("pagehide", dismiss);
        const show = ({x, y}, click) => {
            clearTimeout(timer);
            timer = setTimeout(dismiss, 1150);
            const mirror = `scale(${x + 21 > innerWidth ? -1 : 1}, ${y + 27 > innerHeight ? -1 : 1})`;
            host.style.setProperty("transform", `translate(${x}px, ${y}px) ${mirror}`, "important");
            if (!host.isConnected) document.documentElement.append(host);
            ring.style.display = click ? "" : "none";
            pulse?.cancel();
            if (click && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
                pulse = ring.animate([{transform: "scale(.35)"}, {transform: "scale(1)"}], {duration: 240, easing: "ease-out"});
            }
            fade?.cancel();
            fade = svg.animate([{opacity: 1, offset: .7}, {opacity: 0}], {duration: 1150, fill: "forwards"});
        };
        return {show, dismiss};
    }
}
