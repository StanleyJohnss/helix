# Helix runtime

Helix runs its own Rust service. One process in the user’s session owns the state and work queue. You can close the client and reopen it later. During development, you can run the service in a terminal using the same protocols as the system-managed process.

## Current implementation

Helix runs as the Mac owner. Astra can use the available tools by default. The owner signs in to ChatGPT, connects Gmail, selects a Chrome tab and grants macOS permissions separately. Tools stay available across project switches, restarts, updates, follow-ups and interruptions with a new message. Explicit restrictions from the user still apply.

**Upgrading to 0.3.5.** If your previous installation restricted commands to offline work, the update pauses unfinished runs and active schedules. Review the instructions before resuming work or [resuming a schedule](schedules.md#managing-tasks). Commands now have access to the files and network available to your Mac account. The service closes outstanding dependency download requests without running them.

The service gives each chat outside a project its own working folder. Runs of the same schedule outside a project share `schedules/<id>/workspace`, including follow-ups in those chats. When a chat changes projects, the service moves memory for both the chat and its subagents. The same transaction ends shared access to previous materials. Files stay in place. Active runs and scheduled chats keep their original project.

The [service](../src/main.rs) uses Tokio, a local Unix socket that checks the owner and process, SQLite in WAL mode and files in `~/Library/Application Support/org.helix.desktop`. The [protocol](ipc.md) lets the client retrieve changes to a streaming reply since a cursor. The schema stores the selected model, its context window, reasoning effort and request phase. The model and window were added in version 6. The service stores the owner’s instructions separately from the archive and working notes. Migration to version 6 adds eligible chat history from the original working folder to project search.

A subagent inherits its parent’s model, mode, connected accounts and tools. An [agent type](../macos/UI/README.md#agent-types) can add instructions and choose another effort. By default it works in the same folder. Only synchronous Bash and Code Mode commands get an editable memory snapshot in `$HELIX_CONTEXT_DIR`. A background command saves its output without writing to the lead agent’s notes. The [command environment](../crates/worker/README.md) and [access to original records](../crates/memory/README.md) have separate checks.

The service reserves eight slots for synchronous processes and another 32 for background commands, interactive shells and `wait_file`. Each group can run up to three Code Mode scripts at once. While a script waits for `tool()` to return, another command can use its slot. Cancellation interrupts a wait for any slot. Browsing the extension catalog, reading a skill and calling an HTTP MCP server take no child process slot. A stdio MCP server holds a slot only during a request and stays alive between calls in the same run. Bash, Code Mode and stdio MCP use a file creation mask of `022`. The service uses `077` for its own data. Variables exported by the login shell take precedence over the launchd environment.

### Instructions and temporary files

[Instructions](../src/guidance.rs) appear at the start of the request in a user message with an `<INSTRUCTIONS>` block. The service reads `~/.helix/agents.md` on every request. A nonempty `~/.helix/AGENTS.override.md` takes its place. On first launch after the update, the service migrates rules saved in Settings to `agents.md` if that file does not already exist. If the two conflict, the file wins and the old text stays in the database.

At the start of each run, the service collects rules for the main folder and each additional folder. It walks from the nearest Git root down to the selected folder. Outside Git it checks only the selected folder. In each directory it uses the first nonempty file in this order — `AGENTS.override.md`, `AGENTS.md`, then `CLAUDE.md`. Lowercase names also work. You can disable the last option in **Settings → Instructions**. The user’s task instructions take priority over files. Rules closer to the selected folder take priority over general rules. Before the first request, the service also looks for such files below each folder and adds a list of up to 20 paths, the highest folders first, with the instruction to read a file before changing something below it. Their contents stay out of the request until Astra reads them. The search leaves out hidden and ignored folders, links, blank files and the home folder. As in Git, ignore files count up to the repository root. It gives up on a folder after two seconds. Without such files, nothing is added. Subagents inherit project rules and this list. A standalone search request receives only the global rules and the query.

Bash and Code Mode create [temporary files](../src/scratch.rs) in `$HELIX_SCRATCH`. The system `$TMPDIR` is available for Unix sockets and short-lived files. Each run, including a child run, gets its own `~/.helix/scratch/<UUID>` directory. At startup and once an hour, the service removes registered directories whose runs ended at least 30 days ago. Runs started before the update keep their existing directories under the service data folder with the same retention period. The service skips directories that are busy or have been replaced. Removing a link leaves its target intact.

### Follow-ups and waits

A [follow-up](../src/followups.rs) joins the current run’s queue. At submission, before it locks the database, the service copies attachments in pieces to the archive folder. Until the agent receives the message, `pending_uploads` names the copy, which history and memory search cannot read. When a model slot opens or an active WebSocket accepts steering, a worker reads eligible attachments outside the database lock. The service checks the inbox again before accepting the message. Withdrawing a file while it is being read leaves it out of the request, and newly queued files are read before intake commits. Withdrawing the message or ending the task removes it, at the latest at the next start. History includes the originals and text previews of up to 16 KiB covering the beginning and end. Selecting a folder gives the agent its path. If a project instruction file exceeds 128 KiB or contains invalid UTF-8, the service includes the available portion and directs the agent to check the original in the working folder.

The service chooses when to deliver a message using the [IPC command](ipc.md#commands) and its delivery mode.

- `next_safe` is the default. A screenshot waits for the next ordinary request, along with any later messages in the same queue. This can delay delivery, but keeps the image on the socket’s normal incremental path. Older queued attachments without a stored media classification also wait. During a compatible response, [steering](../src/inference/steering.rs) submits other eligible messages over the active socket. Otherwise the next request takes it. A pending message and the start of each tool compete for the same database writer. Once a tool starts, it finishes. The service pairs all unstarted calls with a structured `deferred` result, commits the exchange, then reads the new input. A foreground Code Mode script can return early when a nested object reply contains `_user_message_pending: true`. The service leaves running scripts, jobs and agents alone. A waiting task resumes.
- `after_turn` stays in the inbox through model calls and tool batches. It becomes eligible at the final answer or when the wait ends. It cannot wake a timer, a job or a subagent. **Send now** promotes it to `next_safe`.

The separate `steer` command advances the revision, cancels the current work and its descendants, and supersedes pending decisions. The Mac composer uses `followup.queue` for both delivery modes.

An edit or withdrawal can win until local intake or the server acknowledgement commits. If it wins against an in-flight offer, the provider discards the obsolete continuation. Withdrawal returns the latest text, selections and file paths. If a captured file changed or disappeared, Helix prepares a private draft copy outside the writer and leaves the original alone. The Mac client releases restored copies like pasted images.

The service records completed predecessor items and the applied user input together before saving successor events. If the server needs a tool result first, the accepted message stays locked through the tool batch. Recovery returns uncommitted offers to the local queue and keeps accepted messages for outstanding tool batches. A restart always rebuilds the request from local history. One request ID identifies one send. If completion wins the race, the service starts a new turn only for the latest matching root in that chat, with its account, revision, folder and model settings checked again.

The service persists [chat waits](../src/waits.rs). After starting a command with `background: true`, the agent can call `wait` with `{"for":"job"}` or specify a particular `job:ID`. When a command the agent is waiting for finishes, even if it fails, the agent receives the result in the same conversation. In an interactive chat, the lead agent can give a final answer without waiting for a background Bash job. The job can start or continue after the answer. Inspect it or stop it in **Activity**. Scheduled runs, subagents and Code Mode callbacks still wait for their work to finish. Use `child:ID` for a subagent. The waiting agent makes no new model requests. A message sent just before the wait stays in the conversation as a progress update. The archive keeps the original model response. The `timeout_secs` field in `workspace` limits the command’s own runtime. The agent can wait for a long background command to finish without a mandatory five-minute cutoff.

For “continue at 21:00,” call `wait` with `{"until":"21:00"}`. The service saves the next occurrence of 21:00 as an exact instant using the Mac’s time zone at the time of the call. You can specify a zone explicitly with `{"until":"19:00","zone":"Europe/Kyiv"}`. Clock changes follow the [calendar rules](schedules.md). For a specific date, use an RFC 3339 timestamp with an offset. For a one-minute pause, use `{"for":"timer","seconds":60}`. If you pass only `seconds`, a background command finishing can also end the wait.

A timer can run for up to 365 days and must fire before the native Persistent session expires. When you specify both an event and a time, either can end the wait. **Wake**, a next-safe message or an answer can resume the agent early. The service removes the timer, tells the agent the original deadline and suggests calling `wait` again if the deadline still matters. The agent can include a short description of its next step in `note`.

For “check every half hour until 19:00 Kyiv time,” the agent sets the next timer in the same chat after each check. It uses the original deadlines so time spent checking does not shift later checks. Once the end time has passed, the agent gives a final answer. Calling again with just `19:00` after that time would select tomorrow.

A chat timer neither requests a Mac wake nor creates a calendar task. If the Mac is asleep or the service has stopped, the service handles the missed deadline at its next opportunity. The log records the deadline and actual delay. An expired Persistent session stays expired.

### Delegation and context limits

An ordinary run allows up to 2,048 model decisions. A parent delegates part of its budget and keeps at least one decision for itself. Unused decisions return to the parent. Changes that subagents make in a shared folder are immediately visible in the project. A parent can open its descendants’ files by `source_id`, including MCP stderr and screenshots, using `memory read`, `bytes` or `image`. An agent’s result includes the first 8 KiB of its answer. For a longer one it also has a `source_id` for the complete text. File access leaves an agent’s private notes separate. If an agent fails, its background commands and descendants stop. Account for concurrent edits to the same files when assigning work.

Lead and child requests use independent [WebSocket connections](../crates/provider/README.md) on compatible models. The service records the last transport, previous-response linkage, matching prefix and reason alongside each measured request. Usage Details shows these separately from reported cache hits. The usage report totals calls across the chat. `/compact` rebuilds context locally and preserves the originals. Helix estimates how close the request is to the limit using the last known input size and the smaller of the [Helix setting](../macos/UI/README.md#context-and-subagents) and the catalog window. If the catalog omits the window size, only Astra falls back to the [published value](https://developers.openai.com/api/docs/models/gpt-6.3-astra). Individual plans can have different limits.

## Snapshots and forks

The [service](../src/workspace.rs) tracks source history by the canonical path of the working folder. In schema [v9](../src/migration_009.sql), SQLite stores snapshot relationships, JSON metadata and links from runs and commands to forks. A separate Git repository at `workspaces/<hash>.git` holds the contents. Snapshots require `/usr/bin/git`. The service leaves the project’s branch, index and Git objects untouched. Snapshots and forks are disabled for the home directory and the root of a volume.

- The service records the initial state (`baseline`) before the first command, edit, MCP server call, delegation or history request. A chat that does none of these skips the folder scan. The snapshot includes uncommitted and untracked source files, current file contents, symbolic link targets and executable bits. A baseline leaves out files and folders that Helix may not read, and folders whose `.gitignore` it may not read. A restore then keeps them in place, and the command’s result names them in `workspace_error`. Explicit snapshots, restores and applies fail until everything is readable. Direct `workspace` calls and Code Mode use the same [exclusion rules and call examples](../crates/worker/README.md#snapshots-and-forks).
- The model chooses checkpoints for experiments with `snapshot create`. A snapshot has a parent, an optional label and arbitrary JSON metadata. Set `metadata: true` to include the metadata in history results. Use `snapshot restore` with `mode: "fork"` to open a separate copy. **By default, a restore changes the project’s current working folder.** For a project under review, that folder is the working copy. The owner still applies changes to the original through **Review Changes**.
- With `workspace: "fork"`, a subagent gets a separate working folder at `forks.noindex/<UUID>/workspace`. Use `{"mode":"fork","from":"ID"}` to start from a snapshot or another fork. The system’s `clonefile` copies dependencies and local settings along with the project. Both folders must be on the same APFS volume. When the agent finishes, the service saves the result and sends the parent `fork`, `base_snapshot`, `result_snapshot`, the changed paths and counts of added and deleted lines. The links and any undelivered result survive a restart.
- When a root task completes, the service compares its baseline with the recorded result of foreground commands, document edits, MCP calls and changes applied from forks. The [task summary](ipc.md#snapshots) covers the primary working folder, including shared subagent edits. It stays available with the baseline. Manual checkpoints do not reset the summary. **Undo** saves a safety snapshot and merges the reverse changes into the current files. It leaves conflicting files in place, skips already restored paths on retry and keeps the conversation and Git index intact.
- Before `fork apply` or a restore into the main project, the service records a `safety_snapshot`. The merge compares the current tree with the base and the selected result. A fork’s base is fixed at creation. For a rollback, the service uses the last explicit snapshot or the run’s baseline and tracks changes observed during synchronous commands. This is a mutable list of changes without a separate command history. A background command can run alongside an editor. Its changes outside snapshots stay on the current side of the merge. During a single synchronous command, the service cannot distinguish concurrent writers in a shared directory. Use forks for parallel work.
- A conflicted file stays in place. Other files may already have changed. The response lists changes, conflicts, skipped paths and errors, and flags a change of `HEAD`. To undo the operation, restore its safety snapshot. After a crash, the service never retries the write automatically.

Absolute paths and links in a fork can lead back to the original project. `jobs` shows the fork for a command or subagent. You can remove a fork with `discard` once its agents and commands have finished. The service closes its MCP sessions before deleting the folder.

Once per UTC day, at the first opportunity, the service checks data from runs that ended more than 30 days ago. It skips projects with open work, including paused and waiting runs. Cleanup preserves pinned snapshots, forks with a pinned snapshot or base, and the bases of remaining forks. Reported fork sizes include shared APFS blocks, so their sum can exceed actual disk usage.

### Managed files and maintenance

Deleting a project removes its internal workspace, bases and working copies, including unapplied changes. Linked original folders stay in place. Deleting a chat removes its private workspace. Deleting a schedule by itself preserves its files. When you later delete the last chat referencing that schedule, Helix removes the task folder. The service checks ownership again after committing the deletion and detaches managed folders before removing their contents. Cleanup can leave files behind after a crash or an I/O error.

Daily maintenance enables incremental vacuum, reclaims up to 2,048 free pages and requests a truncating WAL checkpoint. Older databases need a one-time SQLite rebuild with temporary disk space when no runs are ready or running. Missing documents retain versions, edits and comments. Their derived text and media caches expire after 30 days or when 64 more recently viewed missing files precede them. Old unowned command spools and unused temporary working-memory directories expire after 30 days.

### Snapshot reads

A blocking worker pins a read-only WAL snapshot while it copies the service’s temporary cursors and live text tails. The writer is then free while the worker builds the response. Only an update waiting for its first healthy window reads uncommitted history on the writer. A single cached selection reuses unchanged question, follow-up, agent, command and schedule lists. Schedule views also expire when the clock advances because daily counts can change without a write.

The native window follows the [live subscription](ipc.md#live-window) on a separate verified socket. The service sends visible text fragments from memory, including public summary parts, and publishes state cursors only after commit. The window applies text to the matching event and run once per display frame. A text-only checkpoint confirms the committed length. A state change asks for a snapshot delta, and search links arrive with the stage change. Slow clients resynchronize from SQLite. Closing a window leaves the run and its journal intact.

An open agent transcript can show previews of rows shared with the main chat. The agent's own checkpoints refresh its timeline so it can also follow rows outside the chat page. Text from other agents leaves the parent's cards alone until a stage, status or result changes.

## Downloads

Run a regular Bash command such as `curl -fL -o report.csv 'https://example.org/report.csv?year=2026'`. For a long transfer, set `background: true`, then wait for `job:ID`. As with any command, **Activity** shows progress, output and exit status and lets you stop the command. The command determines the URL, query parameters, redirects, destination and handling of name collisions. There is no additional confirmation per file.

Bash, Code Mode and local MCP servers use the user’s network and environment, including PATH and proxies. They have access to normal development tools, `.git`, `.env`, hidden directories, symbolic links and hard links. Helix imposes no process limits of its own on CPU, memory or file descriptors. Preserve the Helix installation, update key and service database. Automatic imports from Keychain and other apps’ profiles are disabled. Follow the owner’s explicit instructions when handling credentials. A process running as the owner can access files outside the project.

## Component boundaries


```text
Helix.app · native UI · menu bar · isolated visualizations
        │ commands / snapshots / live text and cursors
        ▼
User service · durable inbox · run coordinator · policies
        ├── model session · Responses API · hosted web search
        ├── context builder · versioned notes · project archive
        ├── workers · shell · Code Mode · agents · stdio and HTTP MCP
        ├── brokers · Gmail · browser · macOS accessibility
        ├── scheduler · optional XPC wake helper
        └── SQLite · immutable input records · file-backed outputs
```

The diagram assigns responsibilities. The implementation determines how many Rust crates provide them. The window sends commands, receives a snapshot and subscribes to changes. The local channel verifies the sender and session owner. Reconnecting resumes the existing run. The service keeps its credentials and open database and control channel descriptors out of worker processes.

## Run lifecycle

- A **Project** defines the working directory and memory scope. A **Thread** holds the conversation. A **Run** connects a goal to work that can span many model requests. A **Job** represents a child process or a discrete piece of work. A **Question** addresses a particular decision in a run. A **Schedule** creates runs as they fall due.
- Save the original request and subsequent clarifications with revision numbers. Before an external action, record the intent, goal revision, target and operation ID. Match results by call ID and check that they are still current before proceeding.
- In each iteration, assemble the current context, receive the model stream, display text and actions, validate and execute calls, then return results. A reply can be ready before a background check finishes. Show completed work immediately.
- A run can be `ready`, `running`, `waiting`, `paused`, `completed`, `cancelled` or `failed`. A waiting run has a wake condition. An Ask request alone leaves the rest of the run free to continue. Closing the window preserves the run’s state. Pausing queues incoming events until an explicit resume.
- Record file readiness, process completion or failure, timer expiry, user answers and subagent results in a durable log. Separate notification from handling. Before sleeping, check for recorded results and register the wait atomically. On wake, read from the saved position. Two simultaneous signals must trigger only one continuation.
- Call the model when a decision is needed. When a source supports only polling, use a local adapter with a rate limit. Waiting without new events takes zero model requests. Account separately for any provider request already in flight.
- On stop, mark the run cancelled, remove waits, cancel the stream and terminate its processes and child tasks. Keep late results for diagnostics without resuming work. Never kill a process based solely on a stored PID.

### Waiting for changes

- The dispatcher wakes when work becomes ready or a slot opens. A failed claim retains a 30-second retry. During shutdown, run, job and Git completion signals wake the service within its existing stop deadline.
- Title generation observes committed changes during provider calls and retries. Lifecycle hooks scan on startup and when runs or questions change. A failed scan retains its retry delay. A network outage still uses provider backoff, interrupted by cancellation, relevant inbox or run changes, an update drain or the Persistent deadline.
- The worker watches the nearest existing directory for a missing path and listens for vnode changes with kqueue. Once the file appears it must remain stable for 250 ms and pass a second identity and version check. The worker also observes supervisor exit. The service waits for child exit with `SIGCHLD` and checks the specific PID without reaping it before process group cleanup. Folder searches join their workers on completion or after deadline cancellation.
- The updater publishes its latest progress through a watch channel. Local feed changes arrive through FSEvents, with an hourly reconciliation and a seven-second fallback if registration fails. A deferred installation still needs the window’s snapshot acknowledgment. The last active operation wakes the window to retry. If the final subscription closes and no window reconnects or reads a snapshot for 16 seconds, dispatch resumes.
- Shortcuts and the CLI wait on a single result connection. The Remote panel waits on its invitation ID. Browser navigation and PDF search use native completion callbacks. The Usage page observes DOM changes in its isolated WebKit world and retains a 30-second overall deadline.

## Data and recovery guarantees

Schema 10 adds a contentless FTS5 trigram index of completed messages. Search checks candidates against the original text with Unicode simple case folding. Short queries scan the message index. Changing or deleting a message updates the index in the same transaction. The migration checks database integrity and foreign keys before commit. Older services refuse the upgraded schema.

The first text fragment establishes a stable event ID. Later fragments accumulate in memory with a 50 ms journal deadline while text is pending. Stage transitions and completion flush pending output. SQLite keeps a temporary tail for readers and a durable fragment journal. Folding the tail into the base at geometrically growing sizes avoids rewriting the full answer for every batch. After a crash, text shown ahead of the last commit can disappear. Completion replaces the placeholder with the provider’s final text. Recovery folds in committed fragments and marks unfinished text as interrupted. Edit cursors expire when the service restarts.

The writer uses WAL with `synchronous=NORMAL`, in-memory temporary tables and a 32,000 KiB page cache target after recovery. Startup scans use the smaller SQLite default and release unused pages before serving requests. A service crash preserves committed transactions. After power loss or an OS crash, recent transactions, including action receipts, may be lost before the next WAL sync. Check external results before retrying after such a failure.

[Archive reads](../src/sources.rs) start by fetching metadata. Content verification and search run on a blocking thread outside the SQLite mutex. Before returning results, the service rechecks ownership and accessible sources. Searches can be cancelled. Each `rg` invocation has a 30-second limit. To save output, the service reserves a name, copies and verifies the file on a blocking thread, then links the finished result to the job in a transaction. The original copy remains available for recovery until commit. The service verifies and reads the full command text in one pass.

The service stages attachment copies, selected excerpts, working notes, folder preparation and rewind records outside the writer. Before consuming prepared content it checks current ownership and revision. Rejected archive copies are unlinked on the blocking pool. The final atomic renames for settings and rewind records stay ordered with the cancellation check and the transaction that moves turns or pins snapshots, respectively.

The proposed local storage design uses SQLite with migrations, short transactions and a single writer. Stream large outputs to files. Link a file to its event once the data is durable and flag any interruption or lack of disk space. Persist stable IDs for projects, threads, runs, calls and revisions. After a crash, restore the links and check unfinished operations separately.

| Record | Minimum information for recovery |
|---|---|
| Event | Unique source ID, order within the run, type, time, goal revision, data reference |
| Wait | Owner, condition for one or more events, cursor, optional deadline |
| Command | Operation ID, effect type, access scope, decision revision, execution state, result confirmation |
| Question | Decision revision, owner, options, dependent steps, state, linked answer |
| Memory | Source IDs, previous revision, contents of the next request, note version and provenance |
| Artifact | Owner, type, version, resources, verifiable reference to saved data, separate UI state |

Deduplicate incoming events by a stable key. A SQLite transaction alone cannot guarantee exactly-once delivery to an external service. If the connection drops between submission and confirmation, show `Outcome unknown` and check the external result. Retry only when the outcome is known and a retry is safe. A late answer cannot authorize an outdated publication. For the same goal and reporting period, check the current revision even across runs.

## How Astra manages working memory

Synchronous Bash and Code Mode commands can see `context.json` and `memory.md` in `$HELIX_CONTEXT_DIR`. In **View → Working Memory**, read `memory.md` or open an older version under **Changes by Helix** without changing the current notes. Helix stores message roles and original records in its per-user data store outside the repository.

`memory search` searches the current chat’s archive, conversation text and `research` results in the same project. By default it matches a literal string. Add `"regex":true` to use an `rg` regular expression. Each match includes source, chat and run IDs, a line number and the time of capture. Searchable text can include attachment excerpts and tool output. A subagent can read and search records from parent runs. Its working notes and context stay separate.

`memory stats` reports archive size, history size in bytes before and after edits, elapsed run time in seconds, active commands and subagents. For `last_request`, the service selects the most recent completed main request with known input usage and a single attempt. Totals across multiple attempts count only toward usage. `run_usage` totals usage for the run, including separate research and title requests. The `missing` field flags gaps.

The `context_window` setting in `config.json` sets the working window and defaults to 400,000 tokens. A smaller catalog window takes precedence. For Astra, when catalog data is missing, the published value sets the upper bound. Editing notes or compacting context leaves the provider’s figures unchanged until the next server response.

When a new question arrives, the service can [automatically find](../crates/memory/README.md#automatic-recall) a quoted phrase or identifier in omitted portions of this chat’s command output. The first request includes matching excerpts with source locations and timestamps. This search excludes hidden results, notes and messages from other chats. The full archive remains available for verification.

After a measured tool step, the service appends a [stable reading of input and cache usage](../crates/memory/README.md#per-step-feedback) to that exchange. As history grows, the service appends a reminder to the input, preserving the request prefix. [`memory plan`](../crates/memory/README.md#planning-a-batch) lists available results in the current chat and estimates how many requests it will take to offset the cost of losing cached input. At the model’s discretion, `memory edit` replaces selected output with a short note. The call with the same `call_id`, adjacent results and the model response stay in place. Use `show` to restore the previous view of the result. Use `memory recall` with a phrase or byte offset to read the original. Reaching a context usage threshold never automatically hides earlier results.

The one exception is an emergency step for a request that would otherwise fail. Before sending, the [service](../src/fit.rs) estimates the size of the finished request from the last reported input and what changed since. If the request would leave less than half of the reserve free, or ChatGPT refuses it as too long, Helix leaves out the oldest exchanges, attached files and job output in a new memory revision. The reserve is 65,536 tokens or an eighth of the window, whichever is smaller.

- The newest work that fits into half of the window stays. The latest step stays whenever it fits at all. User messages, instructions, the note, selected sources and everything already hidden stay as they are. Originals remain in the archive.
- The step runs only between complete exchanges and only once until the next answer. If the request still does not fit, the run fails and says why. If the messages, instructions, note and sources are too large by themselves, the error gives their size.
- The chat shows **Compacted context**. Astra gets one event with the revision and how to return to the earlier view with `memory restore`. Restoring brings back the same history, note and sources, and keeps later input.
- Without a reported size, for example at the start of a chat, the estimate of four bytes per token is a guess. Helix then sends requests up to a quarter of the window above the limit and lets ChatGPT decide.

Set `auto_compact` to `false` in `config.json` to let oversized requests fail instead.

If ChatGPT rejects the latest working note as invalid before starting work, Helix retries once with the previous note. This requires an HTTP 400 or 422 naming that input item, exactly one model edit since the preceding successful request and no intervening change. Helix saves the recovery as a new revision, keeps other selections and reports it to you and Astra. The original edit stays in the version history. Helix never repeats the tools that produced the note.

1. Give the model a compact index with provenance, size, timestamp and location for each block. Show remaining context and time and which tasks are active. Avoid resending the entire project catalog on every request.
2. Let the model choose, combine, remove, rearrange and restore working blocks, replace its notes and undo revisions. A short task may need no memory operations. Avoid automatic pruning based on age or cost, except in the emergency step above.
3. Apply each edit as a new revision. Validate references, project boundaries, allowed roles and inseparable call/result pairs. When reordering evidence, present it as selected material with provenance. Keep external text separate from user instructions. If an edit is invalid, retain the prior revision and explain the error.
4. Build the next request from the permitted revision. Explicitly removed blocks must be absent from the payload. Collapsing a panel in the UI leaves the request intact. If the agent only needs a note, it can append one. Changes to earlier context may forfeit part of the cache or saved reasoning. Inspect actual requests and any available reasons for omissions.
5. Retrieve exact lines and attachments from the archive without rerunning a command. Search text with `rg`. Share only permitted project material with other chats and subagents. Tie each result to a file version or observation time. Yesterday’s passing test is evidence about yesterday’s code.
6. Leave room for a final model decision as the context window fills. The fallback `/compact` preserves originals and records what was compressed. If the usual method is unavailable, rebuild context from records Astra selects. Preserve the goal, user corrections, pending calls and source references.

Helix preserves code, instructions, attachments, command output and replies without heuristic substitutions based on words such as `token`, `password`, `secret` or PEM boundaries. It stores its own OAuth tokens in Keychain and excludes them from logs at the source. Material printed by commands can enter history and model requests. Flag incomplete records if the disk fills up or a source is lost.

## Tools and concurrency

- Give the model a short description of the loop and actual capabilities. Load optional schemas on demand. Include relevant project instructions. Let the model choose the sequence of steps for each task.
- Bash runs in the specified working directory with the owner’s environment. Short commands return an exit code and the relevant excerpt. Save large results and return a reference. Support long commands, stdin, signals, errors and background work without model polling.
- [Code Mode](../crates/worker/README.md#helix-tools-in-code-mode) runs a script in a separate process. Calling `tool(name, args)` passes control to the service over a dedicated socket pair. The script temporarily releases its CPU and child process slots. Each call gets an operation ID and a timeline entry. The service checks the task revision and account bindings. Cancellation also interrupts nested calls. In the main script, `tool("wait", args)` registers a chat wait at the end of the turn. In a background script it waits for an event or timer independently of the chat. Notifications remain available to the lead agent.
- Each subagent has its own run, history, temporary folder and budget. Each run reports only its own requests. To total a task, sum the runs with the same `root_run` once each, including the parent. Agents share project files. Only one agent at a time controls input to a window.
- [Tokio tasks](https://tokio.rs/tokio/tutorial/spawning) let agents wait for events without a dedicated process per agent. Use [separate limits](https://docs.rs/tokio/latest/tokio/sync/struct.Semaphore.html) for model requests, CPU, processes and the browser. Keep [queues bounded](https://docs.rs/tokio/latest/tokio/sync/mpsc/fn.channel.html). Stop signals and user answers must get through even when output overwhelms the queue. Release unneeded resources while waiting.
