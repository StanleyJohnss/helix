# Workspace

Press ⇧⌘B or choose **View → Toggle Workspace** to open tabs beside your chat. Drag the left edge to resize the panel. **Expand Panel** gives the active tab the full window. **Restore Panel** brings back the chat.

## Open a file or page

Press ⌘T with Workspace open, or choose **New Tab** from **+**. Press ⌘L to focus **Search files or enter a URL**.

- Type part of a filename or path. For example, `src/mrs` can match `src/main.rs`. Use ↑ or ↓ to select a result and Return to open it. The search reads names in the chat’s working folder and linked folders, skipping `.git`, `target` and `node_modules`. It does not read file contents or send keystrokes to a search engine.
- Choose **Files** or press ⌘O for the Mac file picker. You can also drop files on the panel. Open a table in [Data Studio](../../docs/design/workspace/DESIGN.md#data-studio) or follow the [gearbox tutorial](../../docs/README.md#try-the-gearbox).
- Enter a domain, an HTTP or HTTPS address, or a local address such as `localhost:3000`. Choose **Web** to skip project suggestions. Submitting a web search sends the search text to Google. The browser toolbar and [DevTools](../Browser/README.md#inspect-a-web-page) appear on web pages.

With focus in Workspace, ⌘W closes the selected tab. Hiding the panel keeps its tabs open. Helix remembers document tabs and recent files across launches. It does not restore terminal sessions or task diffs as files.

## Follow lines from chat

A link such as `Sources/Chart.swift:12-18` opens the existing file tab if there is one and highlights the referenced lines. For relative paths Helix looks in the chat’s working folder first, then its linked folders. A project inside a Git worktree uses the matching subfolder of that checkout.

Local images in replies use the same folders. For example, `![Chart](plots/chart.png)` shows the chart in the chat. Click it to zoom or move between images in that reply. The preview uses the file on disk, not a saved copy. If the file is missing, you’ll see a link instead. Remote images show their description without a download.

Use ⌘F to find text in a document. In a source view, **Edit source** puts the insertion point at the selected line when editing is available. **Show in Finder** reveals the file. A line link into an HTML or Markdown preview switches to source.

## Review changes

Choose **Changes** to see the current chat’s folder. In a repository, **Git** shows staged and unstaged work. **Task** shows the edits recorded for a completed task, including in a folder without Git. **View changes** on an **Edited N files** card opens that specific task. Switching chats updates the tab to follow the new chat.

**Undo** saves a safety snapshot and attempts to reverse only the selected task’s file edits. Other files can be restored even when one file conflicts. Review [what the task records and how Undo works](../UI/README.md#working-copies-and-changes) before undoing overlapping work.

## Use a terminal

Choose **Terminal** to start an interactive login shell in the current working folder. If a new chat has no folder yet, choose a directory in the Mac file picker. Each terminal keeps its own shell and directory when you switch chats. The path above it shows where the shell started. Use `pwd` to check the current directory.

- Use ⌘C to copy selected text and ⌘V to paste. Press ⌃C to interrupt the foreground command.
- **Clear** removes earlier output and preserves the current line. The terminal retains about 10,000 lines of scrollback.
- Switching tabs or hiding Workspace keeps the shell running. When a shell exits, **Restart** opens another in the starting folder.

**Save work before closing a terminal tab or quitting Helix.** Both end the shell and its attached jobs. Jobs that ignore the hangup signal can be stopped forcibly. Background tasks managed by the [Helix service](../../docs/runtime.md) have a separate lifetime.

## Check the panel

Run the following from the repository root with disposable test data. The keyboard and 3D checks use the isolated [fixture build](../../desktop/README.md#isolated-checks).

```sh
macos/Workspace/Tests/check-terminal.sh
macos/Workspace/Tests/check-workspace.sh
scripts/build.sh --fixture --release
/usr/bin/python3 -B macos/UI/Tests/keyboard.py workspace_search browser_resize
macos/Workspace/Tests/check-solid.sh "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/helix-service"
```
