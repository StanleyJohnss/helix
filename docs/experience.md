# Chat and interactive replies

[Instrument](design/instrument/CONCEPT.md) sets the visual direction. The interface is in English and conversations follow the user’s language. Keep interactions familiar, use space efficiently and make the hierarchy easy to scan. Helix has its own code, name and logo. The logo, Coil, is a four-color spiral.

Each subagent has a name and a 16-point emblem. In the default theme, Astra uses sky blue. Agents get cobalt, iris, rose and moss in launch order and keep their color throughout the app. Commands use neutral colors. The status symbol shows the state separately from the emblem, so you can follow an agent in grayscale or with Reduce Motion on.

| Symbol | State |
|---|---|
| Gray Helix coil | Thinking |
| Gray cube | Working or writing |
| Moon with Zs | Waiting |
| Two bars | Paused |
| Green checkered flag | Done |
| Square inside a circle | Stopped |
| Amber slashed circle | Interrupted |
| Red warning triangle | Failed |
| Three dots | Queued or reconnecting |
| Amber dot | Needs an answer |

Reduce Motion stops rotation. The canvas fills the window. A line separates the sidebar and side panel from the conversation.

## Chats and projects

**New Chat** or ⌘N opens a local draft. The first successful send creates the chat. Reopening a draft for the same project preserves your text. Click **Choose project** or press ⇧⌘P to select a project. Before sending, click **×** to detach the draft. After sending, click the chat title to choose a folder or **Unlink Project**. To start another chat in a project, click **+** beside its name in the sidebar.

On a new installation the daily card starts hidden. Choose **View → Daily Card** to show it. **Settings → Appearance** contains **Workflow Suggestions** and **Daily tip from your chats**.

### Organize the sidebar

Press ⌘B to show or hide the sidebar. When hidden, hover over the left edge or sidebar button to open it over the chat. Move away to close it, or click the sidebar button to pin it. Drag its edge to set the width between 220 and 380 points. Helix remembers your choice and starts at 264 points. The icons at the top open search, schedules and the archive. The search field takes the place of **New Chat** while you search.

Your own sections appear first by default, followed by **Needs You**, **Pinned**, **Projects** and **Chats**. Empty **Needs You** and **Pinned** groups stay hidden. Drag a heading onto another heading to reorder the groups, or choose **Move Up** or **Move Down** from its shortcut menu. Click the dot beside a section name to choose a color or icon. Pick the same icon again to restore the dot. Use **Section Color** for a built-in group. **Customize Sidebar** lets you hide groups, add **Running** and switch to compact rows.

Use **Add Section** to group chats by topic across projects. Drag a chat into a section or choose **Move to Section**. The **+** beside a section starts a new chat there. Use the section’s shortcut menu to rename or remove it. Removing a section keeps its chats.

Chats with unanswered questions move temporarily to **Needs You**. If you hide that group, chats stay in their usual places. After the last answer, pinned chats return to **Pinned** and the rest return to their section, project or **Chats**.

Hover over a chat to reveal **…**. Use the shortcut menu to pin, unpin or rename a chat. An archive button appears beside the menu when the chat is idle and has no pending requests. Click **Undo** immediately after archiving, or open the archive to the right of **Schedules** and choose **Unarchive Chat**. Helix restores the pin, section and project. A new run also brings the chat back automatically. Search includes archived chats.

### Find a chat or command

| Shortcut | Action |
|---|---|
| ⌘K or ⌘F | Find chats even when the sidebar is hidden. |
| ⇧⌘K | Open **Quick Open** to search chats, agents, commands and saved prompts. |
| ⌘1 | Return to the last chat. |
| ⌘2 | Open **Schedules**. |
| ⌘3 | Visit the next chat waiting for an answer, even when **Needs You** is hidden. |
| ⌘4 | Switch between the archive and the regular chat list. |
| `/` at the start of a line | Open [commands and saved prompts](design/commands/README.md). |

**Quick Entry…** in the File menu or the menu bar starts a chat without opening the window. Choose a shortcut for it in **Settings → Background** to use it from any app. Drop or paste files and images, then choose a project. Click the model beside Send to choose the model, reasoning effort and any available speed for this chat. Return sends and ⇧Return adds a line. Esc closes the panel and keeps the draft and its choices. The next message after a successful send starts with your defaults.

Each group, section and project folder collapses independently. Search matches chat, section and project names and temporarily expands matches. A chat shown outside its project folder carries the project name.

The indicator to the left of the chat title shows a strand and dots for active agents, or a wake time for a waiting chat. An amber dot marks an unanswered question. A dot in the accent color marks an unread result and disappears when you open the chat. Helix counts a chat in the foreground as read immediately.

### Inspect activity

Click the activity button at the top right to open **Activity**, **Changes** (in a project) and **Memory**. Hide or reorder tabs as needed. Each chat remembers its last tab. Drag the divider to resize the panel, even when it overlays the conversation. The minimum is 320 points. A split keeps at least 424 points for chat. In a narrow window the panel can cover all but 48 points of the available space. Helix remembers the width you chose when you widen the window again. Double-click the divider to restore 376 points.

When a task edits files, **Edited N files** shows the total lines added and removed and previews up to three paths. Click a file to read its diff or choose **View changes** for the whole task. [Undo](../macos/UI/README.md#working-copies-and-changes) saves a safety snapshot and reverses the task’s changes without rewinding the conversation. Review any files Helix leaves in conflict.

**Changes** opens **Git** for repositories edited in place and for chat worktrees. **Task** shows the recorded edits even in a folder without Git. A separate working copy opens in **Review**, where you can apply selected files. In a worktree, **Review** compares the checkout with its starting commit.

**Activity** lists the current chat’s active tasks, including downloads, followed by up to 20 recent subagent results and 20 recent command results. During a timed wait, **Wake** ends the wait. Stop an agent or a managed command from its row or detail view. Other work continues.

The lead model picks a short English name such as **Scout**. The task title stays in the chat’s language. Each time an agent starts, Helix uses its run ID to pick one of the unused emblems in the chat. After all 20 have appeared, the full set is available again. Reopening a chat or loading older messages preserves each assignment. If the model omitted the name or the run predates names, Helix uses the English name of the emblem. Mobile Remote shows the same name.

The chat card shows the emblem, name, task title and optional role. The status symbol sits beside the elapsed time. The second line shows the current action, then a preview of the result. Click the card or the result row to read the full assignment, messages, actions and reply. Jump to the latest message from the footer. Click **‹ Activity** or press Esc to return to your place in the list. The header and content move together, or switch immediately with Reduce Motion. Activity can stay open below the current Workspace tab.

In the [native SwiftUI and AppKit window](../macos/UI/README.md), progress updates line up with the final reply. Messages you add during the turn show their send time. Actions sit slightly to the right. Step and group icons stay still while they run. A single step keeps its label, search query or command preview. A group shows the latest action Astra named and a count, such as `Checking the build · 4 steps`. Without a label, Helix uses a public reasoning heading or lists the kinds of work. A count such as `1 failed` appears in plain text on the right. Expand the group to inspect each step. The same grouping keeps long subagent transcripts readable. A failed command shows its exit code until you open it. Click a command to see **Shell**, the original command, its output and exit status in the conversation. Large logs link to the saved source. Click an agent’s name to see its conversation and result.

Expand a search or its linked summary in the turn history. Searches and commands can share a group. Each query expands to show the links it returned. When you expand a search, Helix shows cached icons immediately. Otherwise it requests `/favicon.ico` from each visible site and also tries `/favicon.png` if the first request fails or takes longer than 400 ms. The first usable icon wins. The site sees your IP address. Helix omits cookies, the page path and the search query. Icons stay in memory. A letter or globe appears if the icon fails to load. Citations stay beside the claims they support even when the provider omits the connection to a specific query.

### Workspace

Press ⇧⌘B to open [Workspace](../macos/Workspace/README.md) on the right. A new tab starts with **Search files or enter a URL** and four shortcuts for **Changes**, **Terminal**, **Files** and **Web**. Only web pages show the address bar. Press ⌥⌘J on a web page to open [DevTools](../macos/Browser/README.md#inspect-a-web-page).

The search field looks in the chat’s working folder and linked folders. A file link in chat reuses an open tab and highlights the requested lines. A terminal starts in the chat’s working folder and stays there when you switch chats. Closing a terminal ends its attached commands. Hide the panel to keep them running.

### Questions, context and usage

An open question shares the composer’s frame and controls. It replaces the message field unless you’re already writing. The stop button, context gauge and current model stay visible. Collapse the card to write a separate message. Helix keeps your message and pending answer separate.

When space is tight, **Usage** and **Context** shrink to icons. Both still open their details. The **Context** gauge beside the model shows how much of the context window is in use. Click it for the last request’s input token count, cached share, **Compact context** and **Working memory**.

Click [**Usage**](../macos/Settings/README.md#usage-limits) to the left of the gauge for plan limits, reset times and **Manage usage**. Below the limits, Helix shows token counts for the whole chat, the cached share of input and an estimated dollar value at standard API rates. **Details…** or ⇧⌘U opens a breakdown by task and agent.

### Choose a model and effort

Click the model to open the effort picker and a menu of models available to the current account. Use a labeled stop on the slider to choose a fixed effort. Turn on **Persistent** or drag past the right edge to activate it. A night sky opens from the knob. Turning **Persistent** off restores the previous effort.

The account catalog determines which speeds appear. One speed gets a switch. Several speeds appear as a choice between **Standard** and the catalog names. If none are available, the row stays hidden. Speed is disabled in Persistent. Agents inherit the task’s speed unless their [role file](../macos/UI/README.md#agent-types) specifies another. Helix shows only the effort levels, speeds and Persistent support available for the chosen model and plan. Opening the picker refreshes a catalog older than 15 minutes.

### Settings and interactive replies

Press ⌘, or click your name at the bottom of the sidebar and choose **Settings**. Settings takes the place of the chat in the main window. **Back** or Esc returns to the same chat. The account menu also shows the remaining allowance and appearance mode. An up arrow beside your name means an update is ready to install.

In **Settings → Appearance**, choose Instrument (the default), Gouache, Cyberpunk, Blueprint, Zine or Ledger. System, light and dark modes apply to all windows. Cyberpunk is dark only and Zine is light only. In **Settings → Instructions**, save shared rules with **Save** or ⌘S. Draft instructions survive switching sections and leaving Settings while the interface stays open.

[Interactive replies](../macos/Artifacts/README.md) support custom HTML, CSS, JavaScript and SVG pages. The embedded page adjusts its height to its content. **Expand** moves the same page to a larger window and preserves its state. Pages run in an isolated WebKit view and can save parameters for reopening. Native templates cover charts, diagrams, simulations and mockups. An [update](../crates/updater/README.md) restores the selected chat and drafts.

## macOS integration

- **Dock and menu bar.** Choose a [white](../assets/macos/Helix.icns) or [black](../assets/macos/helixCoilBlack.png) Coil background in **Settings → Appearance → Dock icon**. The choice stays on this Mac and applies in the Dock while Helix runs. Finder keeps the original white icon. The menu bar uses monochrome [helixTemplate.png](../assets/macos/helixTemplate.png) and [helixTemplate@2x.png](../assets/macos/helixTemplate@2x.png). Coil appears in color in the Dock and an empty chat. The sidebar header contains the hide button and shows Coil and the Helix name when the window controls leave room.
- **Background work.** The menu bar lists active chats and questions and opens the corresponding chat. Use **Schedules** to check the next run and any requested Mac wake. **Close** leaves the menu bar available. **Quit Interface** leaves the per-user service running. **Stop Helix Service…** explains the effect on current runs and schedules.
- **Layout.** Projects, chats and schedules are on the left. The conversation occupies the center, with a composer for attachments, model, mode and stop controls below. Open a source, file change, process, browser or expanded visualization as needed. Switching chats preserves the draft and scroll position.
- **Performance and accessibility.** Render only the visible rows of a long conversation plus a small buffer. The original proposal called for using [GPUI ListState](https://docs.rs/gpui/latest/gpui/struct.ListState.html) to test variable row heights. In the native window, check variable row heights, text selection, code copying, IME input, keyboard navigation, VoiceOver, light and dark modes, narrow windows and Reduce Motion.

## A single turn

During a task, Return and the send button use **Send at Best Moment** by default. Choose **Queue After Current Task** in **Settings → Overview → Chat** or press ⇧⌘Return to queue one message. **Stop** stays available beside the send button.

Questions and the wake control appear above the composer. **Sleeping** shows hours and minutes remaining, then minutes and seconds below one hour, then seconds alone in the final minute. When a task waits for a command or agent, the indicator shows the reason and a countdown if there is a deadline. While the indicator is above the composer, it replaces the status line in the chat. Groups of steps and any note about the next action stay in the chat.

Click the indicator for details and **Wake**. **Wake & Send** resumes the same task with a new message. Background commands keep running. The wake reason stays in the history.

The status line at the start of a turn shows elapsed time from the first full second. Shorter turns end with **Worked**, **Failed**, **Interrupted** or **Stopped**. Agent and command rows also omit durations under one second. **Thinking** covers request preparation, waiting for the model and its reasoning, also while something runs in the background. **Working** covers a tool call, search, command or subagent. **Writing a reply** and **Writing an update** cover streaming text. The turn’s steps start closed under the line. Click the line if it has a chevron to open the steps. Once Astra posts a progress update, the chat groups steps between updates. Each step stays in the same group from start to finish. Expand the group to follow a running command. A turn too long to load at once still shows your messages, its replies, errors and views; **Show earlier activity** loads the rest. Click the line to see task status when it has no chevron. Otherwise use the line’s shortcut menu. Reduce Motion keeps the coil and cube still.

Progress updates use the same text color as your messages and have equal spacing above and below. The timestamp and copy button appear only under the final reply. A public reasoning summary can appear inside a group of steps. Click its heading to read it. Private reasoning never reaches the interface.

Body text defaults to 14-point Inter. Choose the system font in **Settings → Appearance** or **View → Chat Font**. Use ⌘+ and ⌘− to adjust the size from 13 to 22 points and ⌘0 to reset it. Labels use Inter or the system font. Tables and body text use a minimum Inter weight of 400. Commands and code use a monospaced font.

Main and child conversations render Markdown headings, lists, tables, quotes, links and code blocks. Wide tables scroll independently. Code supports highlighting and line wrapping. A documentation lookup appears as one line with a file icon and topic name. Click it to read the saved text.

When a task succeeds, its steps and updates fold under **Worked for…**, even if you opened them while it ran. The reply stays visible. Click **Worked for…** to see the updates, then open a group to inspect its steps. A reply with no actions shows the time without anything to expand. The timestamp below a completed reply uses your Mac’s time zone. Hover for the date and seconds. Elapsed time measures wall-clock time, so overlapping steps count only once.

Show a result as soon as it is ready, even when monitoring continues. Keep pending requests, errors and ongoing work visible. Unread notifications open the relevant chat. Hide email details on the lock screen by default.

## Ask

Astra can ask one or more questions during a task. A question can offer alternatives, accept custom text or consist of a free-text field alone. Mark an option as recommended only when the agent explicitly identifies it. Click an option to select it or type a custom answer. When the question header has focus, 1–9 select the numbered options. **Next** and **Back** move through a group. **Send** submits your answers. Return confirms the current step. Switch requests with the arrows in the header.

```json
{
  "questions": [
    {"id": "range", "title": "Which period should I compare?", "options": ["Last 7 days", "Last 30 days"]},
    {"id": "focus", "title": "Anything to highlight?"}
  ]
}
```

1. The runtime saves the group, the `project/thread/run/question/item` association and the decision version. The tool immediately receives `accepted` and the question ID as a receipt. If the window is closed, restore the question on reopening and notify the owner when permitted.
2. **Write message** or Esc folds the card with its draft. **Answer question** reopens it. **Skip** explicitly leaves an empty item unanswered. **Skip and send** on the last item submits the group with earlier replies. Skipping never grants approval. Independent checks continue. For an optional clarification, the agent may make a reversible choice and state its assumption. Elapsed time never counts as consent. When permission, a recipient or a prerequisite is missing, only the dependent action waits.
3. Record the answer as a separate event and user message linked to the original question. In the chat, keep the prompt and reply together even with steps closed. Show **Skipped** beside each unanswered item. Deliver it at the next safe request boundary. Wake a waiting run once. If the answer changes the goal, advance the version, cancel obsolete intents and reconsider dependent results.
4. Repeated delivery has no additional effect. After cancellation or a superseding decision, show **No longer needed**. The user can carry a late answer into a new assignment. It never repeats a completed action. A child agent’s question in the main chat identifies its owner and routes the reply back to that agent.

## Interactive visualizations

Astra can embed a working chart, network diagram, simulation or interface mockup directly in a reply. Users can expand it, adjust parameters, revisit the reply and export the result. No extra panel opens by default.

| Object | Behavior to verify |
|---|---|
| Chart | Select a series and period, inspect exact values and read axis labels and units. Offer CSV for tabular data. |
| Diagram | Select a node to inspect its connections and details. Provide keyboard controls and a text description. |
| Simulation | Change a local parameter, repeat the experiment and reset the initial values. |
| Mockup | Buttons and fields change local state. No real order is placed or email sent. |

### Artifact contract

- **Identity.** Store the `artifact_id` reference and revision in the message. Include the type, title, entry point, resources, accessibility description, state version and supported export formats in the manifest. A bundle may contain HTML, SVG, CSS and JavaScript. Store large datasets separately from the reply text.
- **State.** Inline and expanded views share one state. Restore a compatible version on relaunch. Store local view settings separately from selections useful in a follow-up. Send interaction data to the model only when the user explicitly intends it. Filtering, zooming and playback run locally.
- **Isolation.** Treat generated code as untrusted. Use an isolated, unprivileged renderer with temporary storage and access only to bundled resources. Keep the working browser profile, direct network access, arbitrary files, shell, mail, native permissions and secrets out of reach. Limit size, CPU, memory and messages. Check each message’s origin, type and revision. Never expose a general bridge to the app.
- **Export.** Helix controls outside the artifact handle expansion, closing, export and explicit follow-up. Preserve the current selection. Use standalone HTML for interactive results, PNG for snapshots and SVG or CSV where appropriate. Keep HTML content isolated and exclude credentials, private state and external downloads. Account for spreadsheet formulas in CSV exports.
- **Recovery.** Offer a safe text fallback, recovery and reopening after a rendering error. A stalled object must leave the conversation responsive. Test offline opening and confirm that a mockup makes no real tool calls. For web isolation, review the [iframe sandbox limitations](https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/iframe#sandbox).
