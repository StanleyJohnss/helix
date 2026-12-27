# Browser and Mac controls

The Rust service routes requests and tracks results. The native client executes one request at a time via `HelixBrowserBroker`. [The tool contract](help.json) describes its arguments. Call `help` with `{"name":"screen","topic":"browser"}` for the built-in browser, `personal` for shared Chrome or `mac` for a Mac app. Omit `topic` for all three. The compact tool definition leaves actions like `fill`, `observe` options and snapshot formats in the relevant help topic.

Each `screen` call needs both `surface` and `action`. A waiting task leaves the controls available to other tasks. Each task keeps its own Helix tabs. The browser in the conversation and the window for task tabs have independent selection and focus. Opening a task tab leaves both the conversation and other apps where they are.

Use **Take Control** during automation to stop input and invalidate pending handles. With focus on Astra’s page, Esc hands active browser control back to you. Esc leaves idle controls alone. Use **Resume Control** in the browser or **Settings → Browser & Mac** to allow new requests. The pause lasts for the current interface session. Resuming never replays an interrupted action.

## Built-in browser

Choose **Toggle Workspace** or press ⇧⌘B to open the panel beside the conversation. In narrow windows it overlays the chat. Drag its left edge to resize it or double-click the divider to restore the automatic width.

On **New Tab**, use **Search files or enter a URL** to find a project file or open a website. Shortcuts lead to **Changes**, **Terminal**, **Files** and **Web**. Choose **Web** to focus the field for a URL or web search. The browser toolbar appears on web pages.

Click **Expand Panel** next to the **+** to fill the Helix window. **Restore Panel** brings back the chat and the previous panel width. To use the entire screen, also click the green macOS window button. **Hide Panel** keeps the tabs and pauses their media. Opening a tab for an agent leaves the current application in front.

Helix keeps up to 12 recently used manual pages live, or six under memory pressure. Older tabs stay in the strip. Selecting one can reload its page with WebKit’s navigation history and scroll position. Script state can change after a reload. Task tabs, login popups, downloads and pages with detected edits stay live even above the limit.

Press ⌘L to enter a web address or search phrase. Helix sends search text to Google only when you press Return. You can also open a source link from chat. Press ⌘W while editing the address or using the page to close the selected browser tab.

Sign in directly on the site if needed. WebKit keeps cookies and website data in a [dedicated persistent data store](https://developer.apple.com/documentation/webkit/wkwebsitedatastore). The app does not import another browser’s profile. **Clear Browser Data** in Settings closes Helix tabs and clears this store, including sign-ins. It leaves chat history and other browser profiles intact.

### Inspect a web page

Click **DevTools** beside the address or press ⌥⌘I. The drawer works in the workspace and in **Astra’s Browser**. Opening it on an active task page hands control to you.

- **Console** shows messages, uncaught errors and rejected promises. Filter by level, clear messages or enter JavaScript and press Return. Expressions run in the current page and can change it.
- **Network** lists the page’s fetch and XMLHttpRequest calls. Expand a row for the method, address, status, duration, script-visible headers and body previews. Streaming and binary bodies may have a partial preview or none.
- **Elements** lets you pick a page element without activating it. Check its tag, classes, attributes, bounds and computed styles. Press Esc to cancel.
- **Viewport** switches between **Responsive**, **Desktop** (1440 × 900) and **Mobile** (390 × 844). The preview fits the panel while the page lays out at the selected size. This tests layout with the same Mac browser and input devices.

The main document keeps the latest 500 messages and 200 requests in memory, even with the drawer closed. A fresh load starts a new history. Network previews can include private data supplied by a page. For developer tools such as the JavaScript debugger, click **Safari Web Inspector** for [instructions to inspect Helix from Safari’s Develop menu](https://webkit.org/blog/13936/enabling-the-inspection-of-web-content-in-apps/).

### Watch Astra

Choose **View → Watch Browser** to open **Astra’s Browser** before or during a task. While a task has tabs you can also click the eye in the chat. Move the window to another desktop in Mission Control and switch Spaces whenever you want to watch. The window stays in place between tasks.

To keep tasks quiet, turn on **View → Pause Media in Astra’s Browser**. This pauses audio and video in all of Astra’s tabs, including new tabs and popups. Helix remembers the setting across restarts. Turn it off to allow playback again. A site may need another click on Play. Your own browser panel and other apps keep their sound.

The first task tab starts out of sight unless you opened that window. Helix can work while it is covered, minimized or hidden. Close the window or press ⌘W to hide it. The × on a tab closes just that page. Quitting the interface ends browser input.

A pointer in the theme’s accent color marks where Astra clicks or focuses a field. A ring marks a click. This overlay takes no input and stays out of browser snapshots. Your mouse stays free. Typing in chat, opening a document or using your own browser panel leaves Astra’s page alone. Interacting with the task page yourself pauses control. Use **Resume Control** when you’re done.

### Page actions

Call `screen` with `{"surface":"browser","action":"help"}` for browser controls before opening a tab. Use `mac` or `personal` for the other surfaces.

The agent can follow links and redirects across sites. Helix reports the destination site and associates each page’s controls with its current document. The agent can read the top-level page, click, edit fields including `contenteditable` regions, scroll and take a snapshot of the page or an area. Ordinary page scripts and network requests run under WebKit’s site security model.

WebKit loads the DOM adapter once per document in an isolated world for agent tabs. It omits protected values and gives no action IDs to protected or disabled controls. The protection covers passwords, masked text and fields marked for passwords, one-time codes, card numbers or security codes, including grouped autocomplete fields. If a field changes or a submit button points to a different destination, read the page again before acting. Helix checks visible parts of wrapped or partly covered controls. A point on a nested button belongs to that button. A snapshot shows the rendered page with WebKit’s own password masking. It can include embedded frames and any other visible information. A page’s JavaScript links run in the browser. Clicking a mail or phone link explicitly opens the system handler for that address. A redirect or an automatic click from the page cannot launch that handler.

Use `navigate` with a tab and URL to open another site in place. Use `reload` to refresh the selected page. Both return the destination origin and loading status, as `open` does. A reload may repeat a form submission.

Use `status` for the loading state, selection, visibility and media pause. A status check alone is passive. With `observe`, a selected, loaded tab can also return a read or snapshot. Helix skips the view while loading. For an unselected loaded tab it returns the status and an `observation_error` without switching tabs.

To see the page in the same tool response, add `"observe":"read"` or `"observe":"snapshot"` to `open`, `navigate`, `reload`, `select`, `click`, `type`, `fill`, `key`, `move`, `scroll` or `drag`. The result includes the usual read or snapshot fields. A snapshot can take `rect`, `format` and `compare`. A read replaces the previous set of element IDs. Omit `observe` while using the other IDs in a form.

For DevTools actions, use the selected, loaded Helix tab. The shared Chrome tab has its own controls.

```js
const page = {surface: "browser", tab};
print(screen({...page, action: "console", level: "error", limit: 5}));
print(screen({...page, action: "network", status: 404, url_contains: "/api/"}));
print(screen({...page, action: "inspect", selector: "main button"}));
return screen({...page, action: "viewport", preset: "mobile", observe: "snapshot"});
```

`console` returns `entries`. The optional level is `log`, `info`, `warn` or `error`. `network` returns `requests` and accepts a numeric HTTP `status` and a substring in `url_contains`. Both accept `limit` for the latest matches. Add `clear: true` to remove the returned rows from this document’s buffer.

`inspect` returns `elements` with text, attributes, a rectangle in CSS pixels, computed styles and the inferred accessibility role and name. Pass a CSS `selector` (first 20 matches by default, adjustable with `limit`) or a fresh `element` ID from a read or snapshot. Inspection leaves the control in place.

`viewport` accepts `preset` values `mobile`, `desktop` and `reset`, or a positive whole `width` and `height` in points. Add `observe` for the new view. With a snapshot, `viewport` gives the page size in points and the top-level `width` and `height` describe the image in pixels. Get fresh IDs and coordinates after a resize.

The service confirms the action before requesting the observation. It skips the observation on a failed action, a download or a page still loading. By default, when you request an observation with `click` or `key`, Helix waits 180 ms for short transitions or form responses without holding up other tabs. Slower requests can still be in progress. An `observation_error` means the follow-up failed. Check the tab before retrying any input.

Pass a fresh `elements[].id` as `element`. Helix also accepts `id` for element actions and rejects conflicting handles. A matching `type` replaces the field’s value and consumes its ID. Other unchanged fields and buttons from the same read remain usable once each. Helix rechecks the original element, its value and the destination before acting. After a click, scroll or navigation, use fresh IDs. Immediately after clicking an editable field, `type` with just `text` inserts at the caret if the same field still has focus.

With `observe:"snapshot"`, a full image after `open`, `navigate`, `reload`, `click`, `move` or `drag` can include fresh IDs for visible, empty text fields in `elements`. This lets Astra answer a visual question in the next call. Crops, comparisons and clicks that bind the caret skip this step. Use `read` for the full set of controls.

If a long form is truncated, scroll to the section you need and read it again. Helix prioritizes controls in the viewport when it cannot include all of them.

For a dropdown, `read` includes `options` with each value, its label when different, its group when present and a disabled flag when needed. If an earlier edit changes the choices, read again before selecting. For custom controls look for `checked`, `pressed`, `selected` and `expanded`. Check `options_truncated` for long lists. Use `type` with the option value as `text`. The Helix browser also accepts `select` with `element` and `value` for a dropdown. With just a tab, `select` switches pages.

Use `fill` for several fields from the same read. Pass `fields` in order, with one `{element, text}` pair per field. The service records each `type` separately. It stops at the first rejection or mismatch, leaving earlier edits in place. The `filled` count covers the values matched at input time. Use `observe:"read"` to check the result, then submit separately. On failure read again before continuing. A site can save changes as you type. Helix checks that the browser accepts a number, date or time before replacing an existing value. It rejects an invalid entry that would clear the field.

For a tooltip or hover menu use `move` (also accepted as `hover`) with `x` and `y` in viewport points. It moves the page pointer without a click or a change to the Mac pointer. Add `observe` for a fresh view and `settle_ms` for a delayed effect. Moving can change the controls on the page, so get fresh IDs before acting.

For a canvas or a control without an ID, use `click` with `x` and `y` or `drag` with a `path` of two or more points. For a straight drag, you can pass `from` and `to` as `{x, y}` points instead. An explicit `path` takes precedence. WebKit receives the gesture directly. Left is the default button. A single coordinate click with `button: "right"` opens a page-defined context menu when the page provides one. Helix cancels the native menu for this event, including in frames. Pages can see that the default was prevented. Use the left button for holds and drags. Coordinate gestures accept the same modifiers as `key`. In macOS a Control-click may request a context menu. Helix supplies the held-button state on matching events in the main document. Verify the result before repeating posted input.

In both the built-in browser and shared Chrome, a click by element ID is one plain left click. Helix rejects other buttons, modifiers, multiple clicks and holds on an ID before dispatch. For a right click, modifiers or a hold, use coordinates without an element ID in the built-in browser.

```js
const page = {surface: "browser", tab};
print(screen({...page, action: "move", x: 60, y: 90, observe: "snapshot"}));
screen({...page, action: "click", x: 60, y: 90, button: "right"});
screen({...page, action: "click", x: 160, y: 90, modifiers: ["shift"]});
screen({...page, action: "drag", path: [{x: 80, y: 110}, {x: 160, y: 240}]});
return screen({...page, action: "read"});
```

Coordinates are in points from the viewport’s top left. For a cropped snapshot, use `rect.x + pixelX / scale_x` and `rect.y + pixelY / scale_y`. After a resize or a page change, capture again. To skip a repeated image, use [snapshot comparison](#snapshot-comparison).

To scroll a panel inside the Helix page, pass `x` and `y` over it and a distance `dy` (positive down) or `dx` (positive right). Check `scroll.moved` to see whether the target moved. At a panel edge Helix leaves the outer page in place. Without a point, `dy` scrolls the page.

For a visible canvas or iframe, `read` returns a `regions` entry with its kind, label and rectangle clipped to the viewport. Pass that `rect` to `snapshot` to inspect a small drawing or embedded widget at full detail. A region has no action ID. The adapter reads the surrounding document only.

When WebKit pauses animation in a hidden task tab, `read` and `snapshot` advance one pending animation frame in the main document. Helix wraps `requestAnimationFrame` and its cancellation function on task pages. It samples CSS transitions and finite CSS animations after clicks and on observations. If a running effect and its document clock both freeze, Helix advances the effect by elapsed time at its existing playback rate. Visible pages use WebKit’s clock. A timed key or pointer hold also advances pending frames during input. Idle tabs use no extra timer. Sites that stop their own work when hidden can still pause. In Code Mode, use `sleep(ms)` between short checks and set a deadline.

Use `settle_ms` on a browser `read`, `snapshot`, `sample` or an action with `observe` when a transition needs several frames. Helix advances pending frames in the selected page during the delay and returns only the final view. An explicit delay replaces the default 180 ms wait after clicks and keys. Use zero for an immediate check. Other screen actions wait for the observation to finish. A change of page or control interrupts the wait. Keep the delay below the 120-second response timeout.

```json
{"surface":"browser","tab":"…","action":"click","element":"…","observe":"read","settle_ms":400}
```

Use `key` for a native keystroke in the selected tab. For example, `{"surface":"browser","action":"key","tab":"…","key":"enter","modifiers":["shift"]}` sends ⇧Return to the focused page control. A fresh `element` ID can focus a specific control first. Unhandled page shortcuts stay out of the composer and the app’s menus.

For a control that checks which keys are down on each animation frame, add `duration_ms`. To press several keys at once, use `keys` instead of `key`. This holds two arrows together for 650 ms, releases them in reverse order and returns an image.

```json
{"surface":"browser","tab":"…","action":"key","keys":["ArrowUp","ArrowLeft"],"duration_ms":650,"observe":"snapshot"}
```

For `drag`, an optional `duration_ms` spreads the path points over the requested time. A single key without a duration still taps once. For a long press on a page, use `click` with `x`, `y` and `duration_ms`. Keep the duration below the service’s 120-second response timeout. Helix releases held input when interrupted. Check what the page received before retrying.

Use `js` to run an async function in the page’s own JavaScript environment. It can read and change the signed-in site with the same access as its scripts. Put the function body in `script` and pass JSON values through `args`. The return value appears in `result`. Use a new `read` for element IDs after a script.

```json
{"surface":"browser","action":"js","tab":"…","args":{"selector":"h1"},"script":"return document.querySelector(args.selector)?.textContent;"}
```

For cancellable work, pass the supplied `signal` to `fetch` and check `signal.aborted` before later changes. Taking control signals cancellation and stops waiting for the result. A script that ignores the signal may continue. Check the page before repeating an interrupted action.

Browser file selection and saving use native pickers. On a hidden page, `upload` requests user help. If Helix cannot show a Save dialog, check `file_status` in the `status` result for how to retry. Use **Watch Browser** and switch to the viewer’s Space before choosing a file. If you confirm **Replace** in the save panel, Helix keeps the original file until the download finishes. Cancelling or failing the download leaves the original intact. For unattended downloads, use a [background command](../../docs/runtime.md#downloads).

## Share one Chrome tab

1. Keep the built app at a stable location. Open **Set up Helix → Chrome tabs** or **Settings → Browser & Mac → Chrome tabs**, then choose **Set Up Chrome…** and register the helper. This writes the [per-user native messaging manifest](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging) at `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/org.helix.desktop.tab.json`.
2. Click **Show Extension Folder**. In Google Chrome open `chrome://extensions`, enable Developer mode, choose **Load unpacked**, then select the bundled `Contents/Resources/HelixTab` directory. A managed Chrome installation can disallow unpacked extensions.
3. Reload the unpacked extension after updating Helix. Version 1.2 keeps the permissions introduced in 1.1. Access to HTTP and HTTPS sites lets a shared tab follow links and redirects across domains. Chrome may ask you to accept the expanded access when upgrading from an older version. With [activeTab](https://developer.chrome.com/docs/extensions/develop/concepts/activeTab) alone, Chrome can revoke access after a cross-site navigation.
4. Click **Helix for one tab** on the loaded tab you intend to share. The extension runs the page adapter only on the shared tab. The current site appears in Settings. The agent can read, click, fill and scroll this tab. A brief pointer shows the target. Keep the shared tab selected in its own window. You can work in another Chrome window or Space. If Chrome suspends or discards the page, return to it and read again. Use the built-in browser for file pickers or snapshots.
5. Click the extension again, switch to another tab in that window, close the tab or use **Disconnect Tab** to end sharing. A new attachment has a new lease, even for the same tab ID. To remove the integration, choose **Remove Chrome Helper**, then remove the extension in Chrome. Do this before moving the app. Helix preserves any manifest whose content differs from its registration.

The host checks the extension origin and signed Google Chrome parent. The private Unix socket verifies user IDs, peer audit tokens and the code identities in the running bundle. The browser can return a reply to a pending request and cannot send service commands. The initial target is standard Google Chrome on macOS. Other Chromium builds require separate host registration and identity checks.

## Mac controls

Inspect **Mac control** in **Set up Helix** or **Settings → Browser & Mac**. [Screen Recording](https://developer.apple.com/documentation/screencapturekit) alone allows snapshots of other apps. [Accessibility](https://developer.apple.com/documentation/applicationservices/axuielement) allows reading controls and sending input. Opening the pane, focusing Helix and calling `status` use a [passive macOS check](https://developer.apple.com/forums/thread/839069). The pane checks again briefly after activation in case a setting is still taking effect.

After you open Screen Recording from Helix and return, Helix checks once with [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/scshareablecontent). **Verify Access** rechecks both permissions even if the earlier result was positive. Both checks ask whether another app’s window is available, without taking a snapshot. macOS may ask for permission. An actual snapshot also updates the status. A visible Helix window alone does not establish access.

**Allowed** means the passive check succeeded. **Verified** means ScreenCaptureKit could see an eligible window, even if the passive result stayed negative. This evidence lasts only for the running interface. A changed passive result or an actual refusal supersedes it. **Access denied** means macOS declined the request. **Check failed** means the check returned a different error. If macOS asks for a restart, **Restart Helix** reopens the interface with the current drafts.

If the switch is on but Helix still reports no access, macOS may have saved the permission for a different build. [Ad hoc signatures](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) change when the code changes, even at the same path. For frequent local updates, [use Apple Development signing](../../desktop/README.md#signing-and-background-work). After switching signatures, check access once for the installed copy.

1. Choose **Show in Finder** to locate the running copy. The installed app is normally `~/Applications/Helix.app`. The test app is **Helix Fixture**.
2. Choose **Open Settings…** for the affected permission. On macOS 27.0.1, Accessibility opens **Device Control and Data Access** and Screen Recording opens **Screen & System Audio Recording**.
3. Use **+** to add the running copy. If an entry for an older build at that path is still on, remove that entry with **−** and add the current app again. Control-click an entry and choose **Show in Finder** to check its path. Only change the affected Helix entry.
4. Return to Helix and choose **Verify Access**. Restart the interface if macOS requests it.

On an unlocked Mac, `status` identifies the foreground app. Use `{"surface":"mac","action":"focus","bundle":"com.apple.TextEdit"}` to bring a running app forward. Use `activate` if Helix should also open the app when it is closed. If AppKit declines activation of a running app and Helix has Accessibility access, Helix asks Accessibility to bring the same process forward. Both actions verify the foreground process and clear earlier selections. Other Mac actions never switch apps. If focus fails or another app is in front, Helix reports `requested_bundle` and, when available, `foreground_bundle` as observed at the time of the error. Stop dependent steps, check `status` and focus the intended app before reading its window again. A failed foreground check invalidates earlier element IDs.

Native Mac input requires the intended app in front. Helix shows a short click marker on that window when it can verify the location. It takes no focus or clicks and disappears when the target app or Space changes. For work alongside other apps, use a task tab or a shared Chrome tab.

To see the resulting window in one call, add `"observe":"read"` or `"observe":"snapshot"` to `focus`, `activate`, `type`, `click`, `key` or `scroll`. For example, `{"surface":"mac","action":"focus","bundle":"com.apple.TextEdit","observe":"read"}` brings a running TextEdit forward and returns fresh controls. The follow-up checks the requested app again. If a different app has taken focus, Helix leaves it in front and reports `observation_error` alongside the input receipt. Check the result before repeating an action. Clicks and keys with an observation include a short wait for the new view.

Use `fill` on a Mac form to replace several text fields from one `read`. Pass the foreground `bundle` and `fields` in order, each with an `element` ID and `text`. Helix checks the window and field before changing focus and checks again before writing. If the app moves focus elsewhere or changes the next field, the batch stops. Check `filled` and read the form again. Earlier changes can already be saved. Press any submit button separately.

In Code Mode, `screen(args)` throws on a failed action. The error carries the original reply in `error.result`, including `outcome_unknown` when the operation may already have taken effect. Verify that outcome before retrying.

A `read` returns accessibility controls, with one-use IDs and coordinates for interactive elements. Helix verifies the app, window, focus, element and prior value before using an ID. To replace a focused text field, use `type` with `element` and `text`. Helix also accepts `set_value` with `element` and a string `value`. This spelling always requires an ID. Unchanged IDs remain available after an exact field replacement or a successful `snapshot` or `sample` in the same app and window with the expected focus. A field without an accessible label can show its placeholder. Moving focus can trigger validation or autosave in the app. A failed capture clears the IDs. Helix checks the actual field again at input time. A checkbox or radio button reports its numeric state as a string when the app supplies one. Changing the state invalidates the ID. A value longer than 1,024 characters comes with `truncated` and its full `length`, and typing into its ID replaces all of it. The reply itself has `truncated` when the scan ran out of time or part of the window did not answer. A click or scroll can target a point inside the window. For example, `{"surface":"mac","action":"scroll","bundle":"com.apple.TextEdit","x":120,"y":180,"dy":300}` scrolls down 300 points at the indicated position. Positive `dx` scrolls right. With the element ID of a scroll area, `dy` is the same distance in points. Keyboard shortcuts and Unicode text go to the foreground process. Helix uses [window numbers](https://developer.apple.com/documentation/appkit/nsevent/windownumber) to route mouse and wheel events. A posted event confirms dispatch. Read the result to check how the app handled it.

If you already know the window coordinates, use `{"surface":"mac","action":"inspect","bundle":"com.apple.TextEdit","x":120,"y":180}` to get a single entry in `elements`. The point is relative to the window’s top left. Helix checks the control under that point again before using its ID. Protected fields and their children have no ID or value. If the app can’t identify a control at that point, use `read` for the whole window.

Snapshots use the [front-to-back order of visible windows](https://developer.apple.com/documentation/coregraphics/cgwindowlistoption/optiononscreenonly) to find the frontmost regular window of the requested active app. If the app has only floating panels, Helix captures the frontmost one. If ScreenCaptureKit omits the selected window, Helix checks the list once more after 50 ms while the same window remains in front. It checks the app, window ID and frame again before returning the image. The next coordinate click or scroll uses that same window ID after revalidation, even when another panel has the same bounds. Native secure fields retain the app’s own display masking. Their values are omitted from the accessibility response. Coordinates and crop dimensions are in points relative to the window’s top left. Helix scales an image only if it would overflow the 16 MiB message after base64 encoding. The result reports pixels per point along each axis in `scale_x` and `scale_y`.

## Snapshot comparison

In foreground Code Mode, use `return screen({...page, action: "snapshot"})` or `print(frame)` with the original snapshot result to show the image to Astra. Stringifying the object sends text. Background jobs return text.

For a quick overview on a Retina display, pass `"resolution":"points"` to a Helix browser snapshot or an action with `"observe":"snapshot"`. WebKit renders about one pixel per point. The smaller image can lose fine detail. Coordinates and crops still use the original viewport. Check `scale_x` and `scale_y` in the reply. Omit `resolution` or use `"native"` for the normal display resolution. A color sample always uses native rendering.

The built-in browser and Mac return PNG by default. Use `"format":"jpeg"` for large photos and `"format":"png"` for small text or precise colors. JPEG uses ImageIO quality 0.9 and can lose fine detail. Both formats use the same point coordinates and report their actual dimensions and MIME type.

Use `sample` to check several known positions in a single frame. It works in the Helix browser and on the foreground Mac window with the same access and coordinate system as `snapshot`. This Code Mode example uses an open tab.

```js
const points = [{x: 60, y: 90}, {x: 160, y: 90}];
return screen({surface: "browser", action: "sample", tab, points}).rgb;
```

The result contains one `[red, green, blue]` triple per point in the same order. Components are sRGB integers from 0 to 255. Helix captures the bounding rectangle and returns only the colors. It skips image encoding and leaves the comparison ID intact. In a polling loop, use `sleep(ms)` between checks when the target stays the same. Use a fresh snapshot to locate the points again after a layout change.

Astra can [omit older screenshot groups](../../crates/memory/README.md) from the current run with a single memory edit. The newest groups it selects stay visible. Helix retains every original image, action and receipt.

To watch a known area, add `"compare":"start"` to a Mac or built-in browser snapshot. Send the returned `snapshot_id` as `compare` on the next snapshot of that area. Helix still captures each frame. If the target, area, requested format and original bitmap match, the response contains `unchanged: true` and the same ID. Otherwise it contains a new image. Switching between PNG and JPEG also returns a new image. Use the most recent ID or omit `compare` to always receive the image. If the source bitmap cannot be compared, Helix sends the image. Helix retains a digest and geometry for the most recent comparison on each task tab and one for the Mac. A handoff invalidates the baseline. Comparisons save encoding and transfer work on static screens and add a pixel scan on changing ones.

## Checks

Run from the repository root. The window and Mac form checks need an unlocked desktop. On a locked desktop the WebKit check verifies that control reports the lock without persisting a manual pause. Test builds restrict agent-opened pages to loopback and Mac actions to the temporary fixture bundle family. None of these commands installs the Chrome integration, requests new permissions or uses a live account.

| Command | Evidence |
| --- | --- |
| `python3 macos/Browser/Tests/check.py --access` | Simulated passive checks and ScreenCaptureKit responses. Covers a missing window on the first lookup, one-pixel changes and comparison reset, screen-only access, changed windows, late updates, mismatched results, refusal, revocation and Helix-only windows. Add `--preview` to render the panel with synthetic permissions. |
| `python3 macos/Browser/Tests/check.py` | Real WebKit login across two processes, editable content, disabled fieldsets, stale handles after text or form destination changes, a snapshot with a password field and iframe, JavaScript links, cross-site navigation and redirects on loopback. A test handler receives explicit mail and phone clicks. A hidden AppKit window checks address and page focus, the DevTools console, fetch and XHR previews, element inspection and CSS dimensions at each viewport size. Local fixtures verify search encoding without sending a query, idle handoff and file replacement with simulated transfers. Peer identity and framed native messaging use a local signed test peer. The temporary data store is removed. |
| `python3 macos/Browser/Tests/check.py --window` | Uses a temporary window behind other windows on loopback content. Checks hover without pressing, secondary and modified clicks, background drags, native keys, one-pixel changes, stale coordinates, scripts, cancellation, a popup, tab ownership, hidden downloads, draft focus, Esc, ⌘., manual handoff and clearing an ephemeral profile. A test delegate rejects the real WebKit file picker request before choosing any file. |
| `python3 macos/Browser/Tests/check.py --window --load` | Builds an optimized window fixture and measures three batches of 300 reads on the same local page after 12 warmup reads. Reports broker change notifications, client CPU time and elapsed time. Four batches of 30 snapshots compare static and moving frames with and without pixel comparison. Client CPU excludes WebKit subprocesses. Notifications indicate SwiftUI invalidations. GPU time and actual frame counts are unmeasured. |
| `python3 macos/Browser/Tests/check.py --mac` | Briefly opens a disposable AppKit form. With existing Accessibility access the adapter recovers from a simulated AppKit refusal by bringing the form forward through Accessibility, checks both app identifiers after a failed focus, changes a value, rejects stale input after an inactive app check, checkbox change or window change, targets a wheel event, clicks the intended field, selects its contents with ⌘A, types Unicode and stops on handoff. Without access the check reports the block. Add `--capture-fixture` where Screen Recording is already allowed to test an edit after a JPEG capture and verify the position of the scroll target in a 200 × 60 crop from a window with over 320 controls. |
| `node macos/Browser/Tests/extension.mjs` | Runs the extension worker against simulated Chrome events. Checks the selected tab, a different origin, disconnect and revocation. |

A live personal Chrome attachment, the installed app’s own macOS grants, and actual file selection or saving require separate checks. The isolated runner’s permissions do not establish the installed app’s permissions.

## Live Astra checks

Run one of the following from the repository root with the installed Helix interface running, signed in and the Mac unlocked. Each command starts one ordinary chat without a project, using GPT-6.3 Astra at high effort on your ChatGPT plan. It tests the installed build, which can differ from the checkout. The chat stays in Helix. Interrupting the terminal ends the local server but does not cancel the chat.

```sh
/usr/bin/python3 -B macos/Browser/Tests/live.py form
/usr/bin/python3 -B macos/Browser/Tests/live.py canvas
/usr/bin/python3 -B macos/Browser/Tests/live.py signals
/usr/bin/python3 -B macos/Browser/Tests/live.py steering
```

The [runner](Tests/live.py) serves sample data on loopback. The form asks Astra to select a tour by time and capacity. The canvas draws on its first animation frame with randomized start and drop positions. The indicator check requires four hits on different beats as a light moves every 700 ms. Calibration checks that two arrow keys stay down together across animation frames for at least half a second and both come back up. The server checks the submitted data, counts saves and issues a new receipt. Passing requires one correct save, a completed chat and the matching number in the answer. `hidden` reports page visibility at submission. A passing result can still include tool retries. Check the chat activity for failed steps.

An optional task loads [Cloudflare’s interactive test widget](https://developers.cloudflare.com/turnstile/troubleshooting/testing/) from `challenges.cloudflare.com`. Run `/usr/bin/python3 -B macos/Browser/Tests/live.py turnstile` to authorize Astra to use the widget in this demo. The page enables Continue on the success callback and submits only local test state. This exercises the browser interaction. It cannot establish whether a production site would grant access.

For a **foreground Mac check**, run `/usr/bin/python3 -B macos/Browser/Tests/live.py mac` when you can leave the keyboard and mouse alone. This requires Accessibility for the installed Helix app. The runner builds a temporary AppKit form with a unique bundle ID. It asks Astra to focus that form, replace a field, press Preview once and return the code. The form checks the value and counts presses. Only one valid press with a matching code passes. The runner closes the form after the chat finishes. Use `mac-fields` instead of `mac` for three prefilled text fields and the same single Preview check.
