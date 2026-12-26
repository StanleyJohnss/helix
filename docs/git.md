# Git panel

Open **Changes** in the side panel and choose **Git**. It works on the project’s original folder, whose path is at the top, and shows the whole repository that contains it. Tasks in a project with a working copy edit the copy, so apply their changes in **Review** before you commit.

## Review a change

Click a file in **Files** for its diff. Double-click to open it in the workspace. **Review** uses the same diff viewer for the working copy. Opening a file or asking about it there uses the reviewed copy, including files you haven’t applied. A deleted file opens from the original folder. **Unified** shows old and new line numbers together. **Side by Side** aligns replacements and highlights the part of each line that changed. A narrow panel falls back to Unified. Widen the panel or choose **Expand diff** to see both columns. Use **Hide unchanged lines** to focus on edits or **Show patch headers** to inspect the original file metadata.

In a local Git diff, **Stage Hunk** moves one block into the index. Select changed lines with the checkboxes to stage just those lines, even across blocks. To stage a replacement, select both the removed line and its replacement. **Unstage** moves changes out of the index and leaves the file on disk alone. Refresh if the file or index changed since you opened it. Helix rejects overlapping stage, unstage, discard and commit operations in the same checkout. Separate worktrees can change independently.

**Discard Hunk** permanently removes the selected unstaged change after you confirm it. Discarding the only hunk of a new untracked file deletes that file. Use the buttons in **Files** to stage or unstage a whole file or the entire list. Binary files, renames and changes to file modes need whole-file operations.

## Ask Astra

Click a line number or **+** on a hunk to write a note. Add more notes in other files, including in **History** and **Pull Requests**. The note count at the bottom opens the list so you can edit, remove or uncheck notes. Each note keeps the excerpt you saw, even after a refresh. Unsent notes stay in memory for this session.

**Send to Chat** beside the note count sends the selected notes and quoted excerpts together, leaving any message you were typing alone. With a task running, the notes join its message queue. If the project is outside the current chat, Helix opens a chat for that project. A failed send leaves the notes available for another try. Browsing diffs and writing notes make no model requests.

## Commit, push and inspect history

- **Commit** uses the staged files and your message. If a task stages something else or commits before you click, Helix refuses and shows the new list.
- **Push** shows the remote, its address and the branch. Helix always pushes to the branch of the same name, so a branch created from `origin/main` never lands in `main`. The first push sets the upstream if there is none.
- **History** shows the latest commits on this branch. Choose **Older Commits** for the next page or select a commit to review its files. A merge shows changes against its first parent. **Refresh** starts again from the current head.

## Pull requests

Opening **Pull Requests** asks GitHub about the current branch and lists the repository’s open requests. Select one to read the description, inspect checks and choose a file from the diff. If GitHub declines a large diff, the file list stays available. Refresh the list if the head changed.

For the current branch, you can open a pull request with your title, description and base. On an open pull request, **Send to Chat** next to a failed check or an unresolved GitHub comment adds it to the composer as a quote. You can edit your message before sending it.

Helix runs your own `git` and `gh` with their configuration, hooks and sign-in. It stores no token. Opening **Files**, reading history or refreshing a local diff does not query GitHub. In Protected Mode the Git panel is off because these commands run outside the sandbox.

## Limits

- No force push, merge, pull, fetch, branch switching or conflict resolution. Ahead and behind counts are as of the last fetch or push.
- `git` and `gh` cannot ask questions here. A push over HTTPS needs a credential helper, an SSH key with a passphrase needs an agent, and commit signing needs a graphical PIN prompt.
- Pull requests, checks and comments need [GitHub CLI](https://cli.github.com) and `gh auth login`. Other hosts get everything up to the push.
- `gh` decides which repository receives the pull request. With several remotes, run `gh repo set-default` once.
- `gh` cannot open a pull request from a fork that belongs to an organization. Use GitHub for that.
- A branch from `gh pr checkout` of a fork can be set to push to an address instead of a named remote. Helix shows the address and does not push there.
- A branch counts as published when the repository has its remote-tracking branch. A custom fetch setting that skips it leaves **New Pull Request** disabled.
- Each staged or unstaged list shows the first 1,000 files. An untracked folder is one row. **Send to Chat** on a GitHub comment cuts it at 4,000 characters and adds its link. Comments show the first 200, and line comments come from the last 100 threads.
- A message can carry up to 32 notes and 128 KiB of context. Each note can contain 4,000 characters. Uncheck notes to send them in batches.
- A commit or push stops after 9.5 minutes, including its hooks. Reads stop after 30 seconds. Stopping the service ends a running commit or push.
