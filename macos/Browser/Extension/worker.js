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

async function perform(session, request) {
    const valid = () => current === session && request.kind === "request" &&
        request.lease === session.lease && request.tab === String(session.id) &&
        request.origin === session.origin && typeof request.id === "string";
    if (!valid()) return end(session);
    if (!["read", "click", "type", "scroll"].includes(request.action)) return end(session);
    try {
        const tab = await chrome.tabs.get(session.id);
        if (!valid() || !tab.active || tab.pendingUrl || tab.status !== "complete" ||
            tab.windowId !== session.window || new URL(tab.url).origin !== session.origin)
            return end(session);
        // There is never a fallback to the current tab. The function checks the
        // origin once more inside the isolated world, immediately before use.
        const result = await chrome.scripting.executeScript({
            target: {tabId: session.id, frameIds: [0]},
            world: "ISOLATED",
            func: helixPage,
            args: [request]
        });
        if (!valid() || result.length !== 1 || result[0].frameId !== 0 ||
            typeof result[0].result?.ok !== "boolean") return end(session);
        session.port.postMessage({kind: "result", id: request.id, tab: request.tab,
            origin: session.origin, lease: session.lease, result: result[0].result});
    } catch {
        end(session, "Access ended. Click to share this tab again.");
    }
}

chrome.action.onClicked.addListener(tab => {
    const detach = current?.id === tab.id;
    end(current);
    if (detach || !tab.id || chrome.runtime.id !== extensionID) return;
    let url;
    try { url = new URL(tab.url); } catch {}
    if (!url || !/^https?:$/.test(url.protocol) || url.username || url.password ||
        !tab.active || tab.incognito || tab.pendingUrl || tab.status !== "complete") {
        badge(tab.id, "!", "Choose a loaded HTTP or HTTPS page in a regular window.");
        return;
    }
    const port = chrome.runtime.connectNative("org.helix.desktop.tab");
    const session = {id: tab.id, window: tab.windowId, origin: url.origin,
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
    try {
        if (!tab.active || !tab.url || new URL(change.url || tab.url).origin !== current.origin ||
            (tab.pendingUrl && new URL(tab.pendingUrl).origin !== current.origin)) end(current);
    } catch { end(current); }
});
chrome.permissions.onRemoved.addListener(() => end(current));
