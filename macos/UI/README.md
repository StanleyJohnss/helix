# Helix on macOS

The Rust desktop launcher links the AppKit and SwiftUI client as one object. The interface does not own the conversation database or run tools. It sends commands over the [local transport](../../docs/ipc.md). WebKit browsing and native controls live in the visible user session.

## First use

1. Build with `scripts/build.sh` and open `dist/Helix.app`. This starts the service in the current login session. **Settings → Background** controls launch at login and the separate, optional wake helper. Neither is registered on first launch.
2. Open **Helix → Settings → ChatGPT** and choose **Continue with ChatGPT**. Complete authorization in your browser. Check that the catalog shows GPT-6.3 Astra for the selected account. **Test** spends plan usage on a public example. **Manage usage** opens ChatGPT settings. Missing access or a missing model prevents requests.
3. Choose **New Chat** or press ⌘N. The chat opens immediately under **Chats**, even when no projects exist. Use **Choose project** above the message field to link it later. To start a chat inside an existing project, use **+** beside the project name.
4. Select **Custom** for the tools a task needs. Tool access resets when the project or account changes or the interface quits. **Workspace** allows commands and edits in the selected project or, for a standalone chat, in its own private folder. Extensions require a project. Web search can use a separate public topic. Keep private details out of that topic. Gmail mutations and selected browser or Mac targets have separate approval prompts.
5. Attach text or image files with **+**. Return sends a message, Shift-Return adds a line. The **GPT-6.3 Astra** control shows **Local** for local continuation. Select native **Persistent** only after the capability test passes. Eligible requests use your ChatGPT plan or credits. See the [official plan UX guidelines](https://developers.openai.com/siwc/ui-ux-guidelines).
6. While work is active, use the composer to add instructions. **Pause**, **Resume** and **Stop** target the current task. Open questions stay above the message field. Use the arrows to switch questions, or fold the card to read the chat. Your answers stay with each question. The sidebar, menu bar and **Questions** reopen the card. Select an option or enter a custom answer, then choose **Send Answer**. Approvals require a choice and **Confirm Decision**. Answered and obsolete questions remain in the activity history.
7. Expand **Worked for…** to review activity. Select a group to inspect its commands and searches. Open a command for its input, scrollable output and exit status. Hover over the Shell panel or use its shortcut menu to copy text or open the saved source. A web search expands into clickable references. Domain initials come from local metadata, so browsing history does not trigger requests to these sites. Interactive objects keep their own state. Their menu offers export and a way to put the selected value into a draft without sending it.

## Sidebar and activity

- The sidebar groups chats under **Pinned**, **Projects** and **Chats**. Select a section or project heading to collapse it. Helix remembers these choices. Searching temporarily reveals matches. Use a chat’s shortcut menu to **Pin Chat** or **Unpin Chat**. A pinned project chat appears once and keeps its project. Hover for its project name.
- The list button in the upper right shows **Subagents** and **Background commands** for this chat. Its count covers unfinished work. Each section lists active items first, followed by up to 20 recent results. Expand the list to see more than four. Select an agent for the assignment, result and **Show Agent Files**. Select a command for output, saved sources and live process controls. Only interactive processes accept input.
- The right sidebar button or ⇧⌘B toggles the [browser](../Browser/README.md). It keeps the tabs when hidden. Drag the divider to resize it. On narrow windows the browser overlays the conversation. Opening activity details replaces the browser panel. Hiding the browser during automation hands control back to you.
- The [limit indicator](../Settings/README.md) beside the model shows the smallest available percentage and its time to reset. Hover for all periods or click to inspect the usage page. Use **View → Usage and Activity** or ⇧⌘U for this chat’s token counts, child runs and local history size.

## Choosing a project

Hover over **Choose project** or the project name to see the available projects. Click the name or press ⇧⌘P to open the picker from the keyboard. Select an existing project or choose **New Project…** to create one for this chat. Choose a separate existing directory or let Helix create a folder. **New Project…** in the sidebar or ⇧⌘N starts the project with a new chat.

Hover over the linked name and click **×** to unlink the chat. Its history, draft and explicit attachments stay with it. Changing projects clears tool access and the public search topic. Files stay where they were created. Finish or stop active work before changing projects. Scheduled chats stay in their project.

The first standalone task with **Workspace** access creates a local folder at `~/Library/Application Support/org.helix.desktop/chats/<chat ID>/workspace`. Choose **Show Chat Files** in the chat’s shortcut menu to reveal it in Finder. The folder stays on disk after linking a project or deleting the chat.

## Window and data controls

- Long chats open with recent activity. Choose **Show earlier activity** at the top of the chat to load the previous page. The interface keeps the current reading position as it adds older events. Open questions and controls for ongoing work remain available even when the original event is on an earlier page.
- **Close Window** leaves the menu bar interface available. **Quit Interface** closes the interface and leaves the service running. Reopen Helix to reconnect. Draft text and scroll positions survive a chat switch in this interface session. Ordinary quits save the selected chat identifier and discard unsent drafts. **Update & Restart** and **Restart Helix** in Browser & Mac restore unsent chat drafts without granting tools or approving actions.
- **Stop Helix Service…** interrupts active work and turns off background launch and the optional wake service after confirmation. **Start Service** reconnects in the current login session. Re-enable background launch separately if needed.
- The project and chat shortcut menus offer permanent deletion of local history. Deleting a project also removes its schedules. Stop active tasks first. Files in the workspace stay on disk. To preserve data when removing Helix, stop the service, quit the interface and remove the app bundle, leaving `~/Library/Application Support/org.helix.desktop` and any project folders in place.
- ⌘1 shows the main window, ⌘2 opens Scheduled Tasks, ⌘3 opens questions, and ⇧⌘B toggles the browser. **Take Control** or ⌘. stops automated input when Helix has control. Native notification permission is requested only when you explicitly enable question notifications in the Helix menu.

## Updates

**Helix → Check for Updates…** checks the configured source. A local-only build looks for signed packages prepared on this Mac. When a verified build is ready, the sidebar shows **Update & Restart**, or **Update When Ready** during active work. The latter waits until the running work can pause safely. You can cancel the queued restart until the installer takes over.

A restart saves unsent draft text, attachment paths, public topics, unanswered free-text choices and the selected view in a temporary owner-only file. The new interface removes the file after restoring the drafts and confirming the service is healthy. No tool grants or approval choices carry over. Reviewing a draft never sends it. Other quits do not save drafts.

## Isolated checks

`scripts/build.sh --fixture` builds a separate application with a deterministic provider. It needs `HELIX_FIXTURE=1` and `HELIX_HOME` pointing to a private temporary directory. The normal build excludes the smoke driver and ignores these overrides.

Run `/usr/bin/python3 -B macos/UI/check.py` after the fixture build. It creates a private temporary service and tests first use without a project, private workspace creation, changes of project and access, marked text, draft isolation, a single Return submission, the menu bar template, a pending question beyond the initial activity page, artifact retention and the update checkpoint with tool grants cleared. This exercises the state handoff without replacing the bundle. It does not verify VoiceOver or a hardware IME.

The fixture-only smoke driver reads a JSON array from `$HELIX_HOME/smoke.json` when `HELIX_UI_SMOKE` points to that exact file. Results go to `smoke-results.json` in the same directory. It can capture only its own window content, inspect in-process accessibility labels and exercise its own text editor. No desktop screenshots, global keystrokes or system permission changes are needed. `quit` ends the interface, whereas `stop` asks the service to exit. The [load experiment](../../docs/load.md) uses this path.
