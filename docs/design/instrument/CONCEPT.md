# Instrument: design built around the Helix harness

Codex and Claude show a conversation. Helix runs a durable job in a per-user
service, and the model curates its own memory. The design makes that machine
visible instead of hiding it behind a chat.

## What only Helix does (from docs/runtime.md, docs/experience.md, docs/ipc.md)

| Harness fact | Where it shows in the mockup |
|---|---|
| A run outlives the window, requests and sleep. States: running, waiting, paused. Waiting has a wake condition and makes zero model requests. | **Run rail** in the thread: every wait, resume, sleep gap and lateness (`phase=waiting/timer/resume`, `late_by`) is a node on one line. **Status capsule** shows the condition and **Wake**. |
| The service, not the window, owns runs and schedules. | **Service line** in the sidebar footer: runs, waits and the next Mac wake, with Close Window / Quit Interface / Stop Helix Service. |
| The user's instructions are kept verbatim and versioned apart from model notes. Follow-ups are queued into the running task. | **Goal** with versions on the rail and in the inspector. A follow-up during a run becomes "Goal v2". |
| Astra owns working memory: it hides and shows blocks, rewrites notes, keeps evidence excerpts, undoes its own edits. Originals stay in the archive. | **Memory** tab: context composition by provenance, Astra's notes with version, the edit log with Show/Restore, archive size and search scope. Memory edits also appear on the rail. |
| Every conclusion is tied to the file version or moment it was observed. | **Evidence** tab and inline observation stamps in replies. A claim goes **Stale** when the file changed after the observation. |
| Ask does not stop independent work; only the dependent step waits. | Question rows on the rail name the step that waits. |
| Subagents have their own run, notes and budget. | Branch nodes on the rail and the Run tab list. |
| Missed schedules coalesce into one run; a schedule can request a Mac wake (not guaranteed). A chat timer never wakes the Mac. | Sleep gap on the rail. The chat timer and the schedule wake are listed apart in Run and in the service popover. |

## Signature

The rail. One hairline per run with typed nodes: dot for an action, ring for a
wait, diamond for a goal version, notch for a memory edit, dashed segment for
time the Mac slept, branch for a subagent. It is the "instrument" readout and
appears nowhere else.
