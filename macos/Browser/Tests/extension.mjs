// A browser-independent event fixture. Never launch or inspect a user profile.
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const read = name => readFileSync(new URL("../Extension/" + name, import.meta.url), "utf8");
const manifest = JSON.parse(read("manifest.json"));
const digest = createHash("sha256").update(Buffer.from(manifest.key, "base64")).digest("hex");
const id = digest.substring(0, 32).split("").map(c => String.fromCharCode(97 + parseInt(c, 16))).join("");
assert.deepEqual(manifest.permissions.sort(), ["activeTab","nativeMessaging","scripting"]);
assert(!manifest.content_scripts);

function hook() {
    let callback;
    return {addListener: f => { callback = f; }, send: (...args) => callback(...args)};
}

const tab = {id: 1, url: "https://example.invalid/home?q=private", windowId: 3, active: true, status: "complete"};
let calls = [], channel;
const chrome = {
    action: {onClicked: hook(), setBadgeText: async () => {}, setTitle: async () => {}},
    tabs: {
        get: async target => { assert.equal(target, tab.id); return tab; },
        onRemoved: hook(), onReplaced: hook(), onDetached: hook(), onActivated: hook(), onUpdated: hook()
    },
    scripting: {executeScript: async request => {
        calls.push(request);
        return [{frameId: 0, result: {ok: true, text: "Fixture"}}];
    }},
    permissions: {onRemoved: hook()},
    runtime: {id, connectNative: host => {
        assert.equal(host, "org.helix.desktop.tab");
        const port = {onDisconnect: hook(), onMessage: hook(), sent: [], closed: false,
            disconnect() { this.closed = true; }, postMessage(msg) { this.sent.push(msg); }};
        channel = port;
        return port;
    }}
};

const helixPage = runInNewContext(read("page.js") + "\nhelixPage");
runInNewContext(read("worker.js"), {chrome, importScripts() {}, helixPage, URL, crypto: {randomUUID}});
function attach() {
    chrome.action.onClicked.send(tab);
    const hello = channel.sent[0];
    assert.equal(hello.origin, "https://example.invalid");
    assert.equal(hello.tab, "1");
    assert(!JSON.stringify(hello).includes("private"));
    return {...hello, id: "operation", kind: "request", action: "read"};
}
const complete = () => new Promise(resolve => setImmediate(resolve));
const request = attach();
channel.onMessage.send(request);
await complete();
assert.equal(calls.length, 1);
assert.equal(calls[0].target.tabId, 1);
assert.equal(calls[0].world, "ISOLATED");
assert.equal(channel.sent[1].result.text, "Fixture");
// Switching to another window leaves the selected tab attached.
chrome.tabs.onActivated.send({windowId: 4, tabId: 2});
// Don't queue a click to run later when Chrome unfreezes the page.
tab.frozen = true;
channel.onMessage.send({...request, action: "click"});
await complete();
assert(!channel.closed && !channel.sent.at(-1).result.ok);
assert.equal(calls.length, 1);
delete tab.frozen;
chrome.tabs.onRemoved.send(2);
assert(!channel.closed);
chrome.tabs.onActivated.send({windowId: 3, tabId: 2});
assert(channel.closed);
channel.onMessage.send(request);
await complete();
assert.equal(calls.length, 1);
const next = attach();
channel.onMessage.send({...next, tab: "2"});
assert(channel.closed);
const shared = attach();
tab.pendingUrl = "https://outside.invalid/callback?code=private";
chrome.tabs.onUpdated.send(1, {status: "loading"}, tab);
assert(!channel.closed);
channel.onMessage.send(shared);
await complete();
assert(!channel.closed && !channel.sent.at(-1).result.ok);
assert.equal(calls.length, 1);
tab.url = tab.pendingUrl;
delete tab.pendingUrl;
chrome.tabs.onUpdated.send(1, {url: tab.url}, tab);
assert(!channel.closed);
assert.equal(channel.sent.at(-1).kind, "navigated");
assert.equal(channel.sent.at(-1).origin, "https://outside.invalid");
assert(!JSON.stringify(channel.sent).includes("private"));
channel.onMessage.send({...shared, id: "after-redirect"});
await complete();
assert.equal(calls.length, 2);
assert.equal(calls[1].target.tabId, 1);
assert.equal(calls[1].args[0].origin, "https://outside.invalid");
assert.equal(channel.sent.at(-1).result.text, "Fixture");
// A link can unload its frame before executeScript returns a click receipt.
const execute = chrome.scripting.executeScript;
chrome.scripting.executeScript = async () => {
    tab.url = "https://next.invalid/";
    chrome.tabs.onUpdated.send(1, {status: "loading", url: tab.url}, tab);
    throw Error("Frame unloaded");
};
channel.onMessage.send({...shared, id: "navigation", action: "click"});
await complete();
assert(!channel.closed && channel.sent.at(-1).result.outcome_unknown);
chrome.scripting.executeScript = execute;
channel.onMessage.send({...shared, id: "destination"});
await complete();
assert.equal(calls.length, 3);
assert.equal(calls[2].args[0].origin, "https://next.invalid");
assert.notEqual(calls[1].args[0].lease, calls[2].args[0].lease);
// Serialize the real adapter into a hidden page. If that document disappears
// during a command, the worker must not replay the scroll in its replacement.
const window = {scrollY: 0, scrollBy: ({top}) => { window.scrollY += top; }};
window.top = window;
const hidden = () => ({window, document: {hidden: true, visibilityState: "hidden"}, location: new URL(tab.url)});
let frame = hidden();
chrome.scripting.executeScript = async ({func, args}) => {
    frame.request = args[0];
    return [{frameId: 0, result: runInNewContext(`(${func})(request)`, frame)}];
};
chrome.tabs.onUpdated.send(1, {status: "loading"}, tab);
const scroll = {...shared, action: "scroll", dy: 22};
channel.onMessage.send(scroll);
await complete();
channel.onMessage.send(scroll);
await complete();
assert.equal(window.scrollY, 44);
frame = hidden();
channel.onMessage.send(scroll);
await complete();
assert(channel.sent.at(-1).result.outcome_unknown);
assert.equal(window.scrollY, 44);
channel.onMessage.send({...scroll, dy: 1});
await complete();
assert.equal(window.scrollY, 45);
chrome.permissions.onRemoved.send();
assert(channel.closed);
assert.deepEqual(manifest.host_permissions.sort(), ["http://*/*", "https://*/*"]);
console.log("Verified locally — simulated Chrome tab selection, hidden and frozen pages, cross-site navigation and revocation");
