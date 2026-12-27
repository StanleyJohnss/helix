# Git panel

Open **Changes** in the side panel or the Workspace and choose **Git**. The path at the top tells you which checkout you’re looking at. For a regular chat this is the project’s original folder. If tasks edit a working copy, apply their changes in **Review** before you commit.

## Give a chat its own branch

In a new chat, choose a project whose primary folder is in a Git repository. Click **New Worktree** above the message field. Keep the suggested branch or enter a new name. **Start from** accepts a branch, tag or commit. Click **Create Worktree**. Git checks out the selected commit in a separate folder under `~/.helix/worktrees/<project ID>/<worktree ID>`. Uncommitted files in the original checkout stay there.

The branch badge shows a dot for local edits and an up arrow for commits ahead of the base. Astra’s commands and subagents start in this checkout. A project rooted in a subfolder opens at the same subfolder in the new tree. Additional linked folders keep their existing working-copy or trust settings.

- **Task** shows [edits from one task](../macos/UI/README.md#working-copies-and-changes) in the project folder. Choose **Undo** to reverse those file edits. The index and branch history stay intact.
- **Review** shows changes since the starting commit, including later commits, staged and unstaged edits and untracked files. There is no copy-back step.
- **Git** stages, commits and pushes this chat’s branch. A new pull request targets the base branch when one was selected. Check the base field if you started from a tag or commit.
- Click the badge or open **Project Folders… → Git Worktrees…** to find a checkout, open its chat or draft, show the folder in Finder or copy the path. Starting another project chat leaves isolated drafts available here.

Archiving or deleting a chat keeps the worktree and branch. A deleted chat leaves a checkout with no linked chat. **Remove Worktree** is available when the checkout is idle and clean, has no ignored files and its commits are merged or published. Helix checks local Git references without fetching. The branch stays in Git. Further messages in a detached chat use the project’s normal folder settings. If you moved the worktree yourself, **Detach** only clears Helix’s link to the old path.

Deleting the project also leaves the checkouts and branches on disk. Use `git worktree list` in the repository to find them.

## Review a change

**Files** shows added and removed line counts where Git has a text diff. Click a file for its diff. Double-click to open it in the workspace. **Review** uses the same diff viewer for the working copy. Opening a file or asking about it there uses the reviewed copy, including files you haven’t applied. A deleted file opens from the original folder. **Unified** shows old and new line numbers together. **Side by Side** aligns replacements and highlights the part of each line that changed. A narrow panel falls back to Unified. Widen the panel or choose **Expand diff** to see both columns. Use **Hide unchanged lines** to focus on edits or **Show patch headers** to inspect the original file metadata.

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

Helix runs your own `git` and `gh` with their configuration, hooks and sign-in. It stores no token. Opening **Files**, reading history or refreshing a local diff does not query GitHub.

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
