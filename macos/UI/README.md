# Helix on macOS

The Rust desktop launcher links the AppKit and SwiftUI client as one object. The interface does not own the conversation database or run tools. It sends commands over the [local transport](../../docs/ipc.md). WebKit browsing and native controls live in the visible user session.

## Look

In the default [Instrument](../../docs/design/instrument/CONCEPT.md) theme, Astra uses sky blue. Agents take cobalt, iris, rose and moss in launch order and keep their color throughout the app. Commands stay neutral. The status symbol shows the state.

Choose a [theme and accent](../../docs/design/themes/README.md) in **Settings → Appearance**, or ask Astra to “use Washi in dark mode and tint Send teal.” Only the lead in an interactive chat can change these preferences on your request. To create a theme, ask Astra to save it under a new ID and select it. Reusing an existing custom ID replaces that theme. A change that would interrupt an edit waits until you finish.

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

In the chat status and sidebar, the coil spins around its axis and the cube tips from one face to the next. The symbols stay still for agents, commands, the toolbar and anyone using Reduce Motion. The sidebar and side panel run edge to edge and are set off from the canvas by a line. The logo is Coil, a spring in four colors in the app icon and empty chat, and in one color in the menu bar.

Choose **View → Daily Card** to show a fact, a number, a tip or a phrase to copy in empty chats. New installations start with the card hidden. Updates preserve your choice. Every launch and every new chat opens a random page, and none repeats until you have seen them all. The arrow turns to the next one, **×** hides the pad and **View → Daily Card** brings it back. News from other chats stays above it, and a small window drops the card first. The cards ship with the app in `DailyCards.swift`, each fact and tip with the source it was checked against. They use no network or model requests. If you turn on **Settings → Appearance → Daily tip from your chats**, Astra adds one page a day about your recent work, and **Why this tip?** lists the chats behind it. A source opens in your browser when you click it. See the [design](../../docs/design/daily-card/DESIGN.md) for what the tip sends and for the proposed news.

## Routine review

After 20 chats have finished, or 50 Bash and Code Mode calls have returned at least 500,000 bytes, an empty chat shows a card in the daily card’s place (above the message field if you hid the daily card) with the number of new chats and the approximate tokens of tool output. **Review Routine** opens an ordinary chat: Astra gets a short local summary of repeated and noisy commands, proposes small scripts and skills, tries them on past inputs and asks before saving anything. **Later** hides the card for a week. **Usage Details** (⇧⌘U) starts the same review at any time. Turn the card off under **Settings → Appearance → Workflow Suggestions**. Counting stays on your Mac and uses no tokens, and nothing starts by itself. Work older than 30 days is not counted, and review chats are left out of the next count.

## First use

1. Build with `scripts/build.sh --release`. Open `dist/Helix.app` or [install one copy](../../desktop/README.md#install-one-copy-for-your-user) under `~/Applications`. This starts the service in the current login session. **Set up Helix** offers optional access to Mac controls, Chrome, background services and Gmail. Review these options in **Settings → Overview**. First launch never registers a service.
2. Choose **Continue with ChatGPT** in setup or **Settings → ChatGPT**. Complete authorization in your browser. Helix loads the models available on this account. GPT-6.3 Astra is the default. If it is unavailable, choose another model explicitly. **Manage usage** opens ChatGPT settings.
3. **New Chat** or ⌘N opens an unsent draft without a project. No empty row is created. Use **Choose project** above the message field or **+** beside an existing project. The first accepted message creates the chat. After the first model response, even if it only calls tools, the selected model can name the chat using a short excerpt in an additional low-effort request charged to the same plan. A failure leaves a local name. **Rename Chat…** in the chat’s shortcut menu overrides generation.
4. Tools are available by default. Bash, Code Mode and configured MCP servers use the Mac owner’s environment and network. Subagents work in the same folder. Commands can change files outside the project, and command output can enter local history and requests to Astra. Choose projects you trust. Astra formulates search queries and carries out direct instructions using the connected accounts. Connect the intended mailbox and choose the level of access with Google. Mac control uses macOS permissions.
5. Use **+** for files and folders or paste images with ⌘V. You can attach items during a task. Pasting an image inserts a numbered reference such as `[Screen 1]` at the cursor. Astra sees the same number next to the image. Click a thumbnail to open the Helix gallery. Scroll or use the arrows to move between screenshots in the draft. When zoomed in, scrolling pans the image. Removing the reference leaves the image attached. Removing the image renumbers the other references. Sent messages appear in place. After sending, click a thumbnail above the message or a numbered reference to view the saved copy, even if the original is gone. Use the left and right arrows to move between images in that message. Pinch to zoom or use the zoom buttons. Files are captured on send. A folder supplies its current local path. Return sends a message, Shift-Return adds a line. Click the model beside the send button. The popover has a model menu with the models on your ChatGPT plan. Drag the slider, click a named stop or press the arrow keys to pick a fixed effort. The reset arrow restores the model default. Fixed levels use local continuation. Pull past the last stop or turn on the **Persistent** switch to select native **Persistent** when supported. A night sky opens from the knob. Turning the switch off returns the previous effort. **Speed** shows the choices your account offers for that model. One lightning bolt means Fast and two mean Ultrafast. The multiplier describes token generation relative to Standard on the same model. Tool calls can still take just as long. Faster speeds can use more of your allowance. See [Fast and Ultrafast modes](https://learn.chatgpt.com/docs/agent-configuration/speed). Reduce Motion keeps the stars still. Eligible requests use your ChatGPT plan or credits. See the [official plan UX guidelines](https://developers.openai.com/siwc/ui-ux-guidelines).
6. During a task, Return follows your [delivery preference](#sending-during-a-task). The square or ⌘. stops the task. An open question shares the composer with the stop button, context gauge and current model. If you’re already writing, use **Answer question** when you’re ready. Model and effort are fixed while a task runs.

   Click an option to select it or type your own answer. When the numbered shortcuts appear, you can also select with 1–9. Only options Astra explicitly recommends carry **Recommended**. Switch requests with the arrows. Use **Next** and **Back** to review a group, then **Send** to submit all answers. Return confirms the current step. **Skip** leaves the item unanswered. **Skip and send** submits the group with your earlier replies. Skipping never selects a suggested answer.

   **Write message** or Esc folds the card and keeps your answer separate from your message. The chat shows each question with its answer even when steps are closed. **Skipped** and **No longer needed** mark questions without a reply. Click an agent’s name to open its activity.
7. Astra’s progress updates appear between groups of steps. Messages you add while the task runs show their send time. Actions sit slightly to the right. Step and group icons stay still while they run. After Astra posts an update, each new step joins its group as soon as it starts. Expand the group to follow a running command. When the task succeeds, its history folds automatically. Expand **Worked for…** to see the updates and groups again. A reply with no steps has nothing to expand. Expand a group to inspect its commands, searches, public reasoning summaries and other tools. A vertical line connects the steps in the group. Click a one-line agent result to see its full report. A failed command shows its exit code. Open a command for its input, scrollable output and exit status. Use the **…** in Shell or the shortcut menu to reveal process controls and saved output inline. Use the pin to keep **Shell** in the inspector. Other tools expand in the same column. Web links open in your default browser. [File links](../Workspace/README.md#follow-lines-from-chat) open in Workspace and can highlight a range of source lines. Internal documentation lookups show a file icon and the topic on one line. Click to read the saved documentation. Open a web search or its research summary in the activity history to see the links. Expanding a web search lets each visible site see an icon request from your IP address. Helix requests `/favicon.ico` and tries `/favicon.png` if the first request is slow or returns no usable icon. Neither request includes cookies, the page path or the search query. Results from the same site share an in-memory icon. A letter or globe appears when the icon is unavailable. Interactive objects keep their own state. Their menu offers export and a way to put the selected value into a draft without sending it.

## Sending during a task

Choose **Follow-ups during a task** in **Settings → Overview → Chat**. Return and the send button use this choice across chats on this Mac. **Stop** stays available separately.

- **Send at Best Moment** (default) can reach Astra while it thinks. If the connection doesn’t support this, the message goes into the next request. A running tool finishes first. Astra can reconsider any calls that haven’t started. Background commands and subagents keep working. During a timed wait or a wait for a command or agent, **Wake & Send** resumes the task.
- **Queue After Current Task** holds the message until the final reply or the end of a wait. Press ⇧⌘Return in the message field to queue one message with either setting. Click **Send now** above the editor to move that message to the next safe moment.

The queue above the editor shows when each message will go out. Click the return arrow to bring the text, files and selections back into your draft. If an attached file has changed or disappeared, the draft gets a copy of the version you sent. Once **Steering Astra…** appears or Helix starts building the next request, you can no longer withdraw that message.

If the task ends or changes before a follow-up is included, click **Add to Draft** under the message. Helix appends the text and selections to your current draft without sending it. Attachments use the current files on your Mac. Helix lists any it couldn’t attach so you can add them again.

## Audio and video

Use **+** to attach WAV, MP3, M4A, Ogg or WebM audio, or a self-contained MP4, MOV or M4V video. Helix saves a local snapshot on send. Audio goes directly into the request. For video, Astra can request metadata, frames and audio from specific intervals. Helix decodes those intervals on your Mac. Codec support depends on AVFoundation.

The [ChatGPT plan preview](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) currently excludes native audio and video. If the provider explicitly rejects a media type before processing, Helix shows a notice and continues with the original prompt and other supported inputs. Astra can still inspect silent video frames. Rejected recordings stay in the local archive. Ask Astra to restore the recording to retry native input.

## Context and subagents

Look for the same name and emblem on an agent’s card, questions and results. Astra can give the agent a short English name such as **Scout**. The task title stays in your chat’s language. If there’s no name, including in older chats, Helix uses the emblem’s name. The first 20 agents in a chat all have different emblems.

The card shows the task and optional role above the current action or a preview of the result. The mark beside the timer shows the agent’s state. Hover over a running agent to stop it. Stopping an agent leaves its edits in the project. Click the card to see the full assignment, conversation and result in **Activity**. Press ⇧⌘K and type the name or task title to find it in **Quick Open**.

Ask Astra to “set the context window to 300,000 tokens and allow two subagents” or change either value separately. The interactive lead can update both settings across all chats. New requests and delegations use the current settings. The service creates `~/Library/Application Support/org.helix.desktop/config.json` with these defaults.

```json
{
  "context_window": 400000,
  "max_subagents": 4
}
```

The Mac app also syncs `theme`, `mode`, `accent` and `accent_send` to this file. The service tracks an appearance revision and whether the current theme belongs to a system pair. Custom themes stay in `~/.helix/themes/`. Older Helix versions that reject unknown fields use their default limits when they encounter a newer config.

The context ring and memory reminders use the smaller of the local token budget and the known model window. Astra manages context with memory edits. Actual usage can exceed the budget between readings. The provider sets its own limits. If a request would not fit, Helix [leaves out the oldest work](../../docs/runtime.md#how-astra-manages-working-memory) and shows **Compacted context**. Add `"auto_compact": false` to let the task fail instead. Each lead counts unfinished agents, including paused and waiting ones. Lowering the limit keeps existing work running. Set it to zero to stop new delegations.

### Agent types

Save a role for subagents as a Markdown file in `~/.helix/agents`, for example `reviewer.md`:

```markdown
---
description: Finds defects in a change
effort: high
workspace: fork
budget: 40
---
Report only defects you can explain with a concrete case. Do not edit files.
```

`description` is required and tells Astra when to use the type. The text below the header adds instructions to the project’s rules for that agent. All other fields are optional.

- `workspace: fork` always gives this agent a separate APFS copy. Without it the lead can choose the shared folder or a fork.
- `budget` is a positive number of model requests. The agent gets up to that many, subject to the lead’s smaller allocation and available budget. The lead keeps at least one request.
- `model` takes an exact model ID from your ChatGPT account’s catalog. Without it the agent uses the lead’s model. The lead can choose a role but cannot supply a different model ID in the tool call.
- `effort` and `speed` inherit the lead’s settings unless specified. Use a supported effort and a [speed tier ID](../../crates/provider/README.md) such as `priority`, or `speed: standard` for normal speed. **Persistent** ignores fixed effort and does not support accelerated speeds.

Helix checks these choices together before it starts the agent. If the account does not offer that combination, the lead receives an error and keeps its budget. Changing a role file does not change an agent already at work.

Ask for a type by name, such as “have a reviewer check this”, or let Astra choose. The agent’s page shows its type. A trusted project can keep its own types in `.helix/agents`, and they replace yours with the same name. Types in other projects are ignored. Helix reads the file when an agent starts, so an edit applies to the next one.

The names are part of each request in a chat’s lead agent, and descriptions are read only when Astra asks for help on agents. Without type files nothing is added. Each folder can hold 32 types of up to 64 KiB. Names follow the rules for saved prompts. If a file cannot be used, Astra sees the reason in the same help, so ask it for “help on agents” when a type is missing. A project file that cannot be used also hides your type of the same name. Adding, renaming or removing a type during a task changes the request, so the next step reads the chat without the provider’s cache.

## Work and waits

Scroll up even slightly to pause automatic scrolling and keep your place while the reply grows. **Jump to latest** appears centered above the message field without changing the height of the conversation. Click it or scroll all the way to the bottom to follow new output again.

The line at the start of a turn shows its state. Elapsed time appears after the first full second, just as it does for agents and commands. A shorter turn ends with **Worked**, **Failed**, **Interrupted** or **Stopped**. **Thinking** covers request preparation, reasoning and the wait for the model’s next text or action. **Working** means a tool, web search, command or agent is running. A chevron means you can click the line to show or hide the steps. Use its shortcut menu for **Show Task Status**. When the line has no chevron, click it for task status. Open a command to see the actual input and result. Public reasoning summaries from the provider appear as expandable headings. Progress updates use the same text color as your messages. Select text to copy it. Steps keep Astra’s labels after they finish. A group shows the last named action and the step count. If any steps failed, the count appears on the right, for example `1 failed`. If Astra didn’t name the action, Helix uses a public reasoning heading or the types of work, such as Git and file searches. The time below a finished reply uses your Mac’s time zone. Hover over it for the date and seconds. Older replies use the recorded message time. New text fades in as the reply arrives. With Reduce Motion or VoiceOver enabled, each update appears immediately. Reduce Motion also keeps the coil and cube still.

During a timed pause, **Sleeping** shows hours and minutes, then minutes and seconds below one hour. The last minute counts down in seconds. When Helix waits for a command or agent, the indicator above the composer shows the reason and any time limit. The chat shows groups of steps and any note from Astra. Click the indicator for details, running work and **Wake**. **Wake & Send** resumes the same task with your message. Either action ends the wait early and leaves background commands running. If the original deadline still applies, Helix tells Astra to set a new wait. Stopping the task also stops ongoing work. In-chat timers do not wake sleeping hardware. Check [Scheduled Tasks](../Planner/README.md) to request a Mac wake.

Ask Astra to [download a file in the background](../../docs/runtime.md#downloads). A regular Bash command handles the transfer, including redirects, query parameters and the chosen destination. Follow it in **Activity** like any other background command. The service resumes the chat when the command ends.

## Sidebar and activity

- **View → Working Memory** opens the chat’s saved `memory.md`. You can also open it from the **Memory** tab of the side panel, the context gauge or **Quick Open**. Use the code button to view the Markdown source. Under **Versions**, select an earlier version to read it without affecting future requests. **Show Latest** returns to the current notes. The pencil edits the current notes and saves them as a new version, which Helix reads from its next request. If Helix changes the notes in the meantime, your text stays in the editor above its version and nothing is replaced until you save again. The undo button takes back your edit while it is the latest version.
- When the sidebar is hidden, hold the pointer over the left edge of the window or the sidebar button. The list slides over the chat and closes when you move away. Click the button or press ⌘B to keep it open.
- Drag the sidebar’s edge to resize it between 220 and 380 points (264 by default). Helix saves the width when you release the divider. The icons at the top find chats (⌘K), open **Schedules** (⌘2), show archived chats (⌘4) and hide the sidebar (⌘B).
- The sidebar starts with your own sections. A chat moves to **Needs You** until you answer its last question. It then returns to its group. If you hide **Needs You**, chats stay in their usual groups. Below it chats are grouped under **Pinned**, **Projects** and **Chats**. A project shows its five latest chats, plus any at work, until **Show More**. **Add Section** makes a group by topic that is independent of projects. Drag a chat into it, or use **Move to Section** in the chat’s shortcut menu. **+** beside a section’s name starts a chat there. Click the dot beside a section to pick a color or icon. Pick the same icon again to return to a dot. The shortcut menu lets you rename, move or remove the section. Removing a section keeps its chats. A pin takes precedence over a section, and a section over a project. Sections are stored by the interface in `sections.json` beside `sidebar.json`; the service does not read them. **Pinned** appears only when a matching chat is pinned. Select a section or project heading to collapse it. Helix remembers these choices. Searching temporarily reveals matches. Use a chat’s shortcut menu to **Pin Chat** or **Unpin Chat**. A project chat shown outside its project carries the project’s name. Empty **Chats** stays hidden when there are other chats.
- Under the pointer a chat shows **⋯**, the same menu as a right click, and **Archive Chat**, which moves it out of the list. Click the box at the top of the sidebar or press ⌘4 to switch between archived chats and the regular list. **Undo** appears for a few seconds. Search and Quick Open still find archived chats. A new message or scheduled task brings a chat back to its place, pin and section included. A chat at work or waiting for you can’t be archived. The archive is stored in `archive.json`, which older versions ignore.
- **Customize Sidebar** (beside **Add Section**, in the **View** menu and in a group’s shortcut menu) turns the list into an editor. Drag groups into order, hide them with the eye, add **Running**, or choose compact rows. You can also drag headings directly in the chat list. Right-click a built-in heading and choose **Section Color** to add or remove a dot. The icon of a section opens its name, icon and color, and **Remove Section**. Esc or **Done** returns to the chats. A row at the end counts hidden groups and shows a dot when one has news; search still finds their chats. The arrangement is stored in `layout.json`. Helix saves sidebar changes in the background. If a write fails, the sidebar returns to the last saved settings and Helix shows a warning.
- A chat at work shows its strand with a dot in each running agent’s color. A waiting chat shows its wake time when it has one. An amber dot takes priority when a question is pending. A dot in the accent color marks a completed root task until you open that chat in the foreground. A task finishing while you read the chat is already seen. The interface stores only the chat and run IDs for these markers in `viewed-results.json`.
- Click your name at the bottom of the sidebar to open the account menu. If you’re signed in to more than one ChatGPT account, choose **Switch to** followed by the account name. You can open **Settings** from the same menu or by pressing ⌘, on the keyboard.
- The activity button in the toolbar shows how many agents and background commands are active. Its strand stays still while the icons in the chat pulse. Click it to open a panel with **Activity**, **Changes** (in a project chat) and **Memory** tabs. Each chat returns to its last tab. The button at the top of the panel reorders and hides tabs. Drag the panel’s left edge to resize it from 320 points up to the space available. The divider also works when the panel covers the chat. Helix remembers your choice when the window narrows. Double-click to restore 376 points.
- **Activity** lists running agents and commands above recent results. Choose **Wake** to end a timer. The service keeps up to 20 recent agents and 20 recent jobs in the list. Stop an agent or a controllable command from its row or detail; other work keeps going. Select an agent to read its assignment, conversation, actions and result. Expand a group between updates to inspect individual steps. Press ⌥↑ or ⌥↓ to switch tasks. Click **‹ Activity** or press Esc to return to your place in the list. From there, click **×** to hide the panel. **Show Working Folder** reveals the folder from that run. Selecting a command shows output, saved sources and live process controls. Only interactive processes accept input.
- Press ⇧⌘B to toggle [Workspace](../Workspace/README.md). Use **New Tab** to search project files, open Changes, start a terminal or preview a website. Drag its left edge to resize it, even when it overlays the chat in a narrow window. Double-click the divider to reset its width. Activity can stay open below the active tab. **Expand Panel** fills the window with the current tab. **Restore Panel** brings the other panes back. Hiding the panel keeps tabs open and leaves Astra’s browser running.
- **View → Watch Browser** opens a separate window for Astra’s tabs. Move it to another desktop to watch from there. Closing it hides it while work continues. The eye in the chat opens the same window when there are tabs. Click the task page or choose **Take Control** to pause automated input. Use **Resume Control** when you’re done.
- The [context gauge](../Settings/README.md#usage-limits) beside the model shows how much of the context window the last reported input used. In a narrow chat, both gauges shrink to icons. Click **Context** for the last input, its cached share, **Compact context** and **Working memory**. Click **Usage** to its left for ChatGPT limits, this chat’s cache hit rate and estimated token cost at Standard API rates. Open **Details…** in Usage or press ⇧⌘U (**View → Usage Details…**) for the breakdown by task and agent and the local history size. Under **Last 30 days**, expand **Requests in this chat** to compare WebSocket or HTTP delivery, previous response links, prefix matches and reported cache counts. This section appears when the chat has transport records. Across all saved chats you can see tokens by day, by project and by chat, and the tools with the largest results. Tool sizes are estimates from the length of the text, four bytes to a token, and leave out images. Hold the pointer over a figure for exact counts.
- **Settings → Appearance** picks a [theme](../../docs/design/themes/README.md) and follows the Mac by default. Choose **Light** or **Dark** to set the mode for Helix. Choose a white or black **Dock icon** independently of the window mode. Font changes have a live preview. **View → Chat Font** switches between [Inter](../../assets/macos/Fonts/README.md) and the macOS system font. ⌘+, ⌘− and ⌘0 adjust the conversation from 13 to 22 points and reset it to 14. Text, tables, code, the editor and child conversations scale together. Markdown headings, lists, quotes and tables use native controls. Wide tables scroll independently. Code blocks offer copying and wrapping for long lines. Links and numbered citations remain available in the text.

## Choosing a project

Click **Choose project** above a new message or click an existing chat’s title to see its project and available actions. Press ⇧⌘P to open the picker from the keyboard. Select an existing project or choose **New Project…** to create one for this chat. Use **Add Folders…** to select one or more separate directories, or let Helix create a folder. The first folder in the list becomes the primary folder where commands start. **New Project…** in the sidebar or ⇧⌘N starts the project with a new chat.

To change the list later, choose **Project Folders…** in the sidebar project’s shortcut menu or the chat header’s project menu. The primary folder stays fixed. You can add folders for future tasks, including scheduled runs. Finish or stop active tasks before removing folders. Removing a folder leaves the files and working copy on disk. Reattach the same path to recover pending changes. Project folders cannot overlap.

For a Git project, choose **New Worktree** above a new chat’s message field to give it a [separate checkout and branch](../../docs/git.md#give-a-chat-its-own-branch). Click the chat title to find the branch badge and manage the checkout. Archive and Delete keep its files and branch.

Use **×** in a new draft or **Unlink Project** in the chat title menu. Its history, draft and explicit attachments stay with it. Available tools stay enabled when you move the chat. Files stay where they were created. Finish or stop active work before changing projects. Scheduled chats and chats with a worktree stay in their project.

The first standalone task creates a local folder at `~/Library/Application Support/org.helix.desktop/chats/<chat ID>/workspace`. Choose **Show Chat Files** in the chat’s shortcut menu to reveal it. **Export Chat…** in the same menu saves the messages, answers and replies as Markdown or JSON, with attached files in a folder beside it if you want them. The chat’s folder survives unlinking. Deleting the chat removes its private folder. Use `$HELIX_SCRATCH` for temporary command files and the shorter `$TMPDIR` for sockets. Each run gets its own directory in `~/.helix/scratch/`. Helix deletes that directory 30 days after the run ends. The service checks on startup and hourly while running.

## Working copies and Changes

After a task edits files, **Edited N files** shows how many lines it added and removed. Click one of the first three files for its diff or choose **View changes** for the full list in the Workspace. This also works in a standalone chat. Turns with no recorded edits have no card.

If you save a file while a foreground command is running, that save can appear among the task’s edits. Check the list first. Long-running background commands aren’t tracked this way.

**Undo** on the card or in the task diff reverses the task’s edits in the folder where it ran. Helix saves a safety snapshot first and merges the reversal with later edits. It leaves conflicting files untouched and lists them for you to check. Undo keeps the conversation and Git history intact. The card still shows the original changes after undo.

Open **Changes** in the side panel or the Workspace to review a project. You can also choose **Review Changes…** from the project’s shortcut menu or **View → Review Changes**. Use the folder picker for a project with several folders.

- **Task** shows recorded edits to the primary folder in this chat, including edits in the chat’s worktree. Choose an earlier task by date and time. In a folder edited directly without Git, Changes opens here.
- **Git** opens first for a repository edited directly or in a worktree. It shows the checkout as it is now, including staged and unstaged files. See the [Git panel](../../docs/git.md) for committing, pushing and opening a pull request.
- **Review** in a Git worktree compares the checkout to its starting commit. For a project with a working copy, Review compares the copy to the original and lets you choose what to apply.

By default, each external folder gets its own working copy, an APFS clone of the original. **Trust Project…** lets tasks edit the original folders directly. This applies to all current and future folders in the project. **Stop Trusting Project** returns external folders to working copies.

For a working copy, **Review** lists each changed file, warns about changes in the original and flags files that can run code (Git hooks, build scripts, `.envrc`). Check the files you reviewed and choose **Apply Selected** to copy those versions to the original folder. A file changed after you checked it loses its check. A file changed after you loaded the list is skipped, so review it again. Copy binary, very large and linked files yourself after checking them.

To drop edits to one file, choose **Discard…** on its row. **Discard All…** replaces the copy with a fresh clone of the original and fails while a task runs in the project. Both discard edits in the copy and leave the original folder unchanged.

### Review changes

Choose **Review…** in Review, click **Review changes with Astra** in Git or type `/review` in a project’s chat to have a new agent look for defects. Pick the uncommitted changes, the commits of the branch since its base, or one commit. Leave the branch or commit empty for the default branch or the last commit. The agent does not see the chat, so it judges the code without your or Astra’s reasoning. Astra checks its findings and answers with the severity, a link that opens the file at the line, and what goes wrong. Nothing is changed.

The review covers the folder that tasks work in, which is the working copy if the project has one. It uses Git. In a working copy without Git, uncommitted changes are compared with Helix’s copy of the original. The other two choices need Git. A merge commit is compared with its first parent. A review is an ordinary task and uses your plan like one. If you have a saved prompt named `review`, `/review` inserts that prompt and the button in the panel still starts the built-in review.

### Rewind a chat

In an unscheduled chat, open the **…** menu beside the time on the message that started a turn, or right-click the message. Choose **Rewind…**. Review the preview before confirming. Helix moves the later conversation, including that message, to a separate chat marked **(before rewind)**.

**Also restore project files** can affect edits you or others made since that message. Check the file list first. A rewind leaves sent mail, web actions, background processes, Git history and changes outside the project in place.

## Window and data controls

- Long chats open with recent activity. Choose **Show earlier activity** at the top of the chat to load the previous page. The interface keeps the current reading position as it adds older events. While you follow new messages at the bottom of a long chat or subagent transcript, older activity moves back behind the paging button. Scrolling up preserves the loaded pages. A chat with loaded interactive objects keeps them mounted in its history to preserve local state. Open questions and controls for ongoing work remain available even when the original event is on an earlier page.
- **Close** leaves the menu bar interface available. **Quit Interface** closes the interface and leaves the service running. Reopen Helix to reconnect. Draft text and scroll positions survive a chat switch in this interface session. Ordinary quits save the selected chat identifier and discard unsent drafts. **Update & Restart** and **Restart Helix** under Browser & Mac → Mac control restore unsent chat drafts without sending them.
- **Stop Helix Service…** interrupts active work and turns off background launch and the optional wake service after confirmation. Settings remains available while stopped. **Start Service** reconnects in the current login session. Re-enable background launch separately if needed.
- The project and chat shortcut menus offer permanent deletion of local history. Deleting a project also removes its schedules. Stop active tasks first. Save private files and apply changes first. Deletion removes managed workspaces and working copies. Linked originals and Git worktrees stay on disk. Deleting a schedule keeps its files. Deleting its last chat afterwards removes the task folder. To preserve data when removing Helix, stop the service, quit the interface and remove the app bundle, leaving `~/Library/Application Support/org.helix.desktop`, `~/.helix` and any project folders in place.
- In the message field, Tab and Shift-Tab move between controls. Option-Tab inserts a tab. If slash commands are open, Tab accepts the highlighted command. While an input method is composing text, its candidate controls take priority.
- ⌘K focuses chat search even when the sidebar is hidden. ⌘F searches the focused document or opens chat search. ⇧⌘K opens **Quick Open** to search chats, commands and saved prompts. From two characters it also finds words in the messages of every chat, archived ones included, and opens the chat at that message. **Jump to latest** returns to the newest activity. Use the arrow keys to choose a Quick Open result and Return to open it. Escape returns to the field and selection you left. If you open Quick Open before a new chat is ready for input, Escape focuses that chat’s message field.
- **Quick Entry…** ([QuickEntry.swift](QuickEntry.swift)) is a panel that takes the keyboard without activating Helix, so the app underneath stays in front. Its global shortcut ([QuickKey.swift](../Settings/QuickKey.swift)) is off until chosen in **Settings → Background** and needs no macOS permission. The model button opens the same effort and speed picker as chat. Its choices apply only to this draft. Esc keeps the draft in memory. An update moves the text, files and choices to an unsent chat.
- ⌘1 returns to the chat, ⌘2 opens **Schedules**, ⌘3 jumps to the next chat waiting for an answer, even if **Needs You** is hidden, and ⌘4 toggles **Archived Chats**.
- ⌘B toggles the left sidebar and ⇧⌘B toggles Workspace. In a web tab, ⌘L selects the address. Escape cancels the edit. With Workspace focused, ⌘W closes the selected tab. In Astra’s Browser, ⌘W hides the window. Native notification permission is requested only when you choose **Enable Notifications…** in the Helix menu or **Allow…** in **Settings → Background**. That page also chooses what Helix reports: questions and tasks over a minute that finish or fail while another app is in front, only what needs you, or nothing. A click opens the chat. Stopped tasks, subagents and tasks that ended while the interface was not running are not reported. The app sends the notifications, so it must be running; its window can be closed.

[Unscheduled limit resets](../Settings/README.md#unscheduled-limit-resets) have a separate switch in **Settings → Background**. They’re off by default and work even with **Chat notifications** set to **Off**. Click a reset alert to open the announcement or ChatGPT Usage.

## Updates

**Helix → Check for Updates…** checks the configured source. A local-only build looks for signed packages prepared on this Mac. When a verified update is ready, an up arrow appears beside your name or in the title bar if the sidebar is hidden. Click it to update and restart Helix. If work is active, Helix waits until it can pause safely. You can cancel the queued restart until the installer takes over.

A restart saves unsent draft text, attachment paths, unanswered free-text choices and the selected view in a temporary owner-only file. The new interface removes the file after restoring the drafts and confirming the service is healthy. The restored session has the same tools as a new session. Reviewing a draft never sends it. Other quits do not save drafts.

## Isolated checks

`scripts/build.sh --fixture` builds a separate application with a deterministic provider. It needs `HELIX_FIXTURE=1` and `HELIX_HOME` pointing to a private temporary directory. The normal build excludes the smoke driver and ignores these overrides.

The fixture-only smoke driver reads a JSON array from `$HELIX_HOME/smoke.json` when `HELIX_UI_SMOKE` points to that exact file. Results go to `smoke-results.json` in the same directory. It can capture only its own window content, inspect in-process accessibility labels and exercise its own text editor. Use `{"cmd":"capture","surface":"sheet","name":"editor"}` to inspect an open theme editor. No desktop screenshots, global keystrokes or system permission changes are needed. `quit` ends the interface, whereas `stop` asks the service to exit.

### Smoothness

`ChatRows.swift` groups events into rows. `TranscriptCells.swift` fills the AppKit list in `TranscriptView.swift` with the cells defined in `TranscriptContent.swift`. Prose, code and tables are AppKit views (`MarkdownNative.swift`, `MarkdownCode.swift`, `MarkdownGrid.swift`); formulas, diagrams, views and the other rows are SwiftUI, each in a cell of its own. SwiftUI also draws code and tables inside quotes, framed code blocks and headings in Palatino or fonts with extra leading. VoiceOver gets the SwiftUI version of everything. Only the parts near the window have views, as do only the rows near it in a table of more than 60; the other parts have a guessed or measured height. The place of the reader is one line of one part, kept in the same pass as every change (`TranscriptLayout.swift`). Streamed text goes from the stream to the list without a SwiftUI update, and is parsed on another thread. With VoiceOver on, every part has its view.

TextKit 2 lays out the full update immediately, so you can select and copy it while the letters fade in. A display link runs only while ink is changing. New bursts accelerate the remaining letters, and finishing a reply or switching chats ends the fade. The Markdown preview hides unfinished delimiters while the source is arriving. When the stream ends, Helix parses the complete reply again, including any unmatched delimiters.

When you switch chats, the conversation fades in at its saved position. Recent messages stay in place and the composer stays visible. Helix reuses measured formulas so returning to a chat does not briefly shrink them to a single line. Reduce Motion and VoiceOver skip the transition and show new text immediately.
