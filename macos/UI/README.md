# Helix on macOS

The Rust desktop launcher links the AppKit and SwiftUI client as one object. The interface does not own the conversation database or run tools. It sends commands over the [local transport](../../docs/ipc.md). WebKit browsing and native controls live in the visible user session.

## Look

In the default [Instrument](../../docs/design/instrument/CONCEPT.md) theme, Astra uses sky blue. Agents take cobalt, iris, rose and moss in launch order and keep their color throughout the app. Commands stay neutral. The strand’s shape shows the state.

| Shape | State |
|---|---|
| Rotating arc, with short neutral dashes for a command | Running |
| Flat strand with an open ring | Waiting or paused |
| Check | Done in the activity panel |
| Broken strand | Failed or interrupted, red only for commands |
| Square at the end | Stopped |
| Three dots | Queued |
| Amber dot | Needs an answer |

The toolbar keeps the arc still. Reduce Motion stops rotation everywhere. The sidebar and side panel run edge to edge and are set off from the canvas by a line. The logo is Coil, a spring in four colors in the app icon and empty chat, and in one color in the menu bar.

The empty chat shows a daily card: a pad bound by the coil, with a fact, a number, a tip or a phrase to copy, each on its own paper. Every launch and every new chat opens a random page, and none repeats until you have seen them all. The arrow turns to the next one, **×** hides the pad and **View → Daily Card** brings it back. News from other chats stays above it, and a small window drops the card first. The cards ship with the app in `DailyCards.swift`, each fact and tip with the source it was checked against. They use no network or model requests. If you turn on **Settings → ChatGPT → Daily tip from your chats**, Astra adds one page a day about your recent work, and **Why this tip?** lists the chats behind it. A source opens in your browser when you click it. See the [design](../../docs/design/daily-card/DESIGN.md) for what the tip sends and for the proposed news.

## Routine review

After 20 chats have finished, or 50 Bash and Code Mode calls have returned at least 500,000 bytes, an empty chat shows a card in the daily card’s place (above the message field if you hid the daily card) with the number of new chats and the approximate tokens of tool output. **Review Routine** opens an ordinary chat: Astra gets a short local summary of repeated and noisy commands, proposes small scripts and skills, tries them on past inputs and asks before saving anything. **Later** hides the card for a week. **Usage Details** (⇧⌘U) starts the same review at any time. Turn the card off under **Settings → ChatGPT → Workflow Suggestions**. Counting stays on your Mac and uses no tokens, and nothing starts by itself. Work older than 30 days is not counted, and review chats are left out of the next count.

## First use

1. Build with `scripts/build.sh --release`. Open `dist/Helix.app` or [install one copy](../../desktop/README.md#install-one-copy-for-your-user) under `~/Applications`. This starts the service in the current login session. **Set up Helix** offers optional access to Mac controls, Chrome, background services and Gmail. Review these options in **Settings → Overview**. First launch never registers a service.
2. Choose **Continue with ChatGPT** in setup or **Settings → ChatGPT**. Complete authorization in your browser. Helix loads the models available on this account. GPT-6.3 Astra is the default. If it is unavailable, choose another model explicitly. **Manage usage** opens ChatGPT settings.
3. **New Chat** or ⌘N opens an unsent draft without a project. No empty row is created. Use **Choose project** above the message field or **+** beside an existing project. The first accepted message creates the chat. The selected model can name it using a short excerpt in an additional low-effort request charged to the same plan. A failure leaves a local name. **Rename Chat…** in the chat’s shortcut menu overrides generation.
4. Tools are available by default. Bash, Code Mode and configured MCP servers use the Mac owner’s environment and network. Subagents work in the same folder. Commands can change files outside the project, and command output can enter local history and requests to Astra. Choose projects you trust. Astra formulates search queries and carries out direct instructions using the connected accounts. Connect the intended mailbox and choose the level of access with Google. Mac control uses macOS permissions.
5. Use **+** for files and folders or paste images with ⌘V. You can attach items during a task. Files are captured on send. A folder supplies its current local path. Return sends a message, Shift-Return adds a line. Click the model beside the send button. The popover has a model menu with the models on your ChatGPT plan. Drag the slider, click a named stop or press the arrow keys to pick a fixed effort. The reset arrow restores the model default. Fixed levels use local continuation. Pull past the last stop or turn on the **Persistent** switch to select native **Persistent** when supported. A night sky opens from the knob. Turning the switch off returns the previous effort. **Speed** shows the choices your account offers for that model. One lightning bolt means Fast and two mean Ultrafast. The multiplier describes token generation relative to Standard on the same model. Tool calls can still take just as long. Faster speeds can use more of your allowance. See [Fast and Ultrafast modes](https://learn.chatgpt.com/docs/agent-configuration/speed). Reduce Motion keeps the stars still. Eligible requests use your ChatGPT plan or credits. See the [official plan UX guidelines](https://developers.openai.com/siwc/ui-ux-guidelines).
6. During a task, Return sends your message at the [next safe moment](#sending-during-a-task). Right-click the send button for other delivery options. The square or ⌘. stops the task. An open question appears on the shelf above the composer and takes the place of the text field. The stop button, context gauge and current model stay visible. Model and effort are fixed while a task runs. A recommendation appears only for an option explicitly named by Astra. Switch requests with the arrows. Use **Next** and **Back** for a group of questions and **Send** to submit all answers. Use **Skip** on an empty reply to leave the question unanswered. **Skip and send** on the last item sends the group with your earlier replies. Skipping never selects a suggested answer. The down chevron or Esc folds the card and keeps your reply separate from your message. Use **Answer question** to reopen it. Answered and obsolete questions remain in the activity history.
7. Progress messages line up with the final reply. Actions sit slightly to the right and their icons pulse while they run. Steps stay closed under the line at the start of the turn. Expand it while the task works or later, under **Worked for…**. A reply with no steps has nothing to expand. Select a group to inspect its commands, searches and other tools. Select an agent to see its transcript. Open a command for its input, scrollable output and exit status. Use the **…** in Shell or the shortcut menu to reveal process controls and saved output inline. Use the pin to keep **Shell** in the inspector. Other tools expand in the same column. Ordinary links open in your default browser. Internal documentation lookups show a file icon and the topic on one line. Click to read the saved documentation. Open a web search or its research summary in the activity history to see the links. Expanding a web search lets each visible site see an icon request from your IP address. Helix requests only `/favicon.ico` and, if needed, `/favicon.png`, without cookies, the page path or the search query. Results from the same site share an in-memory icon. A letter or globe appears when the icon is unavailable. Interactive objects keep their own state. Their menu offers export and a way to put the selected value into a draft without sending it.

## Sending during a task

Right-click the send button to choose when Astra gets a follow-up.

- **Send at Best Moment** (Return) can reach Astra while it thinks. If the connection doesn’t support this, the message goes into the next request. A running tool finishes first. Astra can reconsider any calls that haven’t started. Background commands and subagents keep working. During a timed wait or a wait for a command or agent, **Wake & Send** resumes the task.
- **Queue After Current Task** (⇧⌘Return in the message field) waits for the answer or the end of a wait. Click **Send now** above the editor to move that message to the next safe moment.
- **Interrupt and Send** stops the current work, including subagents and background commands. Edits already made stay in place.

The queue above the editor shows when each message will go out. Click the return arrow to bring the text, files and selections back into your draft. Once **Steering Astra…** appears or Helix starts building the next request, you can no longer withdraw that message.

## Dictating a message

In a chat or **Quick Entry**, click the microphone and speak. Click again to finish, or hold the microphone while you speak and release it to finish. **Return** during recording also finishes dictation. Review the draft before sending. **Esc** stops dictation and keeps the words already in the draft.

Dictation inserts text at the cursor or just after a selection. You can continue typing around the provisional words as they change. Editing those words yourself stops recognition so your edit wins. Leaving the chat or closing Quick Entry stops the microphone. An answer from an earlier recording cannot write to another draft.

Choose the language, engine and an optional global shortcut in [Settings → Background](../Settings/README.md#voice-input). Run `macos/UI/Tests/check-voice.sh` to exercise the local permission decisions, edit handling, audio conversion and a simulated Whisper CLI without using the microphone.

## Audio and video

Use **+** to attach WAV, MP3, M4A, Ogg or WebM audio, or a self-contained MP4, MOV or M4V video. Helix saves a local snapshot on send. Audio goes directly into the request. For video, Astra can request metadata, frames and audio from specific intervals. Helix decodes those intervals on your Mac. Codec support depends on AVFoundation.

The [ChatGPT plan preview](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) currently excludes native audio and video. If the provider explicitly rejects a media type before processing, Helix shows a notice and continues with the original prompt and other supported inputs. Astra can still inspect silent video frames. Rejected recordings stay in the local archive. Ask Astra to restore the recording to retry native input.

## Context and subagents

Ask Astra to “set the context window to 300,000 tokens and allow two subagents” or change either value separately. The interactive lead can update both settings across all chats. New requests and delegations use the current settings. The service creates `~/Library/Application Support/org.helix.desktop/config.json` with these defaults.

```json
{
  "context_window": 400000,
  "max_subagents": 4
}
```

The context ring and memory reminders use the smaller of the local token budget and the known model window. Astra manages context with memory edits. Actual usage can exceed the budget between readings. The provider sets its own limits. If a request would not fit, Helix [leaves out the oldest work](../../docs/runtime.md#how-astra-manages-working-memory) and shows **Compacted context**. Add `"auto_compact": false` to let the task fail instead. An older version of Helix does not know this setting and then uses the defaults for all of them. Each lead counts unfinished agents, including paused and waiting ones. Lowering the limit keeps existing work running. Set it to zero to stop new delegations.

### Agent types

Save a role for subagents as a Markdown file in `~/.helix/agents`, for example `reviewer.md`:

```markdown
---
description: Finds defects in a change
effort: high
---
Report only defects you can explain with a concrete case. Do not edit files.
```

`description` is required and tells Astra when to use the type. `effort` is optional and must be a level the chat’s model offers. The text below the header is added to the project’s rules for that agent. The model is always the chat’s own. In a chat with **Persistent**, `effort` has no effect.

Ask for a type by name, such as “have a reviewer check this”, or let Astra choose. The agent’s page shows its type. A trusted project can keep its own types in `.helix/agents`, and they replace yours with the same name. Types in other projects are ignored. Helix reads the file when an agent starts, so an edit applies to the next one.

The names are part of each request in a chat’s lead agent, and descriptions are read only when Astra asks for help on agents. Without type files nothing is added. Each folder can hold 32 types of up to 64 KiB. Names follow the rules for saved prompts. If a file cannot be used, Astra sees the reason in the same help, so ask it for “help on agents” when a type is missing. A project file that cannot be used also hides your type of the same name. Adding, renaming or removing a type during a task changes the request, so the next step reads the chat without the provider’s cache.

## Work and waits

Scroll up to read an earlier part of a reply. **Jump to latest** appears in the right margin without changing the height of the conversation. Click it or scroll back to the end to follow new output.

The line at the start of a turn shows the current state and elapsed time. **Thinking** covers request preparation, reasoning and the wait for the model’s next text or action. **Working** means a tool, web search, command or agent is running. Click it to open the turn’s steps. Its shortcut menu has **Show Task Status**, with shortcuts to running agents and commands; before there are steps, a click shows the same. Open a command to see the actual input and result. Public reasoning summaries from the provider appear as expandable headings. Progress updates use a softer text color than the final answer. The time below a finished reply uses your Mac’s time zone. Hover over it for the date and seconds. Older replies use the recorded message time. New text fades in as the reply arrives. With Reduce Motion or VoiceOver enabled, each update appears immediately. Reduce Motion also stops the turning strands and pulsing action icons.

Approvals, questions and the wake control appear above the message field.

During a timed pause, **Sleeping** shows hours and minutes, then minutes and seconds below one hour. The last minute counts down in seconds. When Helix waits for a command or agent, it shows what it’s waiting for and any time limit. The steps stay open in the chat, along with Astra’s next step when supplied. Click the indicator for details, running work and **Wake**. **Wake & Send** resumes the same task with your message. Either action ends the wait early and leaves background commands running. If the original deadline still applies, Helix tells Astra to set a new wait. Stopping the task also stops ongoing work. In-chat timers do not wake sleeping hardware. Check [Scheduled Tasks](../Planner/README.md) to request a Mac wake.

Ask Astra to [download a file in the background](../../docs/runtime.md#downloads). A regular Bash command handles the transfer, including redirects, query parameters and the chosen destination. Follow it in **Activity** like any other background command. The service resumes the chat when the command ends.

## Sidebar and activity

- **View → Working Memory** opens the chat’s saved `memory.md`. You can also open it from the **Memory** tab of the side panel, the context gauge or **Quick Open**. Use the code button to view the Markdown source. Under **Versions**, select an earlier version to read it without affecting future requests. **Show Latest** returns to the current notes. The pencil edits the current notes and saves them as a new version, which Helix reads from its next request. If Helix changes the notes in the meantime, your text stays in the editor above its version and nothing is replaced until you save again. The undo button takes back your edit while it is the latest version.
- Drag the sidebar’s edge to resize it between 220 and 380 points (264 by default). Helix saves the width when you release the divider. The icons at the top find chats (⌘K), open **Schedules** (⌘2), show archived chats (⌘4) and hide the sidebar (⌘B).
- The sidebar starts with your own sections. A chat moves to **Needs You** until you answer its last question or approval request. It then returns to its group. If you hide **Needs You**, chats stay in their usual groups. Below it chats are grouped under **Pinned**, **Projects** and **Chats**. A project shows its five latest chats, plus any at work, until **Show More**. **Add Section** makes a group by topic that is independent of projects. Drag a chat into it, or use **Move to Section** in the chat’s shortcut menu. **+** beside a section’s name starts a chat there. Click the dot beside a section to pick a color or icon. Pick the same icon again to return to a dot. The shortcut menu lets you rename, move or remove the section. Removing a section keeps its chats. A pin takes precedence over a section, and a section over a project. Sections are stored by the interface in `sections.json` beside `sidebar.json`; the service does not read them. **Pinned** appears only when a matching chat is pinned. Select a section or project heading to collapse it. Helix remembers these choices. Searching temporarily reveals matches. Use a chat’s shortcut menu to **Pin Chat** or **Unpin Chat**. A project chat shown outside its project carries the project’s name. Empty **Chats** stays hidden when there are other chats.
- Under the pointer a chat shows **⋯**, the same menu as a right click, and **Archive Chat**, which moves it out of the list. Click the box at the top of the sidebar or press ⌘4 to switch between archived chats and the regular list. **Undo** appears for a few seconds. Search and Quick Open still find archived chats. A new message or scheduled task brings a chat back to its place, pin and section included. A chat at work or waiting for you can’t be archived. The archive is stored in `archive.json`, which older versions ignore.
- **Customize Sidebar** (beside **Add Section**, in the **View** menu and in a group’s shortcut menu) turns the list into an editor. Drag groups into order, hide them with the eye, add **Running**, or choose compact rows. You can also drag headings directly in the chat list. Right-click a built-in heading and choose **Section Color** to add or remove a dot. The icon of a section opens its name, icon and color, and **Remove Section**. Esc or **Done** returns to the chats. A row at the end counts hidden groups and shows a dot when one has news; search still finds their chats. The arrangement is stored in `layout.json`. Helix saves sidebar changes in the background. If a write fails, the sidebar returns to the last saved settings and Helix shows a warning.
- A chat at work shows its strand with a dot in each running agent’s color. A waiting chat shows its wake time when it has one. An amber dot takes priority when a question or approval is pending. A dot in the accent color marks a completed root task until you open that chat in the foreground. A task finishing while you read the chat is already seen. The interface stores only the chat and run IDs for these markers in `viewed-results.json`.
- Click your name at the bottom of the sidebar to open the account menu. If you’re signed in to more than one ChatGPT account, choose **Switch to** followed by the account name. You can open **Settings** from the same menu or by pressing ⌘, on the keyboard.
- The activity button in the toolbar shows how many agents and background commands are active. Its strand stays still while the icons in the chat pulse. Click it to open a panel with **Activity**, **Changes** (in a project chat) and **Memory** tabs. Each chat returns to its last tab. The button at the top of the panel reorders and hides tabs. Drag the panel’s edge to resize it between 320 and 560 points; double-click restores 376. It stays open until you close it and covers the chat when there is no room beside it. **Activity** starts with a timeline of the last run when it used agents or background commands. Running agents and commands appear above recent results. The service keeps up to 20 recent agents and 20 recent jobs in the list. Stop an agent or a controllable command from its row or detail; other work keeps going. Select an agent to read its assignment, conversation, actions and result. **Show Working Folder** reveals the folder from that run. Selecting a command shows output, saved sources and live process controls. Only interactive processes accept input.
- Press ⇧⌘B to toggle the [browser](../Browser/README.md). Drag its left edge to resize it, even when it overlays the chat in a narrow window. Double-click the divider to reset its width. Activity sits below the browser. **Expand Panel** fills the window with the current tab. **Restore Panel** brings the other panes back. Hiding the panel keeps tabs open and leaves Astra’s browser running.
- **View → Watch Browser** opens a separate window for Astra’s tabs. Move it to another desktop to watch from there. Closing it hides it while work continues. The eye in the chat opens the same window when there are tabs. Click the task page or choose **Take Control** to pause automated input. Use **Resume Control** when you’re done.
- The [context gauge](../Settings/README.md#usage-limits) beside the model shows how much of the context window the last reported input used. Click **Context** for the last input, its cached share, **Compact context** and **Working memory**. Click **Usage** to its left for ChatGPT limits, this chat’s cache hit rate and estimated token cost at Standard API rates. Open **Details…** in Usage or press ⇧⌘U (**View → Usage Details…**) for the breakdown by task and agent and the local history size. It also shows the last 30 days in all saved chats: tokens by day, by project and by chat, and the tools with the largest results. Tool sizes are estimates from the length of the text, four bytes to a token, and leave out images. Hold the pointer over a figure for exact counts.
- **Settings → Appearance** picks a [theme](../../docs/design/themes/README.md) and follows the Mac by default. Choose **Light** or **Dark** to set the mode for Helix. Choose a white or black **Dock icon** independently of the window mode. Font changes have a live preview. **View → Chat Font** switches between [Inter](../../assets/macos/Fonts/README.md) and the macOS system font. ⌘+, ⌘− and ⌘0 adjust the conversation from 13 to 22 points and reset it to 14. Text, tables, code, the editor and child conversations scale together. Markdown headings, lists, quotes and tables use native controls. Wide tables scroll independently. Code blocks offer copying and wrapping for long lines. Links and numbered citations remain available in the text. Use the source count to expand the list of references.

## Choosing a project

Click **Choose project** above a new message or use the project control in the conversation header. Press ⇧⌘P to open the picker from the keyboard. Select an existing project or choose **New Project…** to create one for this chat. Use **Add Folders…** to select one or more separate directories, or let Helix create a folder. The first folder in the list becomes the primary folder where commands start. **New Project…** in the sidebar or ⇧⌘N starts the project with a new chat.

To change the list later, choose **Project Folders…** in the sidebar project’s shortcut menu or the chat header’s project menu. The primary folder stays fixed. You can add folders for future tasks, including scheduled runs. Finish or stop active tasks before removing folders. Removing a folder leaves the files and working copy on disk. Reattach the same path to recover pending changes. Project folders cannot overlap.

For a Git project, choose **New Worktree** above a new chat’s message field to give it a [separate checkout and branch](../../docs/git.md#give-a-chat-its-own-branch). Open the branch badge to manage the checkout. Archive and Delete keep its files and branch.

Use **×** in a new draft or **Unlink Project** in the header of an existing chat. Its history, draft and explicit attachments stay with it. Available tools stay enabled when you move the chat. Files stay where they were created. Finish or stop active work before changing projects. Scheduled chats and chats with a worktree stay in their project.

The first standalone task creates a local folder at `~/Library/Application Support/org.helix.desktop/chats/<chat ID>/workspace`. Choose **Show Chat Files** in the chat’s shortcut menu to reveal it. **Export Chat…** in the same menu saves the messages, answers and replies as Markdown or JSON, with attached files in a folder beside it if you want them. The chat’s folder survives unlinking. Deleting the chat removes its private folder. Use `$HELIX_SCRATCH` for temporary command files and the shorter `$TMPDIR` for sockets. Each run gets its own directory in `~/.helix/scratch/`. Helix deletes that directory 30 days after the run ends. The service checks on startup and hourly while running.

## Working copies and Changes

By default, each external folder gets its own working copy, an APFS clone of the folder. Edits stay in the copy until you review them. Choose **Review Changes…** in the project’s shortcut menu, or **View → Review Changes** for the open chat’s project, to open the Changes panel beside the chat. Choose the folder to review at the top of the panel. It lists each changed file with its status, warns about files changed in the original since the copy was made and files that can run code (git hooks, build scripts, `.envrc`), and shows the selected file’s diff. Nothing is checked at first. Check the files you reviewed; **Apply Selected** copies them to the original folder, exactly as reviewed. A file that changes after you checked it loses its check, and one that changes after you loaded the list is skipped, so review it again. Binary, very large and linked files are listed but never applied: copy them yourself after checking. **Discard All…** replaces the copy with a fresh clone of the original and fails while a task runs in the project. **Trust Project…** makes tasks edit the original folders directly and run project code in them. This applies to all current and future folders in the project. **Stop Trusting Project** returns external folders to working copies.

To drop edits to one file, choose **Discard…** on its row. This restores the version from when the working copy was made. You lose the edits in that copy. The original folder stays unchanged.

### Review changes

Choose **Review…** at the top of the Changes panel, or type `/review` in a project’s chat, to have a new agent look for defects. Pick the uncommitted changes, the commits of the branch since its base, or one commit. Leave the branch or commit empty for the default branch or the last commit. The agent does not see the chat, so it judges the code without your or Astra’s reasoning. Astra checks its findings and answers with the severity, a link that opens the file at the line, and what goes wrong. Nothing is changed.

The review covers the folder that tasks work in, which is the working copy if the project has one. It uses Git. In a working copy without Git, uncommitted changes are compared with Helix’s copy of the original, which Protected Mode does not let the agent read. The other two choices need Git. A merge commit is compared with its first parent. A review is an ordinary task and uses your plan like one. If you have a saved prompt named `review`, `/review` inserts that prompt and the button in the panel still starts the built-in review.

### Rewind a chat

In an unscheduled chat, hover over the message that started a turn and choose **Rewind…** beside its time. Review the preview before confirming. Helix moves the later conversation, including that message, to a separate chat marked **(before rewind)**.

**Also restore project files** can affect edits you or others made since that message. Check the file list first. A rewind leaves sent mail, web actions, background processes, Git history and changes outside the project in place.

Choose **Git** at the top of **Changes** to commit, push and open a pull request from the chat’s worktree or the project’s own folder. See [Git panel](../../docs/git.md).

## Window and data controls

- Long chats open with recent activity. Choose **Show earlier activity** at the top of the chat to load the previous page. The interface keeps the current reading position as it adds older events. While you follow new messages at the bottom of a long chat or subagent transcript, older activity moves back behind the paging button. Scrolling up preserves the loaded pages. A chat with loaded interactive objects keeps them mounted in its history to preserve local state. Open questions and controls for ongoing work remain available even when the original event is on an earlier page.
- **Close** leaves the menu bar interface available. **Quit Interface** closes the interface and leaves the service running. Reopen Helix to reconnect. Draft text and scroll positions survive a chat switch in this interface session. Ordinary quits save the selected chat identifier and discard unsent drafts. **Update & Restart** and **Restart Helix** under Browser & Mac → Mac control restore unsent chat drafts without sending them.
- **Stop Helix Service…** interrupts active work and turns off background launch and the optional wake service after confirmation. Settings remains available while stopped. **Start Service** reconnects in the current login session. Re-enable background launch separately if needed.
- The project and chat shortcut menus offer permanent deletion of local history. Deleting a project also removes its schedules. Stop active tasks first. Save private files and apply changes first. Deletion removes managed workspaces and working copies. Linked originals and Git worktrees stay on disk. Deleting a schedule keeps its files. Deleting its last chat afterwards removes the task folder. To preserve data when removing Helix, stop the service, quit the interface and remove the app bundle, leaving `~/Library/Application Support/org.helix.desktop`, `~/.helix` and any project folders in place.
- ⌘K or ⌘F focuses chat search, even when the sidebar is hidden. ⇧⌘K opens **Quick Open** to search chats, commands and saved prompts. From two characters it also finds words in the messages of every chat, archived ones included, and opens the chat at that message. **Jump to latest** returns to the newest activity.
- **Quick Entry…** ([QuickEntry.swift](QuickEntry.swift)) is a panel that takes the keyboard without activating Helix, so the app underneath stays in front. Its global shortcut ([QuickKey.swift](../Settings/QuickKey.swift)) is off until chosen in **Settings → Background** and needs no macOS permission. The model button opens the same effort and speed picker as chat. Its choices apply only to this draft. Esc keeps the draft in memory. An update moves the text, files and choices to an unsent chat. After the fixture build, `/usr/bin/python3 -B macos/UI/Tests/check-quick-entry.py` checks which chats quick entry starts.
- ⌘1 returns to the chat, ⌘2 opens **Schedules**, ⌘3 jumps to the next chat waiting for an answer or approval, even if **Needs You** is hidden, and ⌘4 toggles **Archived Chats**.
- ⌘B toggles the left sidebar and ⇧⌘B toggles the browser. With your browser panel focused, ⌘W closes the selected tab. In Astra’s Browser, ⌘W hides the window. Native notification permission is requested only when you choose **Enable Notifications…** in the Helix menu or **Allow…** in **Settings → Background**. That page also chooses what Helix reports: questions, approvals and tasks over a minute that finish or fail while another app is in front, only what needs you, or nothing. A click opens the chat. Stopped tasks, subagents and tasks that ended while the interface was not running are not reported. The app sends the notifications, so it must be running; its window can be closed.

## Updates

**Helix → Check for Updates…** checks the configured source. A local-only build looks for signed packages prepared on this Mac. When a verified update is ready, an up arrow appears beside your name or in the title bar if the sidebar is hidden. Click it to update and restart Helix. If work is active, Helix waits until it can pause safely. You can cancel the queued restart until the installer takes over.

A restart saves unsent draft text, attachment paths, unanswered free-text choices and the selected view in a temporary owner-only file. The new interface removes the file after restoring the drafts and confirming the service is healthy. The restored session has the same tools as a new session. Reviewing a draft never sends it. Other quits do not save drafts.

## Isolated checks

`scripts/build.sh --fixture` builds a separate application with a deterministic provider. It needs `HELIX_FIXTURE=1` and `HELIX_HOME` pointing to a private temporary directory. The normal build excludes the smoke driver and ignores these overrides.

Run `macos/UI/Tests/check-effort.sh` for the picker geometry regression, `macos/UI/Tests/check-sections.sh` for chat sections, `macos/UI/Tests/check-list-merge.sh` for changed chat and project lists, `macos/UI/Tests/check-daily.sh` for the daily cards, `macos/UI/Tests/check-markdown.sh` for rendering, `macos/UI/Tests/check-source-icons.sh` for icon request privacy and `macos/UI/Tests/check-theme.sh` for theme contrast and persistence. Run `/usr/bin/python3 -B macos/UI/check.py` after the fixture build. It creates a private temporary service and tests first use without a project, private workspace creation, changes of project, marked text, draft isolation, a single Return submission, Command-B with the editor focused, question buttons and draft recovery after a skip, the menu bar template, a pending question beyond the initial activity page, artifact retention and unread results, scrolling through a long answer, stable viewport height during paging, inline tools, subagents and the update checkpoint. The accessibility checks start without restoring macOS windows from previous fixture runs. They still exercise Helix’s own state handoff without replacing the bundle. It does not verify VoiceOver or a hardware IME.

`macos/UI/Tests/keyboard.py` sends keys, clicks and drags only to the fixture window. It checks Quick Open, saved prompts, a schedule sheet, questions, the narrow sidebar and browser resizing. The fixture stays inactive, so for Quick Open it asks the key monitor itself. Name a check to run it alone.

The fixture-only smoke driver reads a JSON array from `$HELIX_HOME/smoke.json` when `HELIX_UI_SMOKE` points to that exact file. Results go to `smoke-results.json` in the same directory. It can capture only its own window content, inspect in-process accessibility labels and exercise its own text editor. No desktop screenshots, global keystrokes or system permission changes are needed. `quit` ends the interface, whereas `stop` asks the service to exit. The [load experiment](../../docs/load.md) uses this path.

### Smoothness

`macos/UI/Tests/smoothness.py` watches the fixture window while a scripted reply streams. It needs a release fixture and an unlocked screen, brings the window to the front without taking the keyboard, and drives no other app.

```sh
scripts/build.sh --fixture --release
/usr/bin/python3 -B macos/UI/Tests/smoothness.py stream typing
```

The scenarios are `stream`, `reading`, `typing`, `agents`, `switching`, `opening`, `returning`, `scrolling` and `waiting`. Each prints one JSON line, `returning` prints one before and one after. `main_cpu_ms` is the processor time of the main thread. `update_ms` covers the passes that took in a snapshot or changed the chat, and `slowest` splits the longest of them by phase. `busy_ms` lists how long each pass of the main run loop took, and `busy_over_16` counts the passes longer than one frame at 60 Hz. `key_ms` runs from the moment a key was due to its text on screen, `open_ms` from choosing a chat to its first drawing. `opening` goes through three long chats several times and lists every opening in `opened_ms`. `height_drops` and `backward_shifts` list jumps of the page, and `gap_max` is its largest distance from the end.

The chat is an AppKit list (`TranscriptView.swift`, filled by `TranscriptCells.swift`). Prose, code and tables are AppKit views (`MarkdownNative.swift`, `MarkdownCode.swift`, `MarkdownGrid.swift`); formulas, diagrams, views and the other rows are SwiftUI, each in a cell of its own. SwiftUI also draws code and tables inside quotes, framed code blocks and headings in Palatino or fonts with extra leading. VoiceOver gets the SwiftUI version of everything. Only the parts near the window have views, as do only the rows near it in a table of more than 60; the other parts have a guessed or measured height. The place of the reader is one line of one part, kept in the same pass as every change (`TranscriptLayout.swift`). Streamed text goes from the stream to the list without a SwiftUI update, and is parsed on another thread. With VoiceOver on, every part has its view.

`macos/UI/Tests/check-transcript.sh` makes random changes to the layout and checks that the reader's line never moves. `macos/UI/Tests/transcript.py` checks the list in the fixture window: returning to a chat, growth, a streamed reply against rows made anew, resizing, steps, sources, clicks in rows, code blocks and tables, long tables, scroll bars that become visible, selection, keyboard scrolling, sending, views, earlier pages, VoiceOver (with `HELIX_UI_VOICEOVER=1`, a fixture switch) and one composer for all chats, whose commands, popovers and hover stay with their chat. It also checks the service entry of the status menu. Name a check to run it alone.

To compare two versions, pass `--app` twice and `--runs 5` on a quiet Mac. The order alternates between runs.
