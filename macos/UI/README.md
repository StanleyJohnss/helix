# Helix on macOS

The Rust desktop launcher links the AppKit and SwiftUI client as one object. The interface does not own the conversation database or run tools. It sends commands over the [local transport](../../docs/ipc.md). WebKit browsing and native controls live in the visible user session.

## First use

1. Build with `scripts/build.sh` and open `dist/Helix.app`. This starts the service in the current login session. **Settings → Background** controls launch at login and the separate, optional wake helper. Neither is registered on first launch.
2. Open **Helix → Settings → ChatGPT** and choose **Continue with ChatGPT**. Complete authorization in your browser. Check that the catalog shows GPT-6.3 Astra for the selected account. **Test** spends plan usage on a public example. **Manage usage** opens ChatGPT settings. Missing access or a missing model prevents requests.
3. Choose **New Project** or press ⇧⌘N. Use a new folder managed by Helix or choose a separate existing project directory. A project starts with a new chat. Use ⌘N for another conversation in the selected project.
4. Select **Custom** for the tools a task needs. The choices remain visible in that chat until the interface quits or the account changes. Workspace access allows commands and edits. Web search can use a separate public topic. Keep private details out of that topic. Gmail mutations and selected browser or Mac targets have separate approval prompts.
5. Attach text or image files with **+**. Return sends a message, Shift-Return adds a line. The **GPT-6.3 Astra** control shows **Local** for local continuation. Select native **Persistent** only after the capability test passes. Eligible requests use your ChatGPT plan or credits. See the [official plan UX guidelines](https://developers.openai.com/siwc/ui-ux-guidelines).
6. While work is active, use the composer to add instructions. **Pause**, **Resume** and **Stop** target the current task. Open questions stay above the message field. Use the arrows to switch questions, or fold the card to read the chat. Your answers stay with each question. The sidebar, menu bar and **Questions** reopen the card. Select an option or enter a custom answer, then choose **Send Answer**. Approvals require a choice and **Confirm Decision**. Answered and obsolete questions remain in the activity history.
7. Expand **Worked for…** to review activity. Select a group to inspect its commands and searches. Open a command for its input, scrollable output and exit status. Hover over the Shell panel or use its shortcut menu to copy text or open the saved source. A web search expands into clickable references. Domain initials come from local metadata, so browsing history does not trigger requests to these sites. The ring beside the model opens plan usage. The chart icon opens **Usage and activity** with chat usage, child agents and local history size. Under an agent, choose **Show Agent Files** to reveal its isolated folder in Finder. Review changes before moving them into your project. Interactive objects keep their own state. Their menu offers export and a way to put the selected value into a draft without sending it.

## Window and data controls

- Long chats open with recent activity. Choose **Show earlier activity** at the top of the chat to load the previous page. The interface keeps the current reading position as it adds older events. Open questions and controls for ongoing work remain available even when the original event is on an earlier page.
- **Close Window** leaves the menu bar interface available. **Quit Interface** closes the interface and leaves the service running. Reopen Helix to reconnect. Draft text and scroll positions survive a chat switch in this interface session. Ordinary quits save the selected chat identifier and discard unsent drafts. An update handles drafts separately.
- **Stop Helix Service…** interrupts active work and turns off background launch and the optional wake service after confirmation. **Start Service** reconnects in the current login session. Re-enable background launch separately if needed.
- The project and chat shortcut menus offer permanent deletion of local history. Deleting a project also removes its schedules. Stop active tasks first. Files in the workspace stay on disk. To preserve data when removing Helix, stop the service, quit the interface and remove the app bundle, leaving `~/Library/Application Support/org.helix.desktop` and any project folders in place.
- ⌘1 shows the main window, ⌘2 opens Scheduled Tasks, ⌘3 opens questions, and ⇧⌘B opens the Helix browser. **Take Control** or ⌘. stops automated input when Helix has control. Native notification permission is requested only when you explicitly enable question notifications in the Helix menu.

## Updates

**Helix → Check for Updates…** checks the configured source. A local-only build looks for signed packages prepared on this Mac. When a verified build is ready, the sidebar shows **Update & Restart**, or **Update When Ready** during active work. The latter waits until the running work can pause safely. You can cancel the queued restart until the installer takes over.

A restart saves unsent draft text, attachment paths, public topics, unanswered free-text choices and the selected view in a temporary owner-only file. The new interface removes the file after restoring the drafts and confirming the service is healthy. No tool grants or approval choices carry over. Reviewing a draft never sends it. Other quits do not save drafts.

## Isolated checks

`scripts/build.sh --fixture` builds a separate application with a deterministic provider. It needs `HELIX_FIXTURE=1` and `HELIX_HOME` pointing to a private temporary directory. The normal build excludes the smoke driver and ignores these overrides.

Run `/usr/bin/python3 -B macos/UI/check.py` after the fixture build. It creates a private temporary service and tests marked text, draft isolation, a single Return submission, the menu bar template, a pending question beyond the initial activity page, artifact retention, and the update checkpoint with tool grants cleared. This exercises the state handoff without replacing the bundle. It does not verify VoiceOver or a hardware IME.

The fixture-only smoke driver reads a JSON array from `$HELIX_HOME/smoke.json` when `HELIX_UI_SMOKE` points to that exact file. Results go to `smoke-results.json` in the same directory. It can capture only its own window content, inspect in-process accessibility labels and exercise its own text editor. No desktop screenshots, global keystrokes or system permission changes are needed. `quit` ends the interface, whereas `stop` asks the service to exit. The [load experiment](../../docs/load.md) uses this path.
