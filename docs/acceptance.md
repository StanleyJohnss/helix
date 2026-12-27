# Implementation and acceptance criteria

The goal for the implementation session is a working Mac app covering the scope below. Use intermediate milestones to integrate and debug the app. Keep going after each milestone and test the riskiest interactions first.

The [implementation and verification log](progress.md) distinguishes real processes, local substitutes for external services and checks that need the owner’s participation. Use an [isolated build](../desktop/README.md#isolated-checks) for checks that do not need a live account.

## Implementation order

1. **Check dependencies early.** Try a minimal Rust window, text streaming, embedded WebKit, service communication, official sign-in and catalog access. Identify signing requirements, local OAuth settings and macOS permissions. Ask about genuine blockers while continuing independent work.
2. **Complete the first workflow.** Create a project, start the per-user service, sign in, chat with Astra, run a command, save the result and collapse the history. Restart the interface and return to the same conversation. A local test provider is suitable for development when sign-in is unavailable.
3. **Run a long task.** Exercise Ask, user intervention, background work, cancellation, recovery, local continuation, native Persistent where available, memory and the archive. Test the event sequences below before enabling real external actions.
4. **Connect the tools.** Add search and research, the built-in browser and a personal tab, Mac control, Gmail, skills, MCP, Code Mode and subagents. Connect visualizations to the actual reply stream. Test interactions with synthetic data first.
5. **Work with the window closed.** Cover schedules, waking the Mac, packaging services, UI accessibility and resource usage. Follow the README from start to finish in the built app. Document startup, diagnostics, disabling services and uninstalling without losing data.

## Recording results

Assign a status to each component, even when parts of the same workflow have different results.

| Status | Evidence |
|---|---|
| `Verified live` | The real workflow ran successfully. |
| `Verified locally` | The local check passed. Specify exactly which parts used substitutes. |
| `Blocked` | Name the external condition preventing verification. |
| `Not implemented` | The capability is missing. |

Record the command or reproducible steps and what you observed. An illustration, an empty window, a mock or a successful build alone cannot establish that an integration works.

## Behavior to verify

Automate risks and real regressions with one case per rule. A minimal reproducible scenario is enough for the other checks.

| Area | Acceptance criteria |
|---|---|
| Distribution | Build and open `Helix.app` from a clean checkout. Verify the original Dock icon, menu bar template and English interface. Helix runs independently of the old Codex app. |
| Provider | OAuth denial or a state mismatch leaves no session. Two agents cannot refresh the same token concurrently. An eligible account shows the catalog, a live Astra reply and usage. An unavailable mode never causes a silent switch. |
| Limits | A confirmed reset clears the block without another model call. A catalog check restores the ability to make a request. Do not retry automatically once streaming has started or usage is known. |
| Chat | Show text, updates, steps with icons, duration and result. Verify streaming, pinning Shell, loading older rows without shifting the viewport, stopping with `⌘.`, returning with ⌘1 and searching with ⌘F while the sidebar is hidden. Copy messages and code, including the last block in a subagent’s chat. |
| Ask | Try a question with choices and a custom answer, then a separate free-text question. The agent continues independent work. After a restart, the reply reaches the correct owner exactly once. At a window height of 460 points, only one editor is open. Esc restores the draft. `options: null` accepts free text. The first option has no recommendation marker unless explicitly recommended. |
| Bash and Code Mode | Check the normal environment and `PATH`, access to Git, hidden files and links, a background download with parameters and a redirect, cancellation and result delivery. Verify file creation masks 022 and 077 for work and service files, login shell precedence, a socket in `$TMPDIR` and a snapshot from `$HELIX_SCRATCH`. Logs contain no Helix credentials. |
| Waiting and background work | Finish a process before registering the wait, deliver the event twice and reopen the window. Work resumes exactly once, with no model calls while idle. Cancellation prevents a late wake. Pressing **Wake** twice leaves the next wait intact. When all background slots are busy, a foreground command can still finish the work the task is waiting for. |
| Context | Astra excludes a large log from the next request, edits a note, retrieves an exact excerpt and restores an earlier revision. The user’s prohibition remains in force. Code, command results, attachments and replies containing the names `token`, `password` and `secret` stay intact. A broken reference preserves the last valid version. SQLite writes remain possible during search. A pasted image and queued attachments survive an update. For a large file, inspect the beginning, end and full source. |
| Search | Astra writes its own query without a mandatory Ask, opens primary sources, spots a discrepancy and cites verifiable links next to its conclusions. Record native search availability and each source’s origin. Private correspondence stays out of public queries. |
| Visualizations | Exercise all four interactive formats in messages. Change a parameter, expand the object, restart, restore the selection and export the result. Confirm that the object’s code cannot read the profile, invoke Gmail or access the network. |
| Subagents and extensions | Two agents see the shared project, including dotfiles, and have the parent’s tools. They save results and stop with the parent. Project stdio MCP with environment variables and HTTP MCP discover and call tools without a required allowlist or hash. A rejected `server/discover` does not block startup. In a scheduled task without a project, verify that the parent can access the child’s files. If an agent crashes, its descendants are cancelled. |
| Browser | The session survives a restart. Test a click, a redirect, cross-domain navigation, a screenshot of a page with an iframe and password field, input in `contenteditable`, `javascript:`, `mailto:` and `tel:` links, and file replacement after system confirmation. The owner selects a personal Chrome tab. |
| Mac control | With the required macOS permissions, verify CGEvent, keyboard input and a screenshot of a large window. Screen Recording alone suffices for screenshots. If the target disappears, input never lands in another window. Hiding a window leaves no permanent pause. Explicit handoff works. |
| Gmail | Use a test profile to search, read a thread, open an attachment and create and edit a draft. Carry out explicit draft and label instructions without repeated confirmations. Use controlled data for sending, replying, forwarding, labeling, archiving and moving to Trash. Losing the response after an accepted send produces no duplicate. A 400, 403 or 404 rejection permits retry. Reordering response parts preserves the mapping of results to recipients. |
| Schedules | **Run Now** preserves the next scheduled date. Deleting a completed task keeps its chats and files. The service stays up after the interface quits. Three missed runs produce one deferred run with lateness measured from the last deadline. Check cancellation and time zone changes. If macOS denies a wake request, the UI explains that the task will run when the Mac is available. Test physical wake separately. |
| Recovery | A crash between recording intent and confirming the outcome never repeats an external effect. Migrating a test database preserves the old session and references. Tools stay available after a restart, project switch, update or clarification. The next chat cannot retrieve data deleted from history. |

## Three end-to-end experiments

### Memory quality

Give the agent a log once and prohibit changes to the public API. Over a series of independent steps, change a requirement, disprove an early hypothesis and modify a working file. After a restart, ask for a solution that depends on an old log line. Score recall, correct application, rechecking changed files and avoidance of invented approvals separately. Under identical conditions, compare ordinary compaction, archive access alone and archive access with managed working memory. If standard compaction is unavailable, describe the actual baseline.

### Competing events

Task A has an open question about a report. Deliver the answer, a file-ready event and the deadline for a separate summary B at the same time. After a restart, B must never receive A’s answer. A cancelled or superseded version of A must never send the old summary. If sending already began and the result is unknown, verify the outcome. Simulate external effects locally.

### Load and cost

Replay the same events with 1, 5 and 20 agents, including sleep, log output, UI updates and cancellation. Compare CPU usage, memory across the entire process tree, [memory pressure](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac), frame latency and processes left running. Record the number of active models and builds separately. Avoid running 20 paid sessions just to measure the interface.

When a comparison with Codex is available, measure the share of accepted solutions, time to result, cache hit rate and total usage across all attempts per accepted solution, including subagents. Report API costs and subscription limits separately.
