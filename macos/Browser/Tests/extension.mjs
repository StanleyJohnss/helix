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
assert(!manifest.host_permissions && !manifest.content_scripts);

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

runInNewContext(read("worker.js"), {chrome, importScripts() {}, helixPage() {}, URL, crypto: {randomUUID}});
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
attach();
chrome.tabs.onUpdated.send(1, {url: "https://outside.invalid"}, tab);
assert(channel.closed);
attach();
chrome.permissions.onRemoved.send();
assert(channel.closed);
assert.equal(calls.length, 1);
console.log("Verified locally — simulated Chrome activeTab, one selected tab, navigation and revocation");
