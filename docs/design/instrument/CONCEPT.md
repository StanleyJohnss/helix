# Instrument: the strand

Helix is a durable job that several minds and machines work on at once, mostly
while nobody watches. The interface has one shape for all of that work: a strand.

**Color says who is working. Shape says what state the work is in.**

| State | Shape | Moves |
|---|---|---|
| Working | two strands turning around each other | yes, the only state that loops |
| Waiting | the strand lies flat with an open end, no model requests | no |
| Done | folds into a check | once |
| Failed | the strand is broken, red only for commands | once |
| Stopped | ends in a square, keeps its hue | once |
| Needs an answer | a question mark | no |
| Command | a straight dashed line with no hue | ticks while it runs |

Astra is mint. Agents take azure, iris, rose, moss in order and keep that hue on
every surface. Commands stay neutral.

## Files

- `tokens.css`: color, type, radius, motion, controls, the glyph
- `kit.js`: icons, the strand glyph, the braid
- `system.html`: the system on one page, built from those two files
- `work.js`: mock data. The live run is a pure function of time
- `index.html`, `app.css`, `app.js`: the app

`index.html?t=239` freezes the live run at that second. `&answer=0` or `1`
answers the question, `&theme=dark` or `light` sets the appearance.

## Agents and background commands

| Surface | Job | Source |
|---|---|---|
| Lanes in the thread | Where an agent started and where its result came back | `subagents[].run, parent, started, ended` |
| Shelf over the composer | What is running right now, and Wake when Astra waits | `runs[].status, wait_for, wait_id` |
| Activity: the braid | The whole run over time, Astra on top | same, plus `status` events with `phase` |
| Activity: rows | Live action, elapsed time, “Astra waits” on the item in `wait_for` | `subagents`, `background_commands` |
| Agent detail | Task, transcript, result, its commands | `activity.transcript` |
| Command detail | Command, output, Interrupt and Terminate | `job.control` with INT and TERM |
| Sidebar | One dot per running agent, the state of each chat | needs counts per thread, see below |
| In the background | Every chat, timer and schedule the service holds | `threads`, `schedules`, `wake` |

A question sits over the shelf, names the step that depends on it and leaves the
other work running. You can pick an option, write your own answer or skip. A skip
or no answer never counts as a yes: the dependent change stays off.

Interrupt and Terminate send different signals, and the row changes only when the
command exits. Stopping a run also ends its timer. A result claims only what was
measured: stop the last benchmark and the reply has no final number.

Kept from the harness: goal versions word for word, memory edits by Astra,
evidence with the time and file version, chat timers that never wake the Mac.

## Logo

Coil: one glossy tube wound into a helix. The color runs through the app's own
hues, mint for Astra, then azure, iris and rose for the agents. `logo.html` shows
sizes and themes. `sh logo/build.sh` renders the images and packs
`logo/Helix.icns`. The menu bar mark is `coilMark` in `kit.js`. Earlier options
are in `logo-styles.html` and `creature.html`.

## Needs a decision or service work before SwiftUI

- **Logo** replaces the cloud mascot in the Dock, menu bar, sidebar and README.
  The shipped files in `assets/macos` are unchanged.

- **Stop Agent** assumes `cancel` accepts a child run. The current interface has
  no control for it.
- **Dots in the sidebar and the background list** need agent counts for threads
  that are not selected. `subagents` covers the selected thread only.
- **Hue** is assigned by start order in the client and must survive a restart.
- **Icons** need custom SF Symbols for strand, wait, split, merge, fold, evidence.
- **Reduce Motion** reloads this page when it changes. The app should switch live.
- **Not checked:** VoiceOver, real provider data and the native SwiftUI rendering.
