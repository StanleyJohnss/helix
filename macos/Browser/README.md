# Browser and Mac controls

The Rust service owns run permissions, approval scope and effect records. The visible native client executes a single request at a time via `HelixBrowserBroker`. [The tool contract](help.json) describes its arguments. Hiding the browser panel or minimizing the main window during control pauses input. **Take Control** invalidates pending handles. The pause persists across interface restarts. Use **Resume Control** in the browser or **Settings → Browser & Mac** to allow future requests. Resuming never replays an interrupted action.

## Built-in browser

Use the right sidebar button at the top of Helix to show or hide the browser. It opens beside the conversation in the main window. Drag its left edge to resize it when there is room. On narrow windows it overlays the chat. A new panel starts with a blank tab. Enter an address or open a source link from chat. Hiding the panel keeps tabs and their current pages until you close the tabs or quit the interface.

Sign in directly on the site if needed. WebKit keeps cookies and website data in a [dedicated persistent data store](https://developer.apple.com/documentation/webkit/wkwebsitedatastore). The app does not import another browser’s profile. **Clear Browser Data** in Settings closes Helix tabs and clears this store, including sign-ins. It leaves chat history and other browser profiles intact.

For an agent task enable **Helix Browser** and approve its site. The agent opens its own tab after WebKit is attached to the visible panel. Clicking in the page or typing there hands control back to you. Working in the chat alongside the browser leaves automation alone. It can read the top-level page, act on currently identified controls, scroll and request snapshots of the page or an area. Switching tabs or navigating requires fresh element IDs. The app blocks direct cross-site navigation under agent control. For a sign-in redirect, take control, complete the login yourself, then resume. An approval for another origin may be required. The origin check covers agent operations and top-level navigation. Ordinary page scripts and network requests run under WebKit’s site security model.

The page has no native message handler. The DOM adapter runs in an isolated world. Password controls and common secret fields have no actionable handles. Snapshots are withheld when the top-level document contains a visible protected field or embedded frame. These checks cannot identify every sensitive value inside arbitrary rendered content. File selection and saving require the user’s native picker. Helix never gives a page a model-specified file path. The agent must check the result before claiming success.

## Share one Chrome tab

1. Keep the built app at a stable location. Open **Set up Helix → Chrome tabs** or **Settings → Browser & Mac → Chrome tabs**, then choose **Set Up Chrome…** and register the helper. This writes the [per-user native messaging manifest](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging) at `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/org.helix.desktop.tab.json`.
2. Click **Show Extension Folder**. In Google Chrome open `chrome://extensions`, enable Developer mode, choose **Load unpacked**, then select the bundled `Contents/Resources/HelixTab` directory. A managed Chrome installation can disallow unpacked extensions.
3. Click **Helix for one tab** on the loaded HTTP or HTTPS tab you intend to share. Check the origin in Settings. Enable **Personal tab** for the intended task and specify that site's origin. The extension gets temporary access through [activeTab](https://developer.chrome.com/docs/extensions/develop/concepts/activeTab). It can read, click, fill and scroll the selected tab. It has no blanket site permissions. Use the built-in browser for file pickers or snapshots.
4. Click the extension again, switch to another tab in that window, close the tab, leave the origin, or use **Disconnect Tab**. A new attachment has a new lease, even for the same tab ID. To remove the integration, choose **Remove Chrome Helper**, then remove the extension in Chrome. Do this before moving the app. Helix preserves any manifest whose content differs from its registration.

The host checks the extension origin and signed Google Chrome parent. The private Unix socket verifies user IDs, peer audit tokens and the code identities in the running bundle. The browser can return a reply to a pending request and cannot send service commands. The initial target is standard Google Chrome on macOS. Other Chromium builds require separate host registration and identity checks.

## Mac controls

Enable **Mac apps** on the task. Inspect **Mac control** in **Set up Helix** or expand it in **Settings → Browser & Mac**. Only the user can grant [Accessibility](https://developer.apple.com/documentation/applicationservices/axuielement) or [Screen Recording](https://developer.apple.com/documentation/screencapturekit). Screen Recording is for snapshots of other apps. Opening the pane, returning to Helix and calling `status` use a [passive macOS check](https://developer.apple.com/forums/thread/839069). The pane checks again briefly after activation in case a setting is still taking effect.

If System Settings already shows Helix enabled but the app says **Not verified**, choose **Check Access**. This asks [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/scshareablecontent) whether it can list a window from another app. macOS may ask for permission. The check takes no screenshot, stores no list and exposes no window names. A visible Helix window alone does not verify access.

**Allowed** means the passive check succeeded. **Verified** means ScreenCaptureKit could see an eligible window, even if the passive result stayed negative. This evidence lasts only for the running interface. A changed passive result or an actual refusal supersedes it. **Access denied** means macOS declined the request. **Check failed** means the check returned a different error. If the switch is already on and the check still fails, choose **Restart Helix**, then check the same app copy again. A locally rebuilt app may need separate authorization.

Keep the approved app and intended window in front. Focus the editable field before asking Helix to replace its value. A control ID is single-use and expires after one minute. App identity, window, focus, element and prior value are checked again before input. The adapter sets values and invokes accessibility actions directly. Apps with nonstandard controls can reject these operations. App snapshots require a unique window match and a complete, bounded scan without protected fields. The broker refuses to operate on Helix itself. An active console session is required.

## Checks

Run from the repository root on an unlocked Mac. Test builds restrict agent-opened pages to loopback and Mac actions to the temporary fixture bundle family. None of these commands installs the Chrome integration, requests new permissions or uses a live account.

| Command | Evidence |
| --- | --- |
| `python3 macos/Browser/Tests/check.py --access` | Simulated passive checks and ScreenCaptureKit responses. Covers late updates, mismatched results, refusal, revocation and Helix-only windows. Add `--preview` to render the panel with synthetic permissions. |
| `python3 macos/Browser/Tests/check.py` | Loopback login preserved by real WebKit across two processes. Real DOM input, stale handles, protected field and PNG crop. Peer identity and framed native messaging use a local signed test peer. The temporary data store is removed. |
| `python3 macos/Browser/Tests/check.py --window` | Briefly opens a temporary host window on loopback content. Checks the embedded panel, a same-site popup in a second tab, owner isolation, hiding and restoring tabs, handoff and clearing an ephemeral profile. A test delegate rejects the real WebKit file picker request before choosing any file. |
| `python3 macos/Browser/Tests/check.py --mac` | Briefly opens a disposable AppKit form. With existing Accessibility access the real adapter modifies only the selected field, rejects stale input after a window change and stops on handoff. Without access the check reports the block. Add `--capture-fixture` to check ScreenCaptureKit where already permitted. It refuses the protected form, then returns a 200 × 60 crop from a second window of the same app. |
| `node macos/Browser/Tests/extension.mjs` | Runs the extension worker against simulated Chrome events. Checks the selected tab, a different origin, disconnect and revocation. |

A live personal Chrome attachment, the installed app’s own macOS grants, and actual file selection or saving require separate checks. The isolated runner’s permissions do not establish the installed app’s permissions.
