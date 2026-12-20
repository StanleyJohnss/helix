# Helix local protocol

The native [Transport](../macos/Transport.swift) and [Rust service](../src/ipc.rs) use a private Unix socket. Both check the peer user and the executable path for its audit token. An exclusive lease allows one owner of the database and a separate lease allows one interface per data directory. The test bundle accepts the same user only within its isolated test directory. A production build has no fixture switch.

A connection carries one newline-terminated JSON request `{cmd,args,id}` and one `{ok:true,data}` or `{ok:false,error}` reply. IDs are strings. Each request has a fresh UUID. Retrying a connection before transmission is safe. The client does not resubmit a sent request on a lost reply. The database stores a digest and a minimal receipt for durable mutations. Reusing an ID with different arguments fails. Replies cannot contain credential objects or private reasoning items.

## Snapshots

The interface asks for `snapshot` with `windowed:true`, optionally a thread ID. With no selection the service picks the most recent thread. A local unsent chat passes `draft:true` and its provisional UUID to suppress fallback. During work the client polls about every 300 ms. Otherwise it polls every two seconds. These reads never call a model. Absolute timestamps are Unix seconds unless a field ends in `_ms`.

```text
{
  cursor, thread?, events_after?, has_earlier?,
  projects:[{id,name,path,created}], threads:[{id,project,standalone,task_folder?,can_assign,empty,title,updated,status,last_run?,pinned,pinned_at}],
  runs:[{id,thread,parent?,revision,status,stage?,started,ended?,mode,effort?,account,gmail?,cwd,error?,deadline?,
         wait_for?,wake_at?,wait_note?,wait_id?,usage:{input,output,cached,missing,requests,duration_ms,last_input?}}],
  events:[{id,run,kind,text,at,data}],
  subagents:[{id,run,parent,status,title,summary,started,ended,event,timeline}],
  followups:[{id,run,account,revision,text,files?,status,at}], pending_pastes:[path],
  background_commands:[{id,run,status,title,summary,started,ended?,event,controllable,interactive}],
  questions:[{id,run,thread,status,items,answers?}],
  artifacts:[{artifact_id,run,revision,manifest,state}],
  schedules, wake, provider, gmail, update, bytes, fixture
}
```

- On an unchanged cursor the reply is just `{cursor,unchanged:true}`. Reset the cursor on thread changes. A full window contains the latest 500 events or roughly 4 MiB, whichever comes first. A single large event remains whole. `history.before {thread,before}` returns strictly older `events` in ascending ID order, their `artifacts`, the thread and `has_earlier`. Use the first loaded event ID as the exclusive boundary.
- For live updates send the last `cursor` and `after_event` together. If the reply's `events_after` matches the last loaded event, merge changed rows by event ID and artifact ID. Streaming text updates in place. Changing a chart selection marks its event as changed. On a service restart or an oversized delta, expect a new full window. The service also accepts full unwindowed reads for small test harnesses.
- Runs cover the current thread, including child agents. Questions include current-thread records and outstanding decisions in other chats, independently of event pages. Only the selected chat's pending card appears above the composer. The service binds answers to the original owner. It rejects stale decisions.
- Each thread reports its latest root run ID as `last_run`. Only a completed root can show a new result. The UI keeps the last viewed ID per chat locally so that pinning, renaming or a child finishing never marks a result unread.
- `files` accepts up to eight absolute paths. Files are limited to 12 MiB each and 16 MiB together. The initial text preview retains up to 16 KiB split between the beginning and end, with a `source_id` for the complete file. Folders supply their local path. A message with attachments may have empty text.
- Downloads run as ordinary shell commands. Their output, control and completion use the same job IDs and events as other background work.
- The agent can register a requested schedule with a prompt from any chat. Scheduled tasks bind to a project UUID or the reserved `task-folder` value. In the latter case the service creates a workspace per schedule, exposes its UUID as `task_folder` on each resulting thread and keeps the thread’s `project` null. A change to the connected Gmail mailbox does not redirect mail actions for existing chats or schedules. Other tools remain available.
- While a run is waiting, `wait_for` identifies a condition such as `job:ID`, `child:ID` or `timer`. Render the optional `wait_note` as plain text. Use the current `wait_id` to resume manually. The optional in-chat timer `wake_at` is separate from the provider expiry `deadline` and the device helper state `wake`.
- A `status` event with `data.phase="waiting"` records `wait_for`, `wake_at` and `wait_note`. A timer receipt records `phase="timer"`, `wake_at`, `actual` and `late_by` in seconds. Other events that resume a run produce a receipt with `phase="resume"`, `actual` and `reason` (`job`, `child`, `message`, `answer`, `wake` or `interface`) when the service takes the event into the next request.
- Activity lists cover all unfinished items and the 20 most recent finished items per kind in the selected thread. Replace them on each changed snapshot. A subagent’s `timeline` changes on newly visible messages and in-place stream edits. Before sending input or a signal, check the live job ID, owning run and control state again.
- A live `stage` distinguishes preparation, a pending model call, an explicit reasoning event, text output, search, tools and wait conditions. Only the phase is exposed. The `provider` object lists `effort_levels`, `default_effort`, nullable `persistent_available`, `usage_limited`, optional `usage_resets_at` and session-bound `limits`. See the [provider contract](../crates/provider/README.md).
- A tool event and its result share an `operation_id`. A background process has the same `job` ID. Sources use `source_id`. Web activities carry the provider action, query and deduplicated HTTP(S) links for that action. A message can separately carry Unicode citation ranges. Token counts include cached input in total input. Sum `requests` for inference attempts, including reported retries. Never infer plan allowance from these totals.

## Commands

| Command | Input and effect |
| --- | --- |
| `project.create` | Supply a name and optional absolute path. An omitted path creates a managed workspace. A project may contain the local app. Do not select the application bundle or service database for a workspace. |
| `thread.create` | Explicitly create a stored chat with an optional title and `project` ID. A standalone chat has a private memory scope and gets a workspace when it starts working. |
| `chat.start` | Supply a fresh canonical UUID as `thread`, the optional project and the same inputs as `send`. Thread creation and the first message commit together. A replay with the same request ID returns the same receipt. |
| `thread.rename` | Supply `thread` and a single-line `title` of up to 120 characters. A manual name prevents a late generated title from overwriting it. |
| `thread.assign` | Supply `thread`, the expected `from_project` and the new `project` ID. Use null for an unlinked chat. Only idle, non-scheduled chats can move. A move makes retained sources private, preserves tool availability and preserves files in place. |
| `thread.pin` | Supply `thread` and a boolean `pinned`. A pin preserves the project and recency. The newest pin sorts first by `pinned_at` in milliseconds. Repeating the same choice preserves its order. |
| `project.delete`, `thread.delete` | Supply the appropriate ID after stopping work. Revoke local history and matching source records. Leave workspace files in place. |
| `send` | Supply thread, text or attachments, mode (`local` or `persistent`) and account. Include the selected project ID or null to reject a stale submission after reassignment. Optional fields include `files`, `gmail` and a supported fixed `effort` in local mode. The service supplies available tools by default. Search uses an agent-written query. Set `auto_title:true` on the first message of an untitled chat to allow one title generation. Returns thread and run IDs. |
| `followup.queue`, `followup.retract` | Supply `run`, `revision`, `account` and either `text` or `files` to queue, or `id` to withdraw a pending message. The service saves the file bytes until intake or withdrawal. `pending_pastes` lists clipboard files that may need to return to a draft across chats and restarts. A queued message enters history on intake. An undelivered message remains in the transcript with its status. |
| `activity.transcript` | Supply the owning `thread`, the child `run` and optionally an exclusive `before` event ID from the same run. Returns chronological display events, `thread`, `run` and `has_earlier`. Each page contains up to 64 events or approximately 1 MiB. |
| `steer`, `cancel`, `pause`, `resume` | Target a run. Steering accepts text and attachments, keeps available tools and supersedes pending decisions tied to the old revision. Pause preserves incoming events. |
| `wake` | Supply the root `run`, `account`, `revision` and observed `wait_id`. Resume this wait once. A later wait in the same revision has its own ID. An early resumption ends the timer and gives Astra the original deadline. |
| `answer` | A question may include `options` and a `recommended` string matching one option. Missing or null options indicate free text. Send a question ID and a map containing every item ID. Supply a nonblank string for a reply or explicit `null` for **Skip**. The service lists skipped IDs in the `skipped` field of the answer event. A skip carries no decision. Only the matching open question in the current revision can accept a reply. |
| `job.control` | Supply the owning run and job plus stdin, EOF or the INT, TERM or KILL signal. |
| `source`, `command.full` | Supply run and source ID. Text source offsets are one-based line numbers. Full commands must match an archived command reference. The service verifies files off the database lock and checks ownership again before returning data. The parent may read its descendants’ file sources. |
| `artifact_state` | Supply artifact ID, revision and validated local view state. No agent call results from a view change. |
| `schedule.*`, `run.thread`, `wake.refresh` | See [schedule operations](../crates/calendar/README.md). On creation an omitted or null project uses `task-folder`. `schedule.run_now` returns task, run and thread IDs. `schedule.delete` removes a past task and its calendar history while retaining chats and working files. `schedule.history` adds a result preview and `usage` (input, output, cached, missing) for the scheduled run and its children. Later turns in the same chat have separate totals. Resolve a run to its thread or reconcile the existing wake plan. |
| `provider.*`, `gmail.*` | See [ChatGPT](../crates/provider/README.md) and [Gmail](../crates/gmail/README.md). The [usage indicator](../macos/Settings/README.md) only reads the selected profile’s snapshot. |
| `broker.next`, `broker.reply` | Transport polls for session-bound native requests and cancellation and returns only the matching response. A mutating action enters the effects journal at dispatch. An explicit refusal records `rejected`. Missing confirmation after dispatch records `unknown`. No UI means no desktop input. |
| `update.check`, `update.install`, `update.cancel`, `update.healthy` | Check a signed channel, wait for a safe restart point, cancel a queued restart, or acknowledge that the replacement window has applied its first snapshot. The service reads the caller PID from the verified socket. [Update protocol](../crates/updater/README.md). |
| `service.status` | Return `{running}` for the current session. The interface probes the existing socket without starting a service, registering a login item or asking for account data. |
| `stop` | Stop the user service after sending the reply. The interface separately disables registered services and suspends reconnect until an explicit start. |
