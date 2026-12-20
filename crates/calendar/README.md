# Helix calendar

The Rust service owns this calendar and its SQLite connection. The calendar records deadlines, combines missed runs, and prepares a single request for the optional wake helper. [Scheduled Tasks](../../docs/schedules.md) describes the user experience. The [service adapter](../../src/calendar.rs) owns timers, account checks, cancellation and communication with macOS.

## Commands

The service passes the suffix of `schedule.*` to `command`, except for `schedule.run_now`, which needs the service’s queue callback. All absolute timestamps are Unix seconds. A create request from the trusted UI looks like this.

```json
{
  "project": "project-id",
  "account": "chatgpt-profile-id",
  "title": "Morning briefing",
  "prompt": "Review the selected mailbox and prepare a briefing.",
  "date": "2027-01-11",
  "time": "09:00",
  "zone": "America/Vancouver",
  "repeat": "weekdays",
  "wake": true,
  "mode": "local",
  "gmail": "test@example.invalid"
}
```

- `create` returns the saved task. The service supplies a project UUID or `task-folder`, a ChatGPT profile and an optional Gmail address. A task created in chat also keeps the exact `model` slug and any fixed `effort`. Older tasks without a model continue to use Astra. The `task-folder` binding stores files by schedule UUID under `schedules/<id>/workspace` without creating a project. The same tools are available to new and existing schedules as in an interactive run.
- At startup the calendar converts older records in the service’s transaction. It removes the old tool list and appends a separate search topic to the editable instructions only if the topic is nonempty and missing from the prompt. This keeps the existing revision, deadlines and history. Instructions use the same 256 KiB UTF-8 limit as chat messages.
- `update`, `pause`, `resume` and `cancel` require the current `id` and `revision`. A change invalidates the previous revision. The project, ChatGPT profile and any bound Gmail address are fixed. Finished and cancelled tasks cannot be edited. A running one-time task can be cancelled. Selecting Persistent requires verified support for that model and profile. An existing Persistent task keeps its mode even if the profile reports **Not tested**.
- `schedule.run_now` takes `id` and `revision`, and returns `{id, run, thread}`. It accepts active, paused and finished tasks without an active run. An extra run keeps the revision, next deadline, wake plan and paused or finished state. If a deadline is already due, the launch consumes the accumulated period once. A concurrent launch, stale revision or second request for the same task in the same second is rejected. Replaying the same IPC request ID returns the original receipt.
- `delete` takes `id` and `revision` and returns `{id}`. Only finished or cancelled schedules with no active run can be deleted. Deletion removes the task and calendar history in one transaction. Chats and files remain. For standalone chats, the original launch event retains the task folder ID for subsequent turns.
- `list` accepts optional `project` and `account` filters. A missing or null filter leaves that dimension unrestricted. Empty and non-string filters are invalid. The trusted interface uses an empty object for its full list. `get` and `history` take an `id`. History is newest first and accepts `offset` and `limit` (default 100, maximum 1,000). The task's `last` holds its most recent history record. `active_run`, `next_due`, `pending` and `blocked` reflect the most recent reconciliation.
- `repeat` accepts `once`, `daily`, `weekdays` (Monday through Friday) and `weekly` (weekday of the start date). The first occurrence is at or after creation. A new one-time deadline must still be available. A paused recurring task skips dates while paused. An overdue paused one-time task runs once when resumed and eligible.
- The selected IANA zone stays fixed across travel. Jiff reads local zoneinfo to match macOS calendar rules. Spring gaps move to the first valid instant. Autumn folds use the earlier occurrence. Updating the zone preserves the wall time. Each launch records its original zone.

## Service contract

1. Call `init` in the service migration. Reconcile on startup, deadlines, clock changes, wake, edits and resource recovery. A local retry can revisit a blocked task. No model request is needed to check the clock.
2. `reconcile` takes a status lookup and a queue callback. Use the supplied connection inside both. An existing transaction belongs to the caller and must roll back on error. The callback checks the stored ChatGPT profile and workspace. The provider request uses the Mac’s network settings without a separate reachability check. A connection failure can fail that run. Gmail availability matters when the task uses mail. Return `Some(run_id)` to accept, `None` to defer or a `Blocked` error with a fixed user-facing reason. A savepoint covers both the callback and its history entry. If a project folder moves, Helix keeps the missed period pending, discards that attempt’s partial thread and continues other work. Dispatch workers only after commit.
3. A task has one active run and one accumulating period. A status of `completed`, `failed` or `cancelled` releases the active slot. The queue entry, next deadline and history row commit together. The unique key is `(schedule_id, revision, latest_due)`. The period includes `first_due`, `latest_due` and `count` including the last deadline. `actual` is the enqueue time and `late_by` measures seconds since the last deadline. Extra runs set `manual: true`, use their start time in both due fields and leave `consumed_through` unchanged. Existing history rows default to `manual: false` on upgrade.
4. Use `assigned` for ongoing computation and `current` before a scheduled Ask reply or an external effect. Both take the root run ID. A newer deadline revokes prior authority even before timer delivery. The daemon separately checks user intent and reconciles uncertain effects. When deleting stopped chats call `delete_run` for each owned run. Removing a history link preserves the latest consumed deadline against clock rollback. `delete_project` removes all corresponding calendar data.
5. `next_due` selects the next timer. `wake_plan` chooses one eligible future deadline. Request wake one minute early when possible and otherwise at the deadline. Only the opaque UUID and wake time go to the helper. The service reconciles obsolete requests and displays actual registration and helper status separately.

## Verification

`cargo test -p helix-calendar -j 2` uses isolated SQLite databases, explicit times and local queue callbacks. On macOS it also compares a scheduled instant with the system's read-only date formatter. The tests never sign in, install a service, submit an IOKit request or wake a device.

`cargo test -p helix --bin helix-service calendar::tests` exercises the service with temporary folders and simulated provider, clock and account states. It checks manual dispatch, usage, restart, deletion and follow-up access to the same files. A blocked schedule waits up to a minute between checks unless an earlier timer or event arrives. Recovery combines missed periods once and preserves the original accounts.
