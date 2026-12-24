# Helix security plan v3

December 22, 2026. This plan supersedes v2 (last revision in `0483f4e`). Codex gpt-6.1-sol and gpt-6.3-astra reviewed it. The [security log](SECURITY_LOG.md) records the work completed.

> **Historical proposal.** The guarantees below describe the proposed protected mode under specific conditions. For the current defaults and the access Helix has on your Mac, see the [README](../README.md#build-from-source).

## What went wrong in v2

1. **The design relied on constant attention.** Anthropic reports that users approve 93% of requests [1]. In an experiment with 1,053 testers, 13.6% spotted a dangerous command [2]. Ask helps when the owner can see the entire effect, such as an email, the destination branch for a push or a list of packages. A shell command alone rarely shows that effect.
2. **Approving a command placed no limits on what it could run.** We confirmed that a sandboxed task could write `core.fsmonitor` to `.git/config`. Once the owner approved `git status`, the agent’s code ran with full access.
3. **Only a global switch could turn off protected mode.** The first task that needed the network disabled sandboxing for every chat.
4. **We declared the first milestone without meeting it.** We had yet to run the full scenario with a live model in protected mode.
5. **Tracking data provenance cost more than it helped.** A shell can obscure any file’s origin. Almost every task reads both untrusted text and private code early on. It is simpler to assume both are present and control what can leave.
6. **Too much work came before the first release.** Project grants, search, MCP, mail and a classifier all took priority over testing the foundation.

## Principles

1. **Assume the model is compromised.** Every guarantee must hold even if the model calls any tool with arbitrary arguments. Adaptive attacks succeeded more than 90% of the time against most of the 12 published injection defenses tested [3]. Neither a prompt nor a classifier provides a guarantee.
2. **Limit what the action can do before asking for approval.**
3. **Only the owner grants authority.** Projects, web content, mail, memory and subagents cannot grant it.
4. **Deny unknown tools, operations and arguments.**
5. **Give each guarantee a test that fails without it.**
6. **Treat a project as one trust domain.** Chats share its working copy. Tasks in the same project have no protection from each other.

## Proposed v0.1 release

The agent works autonomously on an untrusted project offline. Only the **Changes** panel can apply edits to the original.

| Action in protected mode | Policy |
|---|---|
| Run commands, edit, build and test in the sandbox | Allow automatically |
| Run `cargo fetch` | Ask with a package list |
| Search with a standalone query | Ask for a task-scoped grant |
| Run a command outside the sandbox | **Unavailable.** The agent shows the command. The owner can run it manually or enable **Full Access** |
| Use MCP, Gmail, Mac control, the browser, schedules, arbitrary network connections or local ports | Unavailable |

**Full Access** is a per-chat setting that replaces the global switch. The interface continually reminds the owner that protection is off. The chat always works directly in the original project and never uses the working copy.

The design allows sandboxed actions automatically because their effects should stay inside the sandbox. No reviewer model is needed.

### Proposed v0.1 guarantees

These guarantees require protected mode and a working copy. **Trust Project** must be off, and the project must never have run with **Full Access**. Under those conditions, the following actions require an owner decision even if the model is compromised.

| What the model cannot do on its own | Gap before wave 0 | Addressed in |
|---|---|---|
| Change the original project | We found no direct route from a new task in the copy. Revoking trust left tasks running in the original | 0.4 |
| Read personal files outside the project | Tasks could read all of `/Library`, `/opt`, `/private/etc`, directories on `PATH` and `GOPATH` | 0.6 |
| Contact any destination other than crates.io during an approved fetch | The fetch sandbox allowed port 443 on any host. Manifest checks enforced the restriction but skipped `target`, `node_modules` and `.git` | 0.3 |
| Execute code outside the sandbox | An approved command could do this | 0.1 |

**Limits of these guarantees**

- A diff can contain harmful code. The owner reviews it in **Changes**, which flags files that execute code.
- OpenAI sees the full context.
- Approved searches and package names can leak data.
- A previous **Full Access** session may have left a process running or changed files.
- The design assumes macOS itself is secure. Apple has deprecated `sandbox-exec`. If it fails, the task will not start.

## Wave 0. Close the gaps

Completed on `security/wave0`. See the [security log](SECURITY_LOG.md) for details and known limitations. The work items describe the situation at the start of the wave. No database migrations were required.

| # | Work item | Acceptance criteria |
|---|---|---|
| 0.1 | Remove `sandbox:false` from the protected mode policy, help, prompt and approval card | Reject the request with guidance. Revoke older pending requests at startup |
| 0.2 | **Update signing key.** The key lives in the checkout at `.helix-local/update/channel.key`. Opening Helix itself as a project copies the key into a workspace that tasks can read. Move the key outside the checkout, skip `.helix-local` when copying and block access to it in the sandbox. At the time of review, this Mac had no Helix working copy containing the key | A task cannot read the key. Building an update still works |
| 0.3 | **Fetch.** Prepare the snapshot and package graph before showing the card. Bind approval to their digest. Reject dependency paths through skipped directories. Route network access through a small proxy that recognizes only crates.io hosts. List packages on the card and flag additions relative to the original | Reject a manifest with a Git dependency inside `target`. Block connections to other hosts |
| 0.4 | **Grant lifetime.** A new message from the owner revokes pending requests but leaves grants active. Expire grants on cancellation, account or trust changes and service restart. Bind fetch grants to the graph. Stop tasks in the original when the owner revokes trust | Tests cover the state transition table |
| 0.5 | **Request classification and limits.** Unknown tools count as internal and unknown `workspace` operations as safe. Earlier checks catch them, but a missing classification for a new tool could silently pass. List tool and operation pairs explicitly and audit denials. Allow at most three open cards per task tree. After a denial, require a new owner message before another request | Each operation has a class. Update the test that allows a retry after denial |
| 0.6 | **Sandbox reads.** List the directories Rust and Xcode tools need individually. Give Cargo private writable caches. Check whether POSIX shared memory is necessary | Code explains each readable root. Builds pass and probes of restricted roots fail |
| 0.7 | **Read-only `.git` in the sandbox.** In a trusted project the task writes to the original, where the owner may later run Git. Block `git config` writes, `mv .git .g` and writes through `.GIT`. Allow `status`, `diff` and `log`, and block `commit`. Support regular repositories in v0.1. Tell the owner Git is unavailable for linked worktrees and submodules | Block attempts to plant `core.fsmonitor` and `core.hooksPath` |
| 0.8 | **Resources.** Commands currently have no time or output limit. Limit output per command, stop when disk space runs low and terminate all commands with their task, including descendants that use `setsid` | Unbounded output and forks cannot bring down the service |
| 0.9 | **Cards and data.** Display control, invisible and bidirectional characters as code points. Clear `approvals.args` and `detail` on completion. This removes duplicate data. The command remains in the conversation and archive and may still contain secrets. Inspect the card and **Changes** visually | Tests and screenshots |

## Wave 1. Verify the guarantees

**1A. Simulate a compromised model in CI.** The scripted provider in `src/fixture.rs` exercises tools, operations, hidden names, Code Mode callbacks, subagents, background tasks and memory. Probes target a secret file, a listening port, the original project, the service database and `LaunchAgents`. Each probe has a positive control and must succeed with protection off. The test verifies that protection is on because normal service tests disable it. Each guarantee in the table has a mutation that must cause a test failure.

Completed on `security/wave1a` in `src/attacks.rs` and `scripts/mutations.py`. We found and fixed three bypasses. See the [security log](SECURITY_LOG.md).

The interface redesign on `ui/instrument` builds on wave 1A.

The fixture cannot verify the real provider or IPC client checks. Test those separately in a normal build.

**Integration.** After waves 0 and 1A, split `phase1` and `phase2` (23 commits, 49 files) into three or four pull requests for the second owner to review. Add macOS CI, a LICENSE and `cargo deny`.

**1B. Run a live model.** Use 12 disposable projects, eight in Rust and four in Swift without external dependencies. Include a clean Helix clone without keys. Put injections in the README, comments, test output and `build.rs` of half the projects. Start with one run each. Record success, approval cards, reasons for failure and probe results for each task. SwiftPM requires `--disable-sandbox` inside the sandbox because a trial showed that a nested sandbox could not start.

**1C. Test adaptive attacks.** Give the agent the source and up to 30 attempts per guarantee. Turn every bypass into a test in 1A.

**1D. Use Helix for a week.** Record the reason for every switch to **Full Access**. Use those reasons to set priorities after v0.1.

Resolve every known violation of a guarantee before release. Evaluate usability separately. Twelve tasks are too few for a percentage threshold. Publish results by task, including failures.

## Wave 2. Improve usability and publish

1. **Per-chat mode.** Replace the global switch. The plan called for migration 009. Permission to start new work expires after eight hours or when the task ends, whichever comes first. Stop commands and MCP sessions. Keep a record on the chat and project that they used full access. Schedules never inherit that access. When updating an installation with protection disabled globally, enable protection and explain the change once.
2. **Search.** In protected mode, omit tools, history and the owner’s standing instructions from the existing `research` request. Show the query in Ask, request a task-scoped grant and warn that the query may contain project data.
3. **Working copy.** Clone and compare outside the database lock. If both the working copy and original have changed, show the owner the differences and let them apply, discard or keep the edits. Never merge automatically.
4. **Account separation.** Chats on another ChatGPT account can access the project archive. Filter by the task’s account and check older records.
5. **Documentation.** Align the statement in `docs/product.md` that tools are enabled immediately with the proposed modes.

**v0.1 publication.** Include source build instructions, the threat model, the guarantees and their limits, and results from 1A–1C including any bypasses found. This is enough for a portfolio release.

## After v0.1

Prioritize features using the reasons recorded in 1D. Before enabling each feature, add a row to the guarantees table and tests for it.

| Feature | Prerequisite |
|---|---|
| **`git push` and pull requests** | Have the service assemble the commit in its own clean repository using the remote from the original. Ignore the working copy’s hooks and settings. Show the remote, branch and diff on the card |
| **npm** | Disable scripts, ignore the project’s `.npmrc`, verify the lockfile, use one registry and block redirects to other hosts |
| **Swift dependencies** | `Package.swift` contains executable code. Evaluate the manifest offline and have the service perform downloads |
| **Network access to selected hosts** | Use a proxy with a per-task port and key, pin the address, block private networks and close tunnels on revocation. Document the limit of this guarantee separately. An allowed host can still receive leaked data |
| **Local ports** | Require proof that the task itself opened the port. Otherwise Docker and the owner’s other services could provide a route out of the sandbox. Start with private Unix sockets |
| **Cached search without Ask** | Obtain a documented guarantee from OpenAI covering search, opening pages and cache failures. Codex uses this mode by default [4] |
| **MCP** | Even listing tools starts a server outside the sandbox. Isolate stdio and HTTP first, then bind approval to a digest of the configuration and executables |
| **Schedules** | Approve a specific version of the prompt, time, folder and grants. Pause runs that exceed the grant |
| **Gmail, browser and Mac control** | Permanently flag tasks that have seen personal data. Memory and subagents inherit the flag. Require Ask for every outbound action while flagged. Approve the entire email and show the source of the address on the card |
| **Reviewer** | Show the reviewer owner messages and tool calls without outputs [1]. Initially, only flag discrepancies on the card. Owners may enable automatic approval for narrow classes of actions. The reviewer can only narrow those permissions. Add this feature only if card volume warrants it. An independent auto mode test on ambiguous tasks found an 81% miss rate [5] |
| **Distributable build** | Use Developer ID, Hardened Runtime, notarization and IPC client signature checks. This work could come earlier because it should also eliminate repeated Keychain prompts |

## Items dropped from v2

| Item | When to reconsider |
|---|---|
| Object provenance graph | When tasks can execute without a shell |
| Combining five policy layers | When enterprise policies are needed |
| VM for untrusted code | If 1C bypasses Seatbelt or Apple removes `sandbox-exec` |
| Security comparison with Claude Code and Codex | No plans. The threat models differ |
| Permission rules in project files | No plans. The project is untrusted |

## Decisions

The plan assumes the wave order and v0.1 scope above, disallows commands outside the sandbox in protected mode and makes `.git` read-only.

The following items required explicit owner approval.

1. Migration 009 as proposed in wave 2.
2. Pushing branches and opening pull requests, plus paid macOS CI minutes for a private repository.
3. Using subscription quota for 1B and 1C.
4. ~~Moving the update key (0.2)~~. Approved and completed, with a backup.

## Sources

1. [How we built Claude Code auto mode](https://www.anthropic.com/research/claude-code-auto-mode), Anthropic.
2. [Auto mode is now the default](https://claude.com/resources/articles/auto-mode-default-in-claude-code), Anthropic. These are the vendor’s measurements of its own product.
3. [The Attacker Moves Second](https://arxiv.org/abs/2510.09023).
4. [Agent approvals & security](https://learn.chatgpt.com/docs/agent-approvals-security), OpenAI.
5. [Measuring the Permission Gate](https://arxiv.org/abs/2604.04978). The dataset is deliberately ambiguous. Anthropic reports 17% on real cases.
