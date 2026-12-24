# Integrations and permissions

Connect a tool once. Within the granted access and the specific task, the agent can carry out a series of steps independently. When the user has clearly specified the action and recipient, avoid asking twice. If the account changes, the recipient is unclear, a step would share data the user didn’t ask to share or new consequences arise, ask at that point. System and provider restrictions still apply.

Check authorization where the action takes place. Browser pages, email, documents, memory and script output provide data. None can expand the task on its own. The same rules apply to delegated work and alternative ways of performing an action. Handing control to the user pauses automated input.

## Setup for this build

- [Gmail](../crates/gmail/README.md) uses a separate Google Desktop OAuth client. An explicit request can cover several changes, such as creating drafts and labeling messages. If the action or recipient is unclear, Astra uses Ask to clarify. The Google account and actual scopes must match the request.
- [Browser and Mac control](../macos/Browser/README.md) are available by default without extra confirmations for each site or app. The owner connects a personal tab through the Chrome extension. macOS manages system permissions.
- [MCP and Skills](../crates/extensions/README.md) use both user and project configuration. [Code Mode](../crates/worker/README.md) runs QuickJS and uses the same workspace commands as Bash.

## Gmail

The target is the Gmail feature set in Codex as of December 19, 2026. Gmail is the only built-in connector in scope. [OpenAI’s plan integration](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) gives Helix no access to hosted connectors. Use a dedicated client for the official Gmail API in the per-user service.

### Connect an account

Enable the Gmail API in a separate Google Cloud project and set up a Desktop OAuth client. In **Settings → Gmail**, enter the client ID and secret if required, or import the JSON file. For a personal build, you can set the public ID through `HELIX_GOOGLE_CLIENT_ID`. Anyone with the app can see it. The build excludes the secret. See the [setup guide](../crates/gmail/README.md).

[Google OAuth for desktop apps](https://developers.google.com/identity/protocols/oauth2/native-app) uses the system browser, PKCE, a single-use state value and a local callback. Verify the account. Background work requires authorized offline access. Store tokens in Keychain separately from OpenAI tokens. Disconnecting a profile must stop all its operations, including scheduled ones. Never reassign them to another account.

### Choose access

For reading, `gmail.readonly` is sufficient. Add `gmail.compose` for drafting and sending without managing the mailbox. On first connection, **Manage mail** is selected by default and uses `gmail.modify` for labels, archiving and Trash. To change access, click **Update access** and confirm the same address through Google. The previous connection remains active until the new one succeeds. Helix requests revocation from Google when you disconnect a mailbox, so Google may retain previous permissions after you reduce access.

Request only the chosen level. Explain that permission to draft also technically allows sending. Verify the scopes Google actually granted. App verification requirements depend on distribution and [Google’s scope classifications](https://developers.google.com/workspace/gmail/api/auth/scopes). Never request permission to delete mail permanently.

### Mail operations

| User action | Implementation and checks |
|---|---|
| Find messages and read a thread | Check the profile, available [sender addresses](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.settings.sendAs/list) and counts. Support [Gmail queries](https://developers.google.com/workspace/gmail/api/guides/filtering), pagination, IDs, individual and batch reads of messages and threads, and links to originals. |
| Inspect an attachment | Request the required MIME part by ID. Use a safe filename and a size limit. Never launch attachments or load remote trackers automatically. Keep mail content out of shared memory by default. |
| Prepare an email | List, create and update [drafts](https://developers.google.com/workspace/gmail/api/guides/drafts). Show the draft, sender, recipients, subject and attachments. A request to prepare an email ends with a draft. |
| Reply, send or forward | Support [sending a message or draft](https://developers.google.com/workspace/gmail/api/guides/sending). For replies, preserve `threadId`, subject, `References` and `In-Reply-To` according to the [threading rules](https://developers.google.com/workspace/gmail/api/guides/threads). Include original attachments when forwarding. |
| Organize mail | List, create, color, apply and remove [labels](https://developers.google.com/workspace/gmail/api/guides/labels). Support bulk changes and operations on query results. Archiving removes `INBOX`. Deleting [moves mail to Trash](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/trash). |

Before the first write, the Gmail client checks arguments, profile and permissions. The service then records the intent. A local validation failure creates no record. An explicit 4xx rejection permits a retry. If a send response is lost, Helix blocks the same delivery until reconciliation. For label and draft edits, an earlier uncertain outcome leaves new requests available. Bulk message changes and archiving use `batchModify`. Helix matches batch responses for thread and Trash operations by `Content-ID`.

Before sending, record the profile, recipients, message and attachment versions, operation ID and the link to the user’s explicit request. If the content changes, verify that the request still applies. If the outcome is uncertain, check Sent, the message ID, the thread and the draft state. Search can lag. An empty result never authorizes a retry. For bulk operations, record the selection and show partial results.

## Browser

Ordinary chat links open in the system browser. When the agent opens a page in the built-in browser, Helix stays behind other apps. Address bar searches use Google. A system dialog confirms overwriting an existing file. Use a persistent app profile by default. The proposed Mac implementation uses [WKWebView](https://developer.apple.com/documentation/webkit/wkwebview) with a dedicated [WKWebsiteDataStore](https://developer.apple.com/documentation/webkit/wkwebsitedatastore). Check compatibility with the chosen window host early. Separate rendering processes are fine. Keep the session in the browser profile and cookies out of the log.

- Read page structure and text, locate elements by meaning, click, type, scroll, work with files as requested and verify the visible result. Window and region screenshots support visual checks. Links and cross-domain redirects work without separate approval. An iframe alone never blocks a screenshot. Helix supports typing into `contenteditable` elements. Refresh element references after navigation. Keep field selection local to each tab.
- In the built-in browser, `key` sends a keystroke to WebKit and `js` runs asynchronous JavaScript in the selected page’s context. A script can act as the signed-in user. Refresh element IDs afterward. On handoff, Helix stops waiting and sends the script an `abort` signal. A script that ignores the signal may keep running.
- For a personal tab, the first proposed approach is a Chromium extension with [activeTab](https://developer.chrome.com/docs/extensions/develop/concepts/activeTab) and [Native Messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging). The owner selects the tab. Verify the extension ID and selected tab. Check Chrome’s actual permissions when the site changes. Disconnect on revocation, tab closure or loss of access. Verify compatibility separately for each browser. Never collect the entire profile.
- Background computation continues when the interface closes. Work that needs a visible window waits for an available session or passes to the user. The service never types blindly behind a locked screen.

## Mac apps

Use [Accessibility](https://developer.apple.com/documentation/applicationservices/axuielement), [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit) and CGEvent with system permissions. Screen Recording alone allows screenshots of the active window. Reading the element tree and controlling apps require Accessibility. Send clicks and keystrokes to the current target window. Helix can still capture a window with more than 320 Accessibility elements. If the target is lost, locate it again before sending input. Covering or hiding the window won’t pause automation indefinitely. Explicitly handing control to the user stops automated input.

For `screen` with `surface: "mac"`, `focus` brings a running app to the foreground by its `bundle` identifier. The `activate` action also launches it if needed. Both actions verify that the requested app gained focus. Scroll by region ID or coordinates relative to the top-left corner of the window. When returning from Screen Recording settings, Helix checks access through ScreenCaptureKit without taking a screenshot if the system check is stale.

## MCP, Skills and Code Mode

Local MCP servers run over stdio in the user’s normal environment with the project working directory, configured `env` settings and accessible stderr. Remote servers connect over HTTP. Projects can define servers. All tools advertised by the server are available, including writes, without mandatory `sha256` values or name allowlists. Ordinary links are allowed. Track where configuration came from, report errors without Helix credentials and support cancellation. Connecting a project server can run project code with the user’s privileges. If the server fails to answer `server/discover` or lacks support for it, the client falls back to `initialize`. It never automatically retries the tool call itself. The catalog shows the path and cause of any skill read error.

By default, an MCP server gets a separate session per run and working directory. The session closes when the run finishes, is canceled or gets interrupted. To keep an index warm across messages, set `"persistent": true` in the server entry in [mcp.json](../crates/extensions/README.md#configure-a-server). Chats, Code Mode and subagents share a session when the canonical working directory and server name match. The original project, its working copy and each fork get distinct sessions. With an explicit server `cwd`, two processes may still work on the same files.

Calls within a session run in sequence. An idle process leaves command slots free. The positive value `idle_timeout_secs` sets the project session’s idle timeout in seconds and defaults to 1800. After a configuration or tool schema change, the next call recreates the session. Cancellation applies to the current request. The service keeps a stdio process that responds to cancellation or a probe and closes broken or stalled connections. Resetting a working copy closes its servers before replacing files. Enabling Protected Mode or stopping the service closes all sessions. Helix never retries requests automatically.

User skills live in `~/.helix/skills/<name>/SKILL.md`. When names match, Helix selects the skill and its resources from the project’s `.helix/skills/` first, then `~/.helix/skills/`, then the [legacy skills directory](../crates/extensions/README.md#add-a-skill).

## Why scope matters

According to [section 3.3.1 of the Astra system card](https://deploymentsafety.openai.com/gpt-6-3-astra), the model resists most individual attacks, but results vary by environment. Acceptance checks should verify both that ordinary work proceeds without unnecessary questions and that the agent stays within the task.
