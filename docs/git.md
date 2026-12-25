# Git panel

Open **Changes** in the side panel and choose **Git**. It works on the project’s own folder, including the folder behind a working copy, and shows the whole repository that contains it.

- **Files.** Staged and unstaged files with buttons to move one or all of them. Double-click a file to open it.
- **Commit.** Commits the staged files with your message. If a task stages something else or commits before you click, Helix refuses and shows the new list.
- **Push.** The remote, its address and the branch are shown beside the button. Helix always pushes to the branch of the same name, so a branch created from `origin/main` never lands in `main`. The first push sets the upstream if there is none.
- **Pull request.** Opens one from the title, description and base you enter. For an open one it shows the checks and the unresolved comments. **Send to Chat** adds a comment or a failed check to your message as a quote. Nothing is sent until you send the message.

Helix runs your own `git` and `gh` with their configuration, hooks and sign-in. It stores no token. Opening the view or pressing **Refresh** reads the folder and asks GitHub about the current branch. Other commands run only when you click a button. The view adds nothing to model requests until you choose **Send to Chat**. In Protected Mode it is off, because these commands run outside the sandbox.

## Limits

- No force push, merge, pull, fetch, branch switching or conflict resolution. Ahead and behind counts are as of the last fetch or push.
- `git` and `gh` cannot ask questions here. A push over HTTPS needs a credential helper, an SSH key with a passphrase needs an agent, and commit signing needs a graphical PIN prompt.
- Pull requests, checks and comments need [GitHub CLI](https://cli.github.com) and `gh auth login`. Other hosts get everything up to the push.
- `gh` decides which repository receives the pull request. With several remotes, run `gh repo set-default` once.
- A branch counts as published when the repository has its remote-tracking branch. A custom fetch setting that skips it leaves **New Pull Request** disabled.
- Each list shows the first 1,000 files. An untracked folder is one row. Comments show the first 200, and line comments come from the last 100 threads.
- A commit or push stops after 9.5 minutes, including its hooks. Reads stop after 30 seconds.
