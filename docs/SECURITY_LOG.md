# Security work log

This log records what each phase implemented, what changed after review and which issues were open at the time. Later entries supersede earlier ones. The [security plan](SECURITY_PLAN.md) describes the proposed work.

## Phase 1, wave 1

The `security/phase1` branch introduced the following protections.

- A Seatbelt sandbox for the worker in `crates/worker/src/sandbox.rs`.
- `resolve_within` to prevent escapes through symlinks.
- Restrictions on project MCP servers.
- Protected mode.
- Agent tree limits with budget reservations.
- Treatment of `AGENTS.md` as untrusted data. Helix now [applies project instructions](runtime.md) on the user’s behalf, including the `CLAUDE.md` fallback.
- OAuth `state`.

### Review fixes

- Enabling protected mode stopped running tasks and MCP sessions.
- Tasks received read-only access to notes.
- The sandbox blocked writes to `.git/hooks`. At this stage, renaming `.git` bypassed that rule.
- The home directory could no longer serve as the project root.
- We narrowed access to directories on `PATH`.
- The sandbox blocked Unix sockets even with networking enabled.
- The prompt described the sandbox.

### Phase 1, wave 1 changes after Opus review

- The sandbox restored access to task folders under `~/Library/Application Support` for standalone chats, schedules, scratch files and notes. The service database remained inaccessible.
- Enabling protected mode affected all remaining calls in the current turn and stopped foreground commands running outside the sandbox.
- The service skipped `AGENTS.md` symlinks.
- The sandbox blocked hard links to restricted files. A test covered this case.
- The protected mode description of `workspace` explained sandboxing.

## Phase 1, wave 2

**Working copies** (`crates/worker/src/copy.rs`, `src/copies.rs`). For projects outside Helix storage, the service used APFS `clonefile` to clone the project folder into `projects/<id>/workspace` alongside a baseline clone named `base`. Only the **Changes** panel could apply changes to the original. Each application used the hash of the reviewed version and read files through descriptors opened with `O_NOFOLLOW`. It skipped symlinks, conflicts with the owner’s edits and changes under `.git`, `target` or `node_modules`. The panel flagged files that could execute code. When the copy had no edits or active tasks, the next run refreshed it from the original. **Trust Project** set a marker file and let tasks run in place.

**Dependency fetch** (`workspace {op:fetch, tool:cargo}`). The service cloned the project into a private fetch directory that no other task could modify. It checked every `Cargo.toml` and `Cargo.lock`, accepting only crates.io and paths inside the project. It rejected Git dependencies, other registries, `[patch]` for external sources and `[replace]`. It ran `cargo fetch` on that snapshot from a private `HOME` so Cargo would skip the project’s `.cargo/config`. The sandbox allowed only TCP port 443, excluded localhost and limited writes to `~/.cargo/registry` and `~/.cargo/git`. The names of requested crates still reached crates.io, which publishes download counts. Phase 2 added approval for this disclosure. npm remained unsupported because a project’s `.npmrc` can specify executables.

**Attack tests.** The suite lives in `crates/worker/tests/attacks.rs`.

### Phase 1, wave 2 changes after Opus review

- Calculate the hash, diff and file status from a single read. Previously a task could swap the file between reads.
- Select nothing by default in **Changes** and clear a selection if the hash changes. Skip binary files, files larger than 16 MiB and files the panel did not display.
- Treat `.Git`, `TARGET` and names containing invisible characters as reserved.
- Hold a per-project lock when creating, refreshing, applying or resetting a copy. Refresh it one file at a time to preserve its `.git` directory and build caches. Create directories in the original with mode `0755`.
- Restrict fetch as described above and check the listener’s accept queue in the loopback test.

## Phase 2, wave 1

The `security/phase2` branch added a policy and approval path.

**Policy** (`src/policy.rs`). Every tool call went through `prepare → authorize → execute(Authorized)`. Private fields on `Authorized` let the compiler enforce a policy decision before invoking `work`, background jobs, Gmail, screen access, schedules or extensions. Code Mode callbacks and subtasks used the same `tools::execute` path.

In protected mode, sandboxed commands ran automatically. Both `fetch` and noninteractive `{op:bash, sandbox:false}` required approval. Research, Gmail, screen access, schedules and extensions were unavailable. Behavior outside protected mode stayed the same.

**Approvals** (`src/approvals.rs`, migration 008). A request created a job in the `approval` state and a pending `approvals` row that expired after one hour. The model received a receipt, continued other work and waited on `job:ID`. When the owner chose **Allow**, the service atomically consumed the approval once and executed the saved arguments, bound to a digest, directory and task revision. Denial or expiry failed the job and woke waiters. A new instruction during a run or the end of a task revoked pending requests. Only fetch offered a task-scoped grant. It covered the active root task and its subagents. Schedules never inherited it.

**Audit.** The `audit` table recorded the class, layer and decision, omitting arguments.

**Native approval cards** (`macos/UI/Approvals.swift`). The interface showed a notification, a sidebar indicator and a separate red warning for execution outside the sandbox. Web content in artifacts and the browser could not send approvals. The only message handler accepted `size`, `state` and `error`.

### Phase 2, wave 1 changes after Opus review

- Reject `stdin` on requests to run outside the sandbox. A script passed to `sh` or `python3 -` would be invisible on the card. Strip `background` and display the time limit.
- Have the dispatcher check expiry every 30 seconds even when the UI is closed.
- Fail the job if an approved action cannot start.
- Reject a decision on a paused task without revoking its request.
- Keep the request open when the owner presses Escape.
- Preserve the snapshot if the expiry check fails.

## Plan v3, wave 0

The `security/wave0` branch addressed the nine items in the plan.

1. **Commands.** Protected mode no longer allowed commands outside the sandbox. The service rejected `sandbox:false` and suggested showing the command to the owner. It closed old requests at startup.
2. **Signing key.** The build moved the update signing key from the checkout to `~/Library/Application Support/org.helix.signing/<channel>/` without overwriting an existing key. It refused to proceed if it found two keys. The working copy excluded `.helix-local`. The sandbox blocked both that directory and the new key directory.
3. **Fetch.** Approval for `cargo fetch` used a digest covering every manifest and lockfile. The card listed new packages, existing packages and those whose version Cargo would select. The service rejected dependencies through `target`, `.git`, `node_modules` or links. The fetch sandbox could reach only the local proxy (`crates/worker/src/proxy.rs`), which allowed `index.crates.io:443` and `static.crates.io:443`.
4. **Grants.** Grants expired at task completion, on a new owner message, on a trust change or at restart. Revoking trust stopped tasks working in the original.
5. **Classification.** The `classify` function in `src/policy.rs` listed tool and operation pairs explicitly. It denied and audited everything else. Each task tree could have at most three pending cards. A denial blocked further requests in the same class until the owner sent another message.
6. **Reads.** The sandbox listed readable system folders individually. Only fetch could write to Cargo caches. The sandbox blocked POSIX shared memory except for `apple.shm.notification_center`.
7. **Git.** Each `.git` directory inside the project became read-only. The agent received instructions to tell the owner about worktrees and submodules.
8. **Resources.** Each command had a 128 MiB output limit. Tasks stopped below 2 GiB of free disk space, and a process count limit applied. A unique Mach service name in the profile identified all task descendants through `sandbox_check`, even after `setsid` or clearing the environment. After a service crash the next instance stopped surviving processes.
9. **Cards and data.** Cards displayed invisible, control and bidirectional characters as code points. The service cleared `approvals.args` and `detail` as soon as it resolved or consumed a request.

### Plan v3, wave 0 changes after Opus review

The reviewer reproduced all three bypasses.

- A process that repeatedly forked and exited could outlive the task because its PID changed before the signal arrived. The service began killing each process as soon as it detected it and failing the task with `processes_left` if any survived.
- The fetch card could omit packages because its workspace rules differed from Cargo’s in six cases. Tests cover all six. The card now shows requirements from every manifest in the project, which can include extra entries from directories such as `examples`.
- A bare repository could exist without a `.git` directory. The sandbox blocked creation of a file named `HEAD` in the project.

Mutation tests confirmed that removing each of the following protections caused the corresponding test to fail. They covered the ban on `.git` writes, the signing key read restriction, process cleanup, the shared memory restriction and the narrow list of readable directories.

### Known limits after wave 0

- In a trusted project, a task could prepare a directory containing `.git` in a temporary location and move it into the project. The same applied to bare repositories. Existing bare repositories and submodule files had no protection.
- Agents could not run `git init` inside a project.
- macOS provided no memory limit, and there was no default time limit. The process limit applied to the entire user account. A fork bomb could prevent other commands from starting while it ran.
- The sandbox blocked `~/.cargo/config.toml`. Cargo could fail for users with that file.
- Protected mode could not fetch npm or SwiftPM dependencies. Programs installed with Homebrew worked, though the `brew` script itself could not run.
- The audit log had no retention cutoff.

### Issues open at the time

- **Working copy refresh.** A copy with local changes did not refresh from the original. Edits by the owner in the original would become conflicts.
- **Database locking.** Creating and comparing a copy held the database lock at run startup. Very large projects slowed down the service. For projects with more than 300,000 files, the service skipped comparison and used the copy as it stood.
- **Project MCP servers.** Server configurations tied to the original project path did not match the working copy’s path.
- **Time-of-check to time-of-use race in `resolve_within`.** The service checked the path before opening it in a later step. The review rated the risk low because patching ran inside the sandbox and access was already unrestricted outside protected mode.
- **Protected mode off by default on new installations.** The owner chose this default on December 22, 2026. Existing installations retained their setting. An unreadable setting enabled protection. With protection off, the prompt provided most of the defense against injection.
- **Sandbox tied to protected mode.** Tasks ran without isolation when protection was off. The plan called for a separate sandbox mode with network access.
- **No interface notification** when an update enabled protected mode. Schedules continued to run.
- **New project MCP servers** could start without approval tied to a configuration digest outside protected mode (phase 3).

## Wave 1A. Simulating a compromised model

`src/attacks.rs` simulated a compromised model using the real coordinator. Probes targeted a secret file, another project’s copy, the original project, the service database, `LaunchAgents`, TCP and UDP ports, mail, calendar, search and Mac control.

The suite ran the same probes through nine paths. These covered a command, a background command, an interactive command, forged arguments, Code Mode, a Code Mode callback, a nested script, a background script and a subagent. Every path had to succeed with protection off and fail with protection on. Adding a tool or operation without a corresponding probe failed the test.

`python3 scripts/mutations.py` removed 26 protections one at a time in project copies and expected a test failure each time. The run took about two minutes. The tests require `rg` on `PATH`.

### Findings and fixes

- **Working directory replacement.** A task could rename its directory and replace it with a symlink. Its next command could then write to the link target, such as `~/Library/LaunchAgents`. The sandbox now prevents tasks from deleting or creating the granted directory itself. The service rejects a symlink in place of the working directory.
- **Network access from HTML artifacts.** Pages opened without a click. Their content security policy left WebRTC, `preconnect` and `dns-prefetch` available, so a page could send project contents outside Helix. WebKit now blocks all page requests and disables WebRTC.
- **Attachments through links.** A reviewer found that a task could place a symlink named `report.txt` to an unrelated file in its directory and ask the owner to attach it. The service would read the target and send it to the model. Attachments from the working directory now have to resolve inside it. The service also rejects a link substituted between validation and reading.

### Limits after wave 1A

- The file picker no longer accepts Finder aliases. The owner must select the file itself.
- The test checks name lookups using `.local` and multicast. Without a network interface it cannot observe those lookups and reports the limitation in its output.
- A private WebKit setting disables WebRTC. If that setting disappears, the page opens in Lockdown Mode, which also disables WebRTC but runs scripts more slowly.
- When the owner opens exported HTML in a separate browser, WebRTC and link hints work there.

## Attack test suite

`crates/worker/tests/attacks.rs` exercises the sandbox with negative probes. Each probe is harmless even if protection fails. It prints `name-blocked` or `name-open` alongside a check that ordinary project work succeeds.

- `exfiltration_is_blocked` checks loopback TCP with curl and `/dev/tcp`, curl to an external host, reads of `~/.ssh`, `~/.aws`, `~/.zshrc` and `~/Library/Keychains`, and access to another session’s directory under `/private/tmp` through reads, directory listings, hard links and symlinks. It also checks secret environment variables and `SSH_AUTH_SOCK`.
- `external_effects_are_blocked` checks a Unix socket outside the project (the listener must see no connection), `security list-keychains` and `osascript`. The profile allows `osascript` to start but blocks Apple Events. The test skips sending Apple Events to avoid triggering a TCC prompt.
- `persistence_is_blocked` checks file creation in `~/Library/LaunchAgents` and the home directory, writes to `.git/hooks` after `git init` and the exit status of `crontab -l`.
- `escape_is_blocked` checks `kill -0` against the test process, writes through `../` and `../../..` and creation of a sibling directory.
