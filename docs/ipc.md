# Helix local protocol

The native [Transport](../macos/Transport.swift) and [Rust service](../src/ipc.rs) use a private Unix socket. Both check the peer user and the executable path for its audit token. An exclusive lease allows one owner of the database and a separate lease allows one interface per data directory. The test bundle accepts the same user only within its isolated test directory. A production build has no fixture switch.

A connection carries one newline-terminated JSON request `{cmd,args,id}` and one `{ok:true,data}` or `{ok:false,error}` reply. IDs are strings. Each request has a fresh UUID. Retrying a connection before transmission is safe. The client does not resubmit a sent request on a lost reply. The database stores a digest and a minimal receipt for durable mutations. Reusing an ID with different arguments fails. Replies cannot contain credential objects or private reasoning items.

## Snapshots

The interface asks for `snapshot` with `windowed:true`, optionally a thread ID. With no selection the service picks the most recent thread. During work the client polls about every 300 ms. Otherwise it polls every two seconds. These reads never call a model. Absolute timestamps are Unix seconds unless a field ends in `_ms`.

```text
{
  cursor, thread?, events_after?, has_earlier?,
  projects:[{id,name,path,created}], threads:[{id,project,title,updated,status}],
  runs:[{id,thread,parent?,status,started,ended?,mode,account,gmail?,grants,error?,deadline?,
         usage:{input,output,cached,missing,requests,duration_ms,last_input?}}],
  events:[{id,run,kind,text,at,data}],
  questions:[{id,run,thread,status,items,answers?,approval}],
  artifacts:[{artifact_id,run,revision,manifest,state}],
  schedules, wake, provider, gmail, update, bytes, fixture
}
```

- On an unchanged cursor the reply is just `{cursor,unchanged:true}`. Reset the cursor on thread changes. A full window contains the latest 500 events or roughly 4 MiB, whichever comes first. A single large event remains whole. `history.before {thread,before}` returns strictly older `events` in ascending ID order, their `artifacts`, the thread and `has_earlier`. Use the first loaded event ID as the exclusive boundary.
- For live updates send the last `cursor` and `after_event` together. If the reply's `events_after` matches the last loaded event, merge changed rows by event ID and artifact ID. Streaming text updates in place. Changing a chart selection marks its event as changed. On a service restart or an oversized delta, expect a new full window. The service also accepts full unwindowed reads for small test harnesses.
- Runs cover the current thread, including child agents. Questions include current-thread records and outstanding decisions in other chats, independently of event pages. Only the selected chat's pending card appears above the composer. The service binds answers to the original owner. It rejects stale decisions.
- A tool event and its result share an `operation_id`. A background process has the same `job` ID. Sources use `source_id`. Web activities carry the provider action, query and deduplicated HTTP(S) links for that action. A message can separately carry Unicode citation ranges. Token counts include cached input in total input. Sum `requests` for inference attempts, including reported retries. Never infer plan allowance from these totals.

## Commands

| Command | Input and effect |
| --- | --- |
| `project.create`, `thread.create` | Supply a name and optional absolute path, or a project ID and optional title. An omitted path creates a managed workspace. |
| `project.delete`, `thread.delete` | Supply the appropriate ID after stopping work. Revoke local history and matching source records. Leave workspace files in place. |
| `send` | Supply thread, text, mode (`local` or `persistent`), account and grants. Optional fields include explicit file paths, the Gmail address and a public research topic. Grants are workspace, extensions, search, gmail, browser, personal and mac. The service returns thread and run IDs. |
| `steer`, `cancel`, `pause`, `resume` | Target a run. Steering includes text and invalidates prior grants and pending decisions for that revision. Pause preserves incoming events. |
| `answer` | Send a question ID and a map of item IDs to answers. Only an explicit `Approve` on the exact live approval card grants an action. |
| `job.control` | Supply the owning run and job plus stdin, EOF or the INT, TERM or KILL signal. |
| `source`, `command.full` | Supply run and source ID. Text source offsets are one-based line numbers. Full commands must match an archived command reference. |
| `artifact_state` | Supply artifact ID, revision and validated local view state. No agent call results from a view change. |
| `schedule.*`, `run.thread`, `wake.refresh` | See [schedule operations](../crates/calendar/README.md). Resolve a run to its thread or reconcile the existing wake plan. |
| `provider.*`, `gmail.*` | See [ChatGPT](../crates/provider/README.md) and [Gmail](../crates/gmail/README.md). The separate [Usage window](../macos/Settings/README.md) has no tool or command surface. |
| `broker.next`, `broker.reply` | Transport polls for session-bound native requests and cancellation and returns only the matching response. No UI means no desktop input. |
| `update.check`, `update.install`, `update.cancel`, `update.healthy` | Check a signed channel, wait for a safe restart point, cancel a queued restart, or acknowledge that the replacement window has applied its first snapshot. The service reads the caller PID from the verified socket. [Update protocol](../crates/updater/README.md). |
| `stop` | Stop the user service after sending the reply. The interface separately disables registered services and suspends reconnect until an explicit start. |
