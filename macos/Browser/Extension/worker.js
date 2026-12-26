"use strict";
importScripts("page.js");

const extensionID = "lgcaifamccigmkfafjjogmijnmkkphoc";
let current;

function badge(tabId, text, title) {
    chrome.action.setBadgeText({tabId, text}).catch(() => {});
    chrome.action.setTitle({tabId, title}).catch(() => {});
}
function end(session, message = "") {
    if (!session || session !== current) return;
    current = undefined;
    session.port.disconnect();
    badge(session.id, message ? "!" : "", message || "Share this tab with Helix");
}

function originOf(address) {
    try {
        const url = new URL(address);
        if (/^https?:$/.test(url.protocol) && !url.username && !url.password) return url.origin;
    } catch {}
}

// The attachment belongs to the selected tab. Only its displayed site changes
// as a link, redirect or form submission navigates to another origin.
function updateSite(session, address) {
    const origin = originOf(address);
    if (!origin) {
        end(session, "Chrome needs access to this page. Click to share the tab again.");
        return false;
    }
    if (origin !== session.origin) {
        session.origin = origin;
        session.page++;
        session.port.postMessage({kind: "navigated", tab: String(session.id), lease: session.lease, origin});
    }
    return true;
}

async function perform(session, request) {
    const valid = () => current === session && request.kind === "request" &&
        request.lease === session.lease && request.tab === String(session.id) &&
        typeof request.id === "string";
    if (!valid()) return end(session);
    if (!["read", "click", "type", "scroll"].includes(request.action)) return end(session);
    const reply = result => session.port.postMessage({kind: "result", id: request.id, tab: request.tab,
        origin: session.origin, lease: session.lease, result});
    const changed = () => reply({ok: false, outcome_unknown: request.action !== "read",
        error: "The page changed. Read this tab again before retrying."});
    let page;
    try {
        const tab = await chrome.tabs.get(session.id);
        if (!valid() || !tab.active || tab.incognito || tab.windowId !== session.window)
            return end(session);
        if (tab.frozen || tab.discarded)
            return reply({ok: false, error: "Chrome suspended the page. Return to the shared tab and read it again."});
        if (tab.pendingUrl || tab.status !== "complete")
            return reply({ok: false, error: "Wait for this page to finish loading."});
        if (!updateSite(session, tab.url)) return;
        page = session.page;
        // Serialize the full adapter once per page. Keep checking the live
        // tab, document lease and origin on every call.
        const result = await chrome.scripting.executeScript({
            target: {tabId: session.id, frameIds: [0]},
            world: "ISOLATED",
            func: session.adapterPage === page ? request => globalThis.__helixAdapter?.(request) : helixPage,
            args: [{...request, origin: session.origin, lease: session.lease + ":" + page}]
        });
        if (!valid()) return;
        if (result.length !== 1 || result[0].frameId !== 0 ||
            typeof result[0].result?.ok !== "boolean" ||
            (request.action === "read" && page !== session.page)) {
            // Never retry a dispatched action, even if the isolated world
            // disappeared while Chrome was delivering the command.
            session.adapterPage = undefined;
            return changed();
        }
        if (result[0].result.ok) session.adapterPage = page;
        reply(result[0].result);
    } catch {
        if (valid() && page !== undefined && page !== session.page) return changed();
        end(session, "Access ended. Click to share this tab again.");
    }
}

chrome.action.onClicked.addListener(tab => {
    const detach = current?.id === tab.id;
    end(current);
    if (detach || !tab.id || chrome.runtime.id !== extensionID) return;
    const origin = originOf(tab.url);
    if (!origin ||
        !tab.active || tab.incognito || tab.pendingUrl || tab.status !== "complete") {
        badge(tab.id, "!", "Choose a loaded HTTP or HTTPS page in a regular window.");
        return;
    }
    const port = chrome.runtime.connectNative("org.helix.desktop.tab");
    const session = {id: tab.id, window: tab.windowId, origin, page: 0,
        lease: crypto.randomUUID(), port};
    current = session;
    port.onDisconnect.addListener(() => {
        const error = !!chrome.runtime.lastError;
        end(session, error ? "Open Helix and check Browser & Mac settings." : "");
    });
    port.onMessage.addListener(request => { void perform(session, request); });
    port.postMessage({kind:"attach", extension:extensionID, tab:String(tab.id),
        origin:session.origin, lease:session.lease});
    badge(tab.id, "ON", "Stop sharing this tab with Helix");
});

chrome.tabs.onRemoved.addListener(id => { if (current?.id === id) end(current); });
chrome.tabs.onReplaced.addListener((_, id) => { if (current?.id === id) end(current); });
chrome.tabs.onDetached.addListener(id => { if (current?.id === id) end(current); });
chrome.tabs.onActivated.addListener(info => {
    if (current && current.window === info.windowId && current.id !== info.tabId) end(current);
});
chrome.tabs.onUpdated.addListener((id, change, tab) => {
    if (current?.id !== id) return;
    if (!tab.active || tab.incognito || tab.windowId !== current.window) return end(current);
    if (change.status === "loading") current.page++;
    if (change.url || change.status === "complete") updateSite(current, change.url || tab.url);
});
chrome.permissions.onRemoved.addListener(() => end(current));
