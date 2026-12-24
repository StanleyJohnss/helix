# Goals with verification, and rewind

No database migration. New state lives in files under the service data directory, and rewind moves existing rows.

## Goals

A chat has at most one goal: what done looks like, up to 12 checks (shell commands or plain criteria) and optional limits (attempts, minutes, tokens). With no checks, the goal text is the one criterion. State is `goals/<thread>.json`.

```
active ── model gives a final answer ──> verifying ──> passed
  ^                                         │
  │            a check failed               ├──> unmet    (limit reached)
  └─────────────────────────────────────────┤
                                            └──> stalled  (same failure 3 times; run paused)
```

- The service runs command checks itself in the run's folder and records the exit code and output. A check without a recorded execution is never `passed`.
- Criteria are judged by a separate request, only after every command passed. A `pass` needs a quote that the service finds in the supplied evidence; otherwise it is `unverified`, which does not pass. A quote of the final answer counts only when nothing was run or changed, and says so.
- A failure goes back to the model as an event and the same run continues. The loop counter is the same `Repeats` type that guards repeated tool calls.
- The pending verification is written before the turn commits. A restart, pause or retry runs it again. A steer or new message replaces it, and cancel kills the running command.
- A time or token limit reached between requests triggers one last verification and ends the run.

## Rewind

From a message that started a turn. The runs from that message on move, with their memory blocks and revisions, to a new chat named `<title> (before rewind)`. Nothing is deleted, so the abandoned branch stays readable and `rewind.undo` moves it back.

File restore is optional. The target is the first snapshot Helix took for the moved runs, before their first command or edit. The preview lists every path that differs from the current folder, including edits made by you since. The chat moves and a record is written before any file changes, so an interrupted restore can be undone. Snapshots of turns older than 30 days expire, and the preview says when that limits the restore. A safety snapshot is saved first; undo merges it back three-way and leaves later edits in place as conflicts.

If the goal belonged to a moved turn, its results are cleared; undo brings them back.

Refused while work is active in the chat, and for file restore, in the same folder. Sent mail, web and browser actions, scheduled tasks and files outside the folder are listed as not undone.

## Discarding one file

The Changes panel sends `project.discard` with the file's reviewed digest. A file that changed since the review is skipped with a reason.
