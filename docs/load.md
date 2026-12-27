# Local load experiment

Build and run this from the repository root on an unlocked Mac.

```sh
scripts/build.sh --fixture --release
/usr/bin/python3 -B scripts/load.py
```

For a quick check, use `--agents 1`. Use `--service-only` for a separate headless measurement. The script requires no Python packages. It checks the fixture bundle marker and service response before sending any tasks. Each trial has a new temporary home and database. It directly starts the fixture binaries, does not register a service and removes only its own temporary directory.

## Workload

Run 1, 5 and 20 independent projects and chats. In each, a deterministic provider requests a background log-producing command, waits and finishes. Require a source ID on the recorded job output. Then submit a long job in each chat, wait for all runs to enter the waiting state, cancel each one and check for cancelled states and worker shutdown. The native interface displays the first chat and measures full snapshots of the visible history window during the workload. Stop both the interface and the service and check the identities of observed processes again.

Each pass prints JSON. Run without concurrent builds. The fixture workload launches zero builds and zero live models. No ChatGPT plan, account, Codex process, paid inference, real delivery or power event is involved. This experiment measures local overhead. It cannot establish answer quality, plan usage, cache efficiency or comparative cost.

## Reading the measurements

- Wall and CPU time cover submission through cancellation and worker drain. CPU time is the change in Darwin `proc_pid_rusage` user and kernel ticks for the service and UI, including reaped descendants. Mach timebase converts ticks to seconds. Mean CPU uses 100% for one logical core.
- The sampler walks each root's children every 25 ms. Peak footprint and resident memory sum each sample across the process tree. RSS can count shared pages repeatedly. Short-lived peaks may fall between samples. Processes launched independently by the OS are outside this tree. The sampler and build tools are excluded.
- Pressure is the system-wide `kern.memorystatus_vm_pressure_level` value while sampling. A value of 1 indicates normal pressure. Other apps affect the result.
- Frame latency covers a full windowed snapshot round trip, view update, forced display and Core Animation flush in the test window. This measures client-side presentation work, without measuring scan-out to the display. The p95 uses the nearest rank. A small sample is a smoke check.
- After shutdown, the sampler compares PID and process start ticks together to avoid counting an unrelated process reusing a PID. A surviving observed process fails the run.

## Rust benchmarks

Run [`scripts/bench.sh`](../scripts/bench.sh) on a quiet Mac. The [harness](../benches/hot_paths/harness.rs) uses stable Rust and the optimized Cargo bench profile. It selects ignored test modules to reach private functions and runs them serially. Archive search uses ripgrep from `PATH`. No bundle, desktop session or account is needed.

Each JSON line gives the operation, operations per batch (`batch`), sample count and median and nearest-rank p95 in nanoseconds per operation. These are percentiles of batch averages. The harness discards three warm-up batches and measures 31. Fixture setup is outside the timer. Dropping each result is included. The script fails if any expected operation is missing. Compare the same command on the same machine, filesystem and toolchain. File and Git caches can stay warm even on the first capture of a fresh repository.

| Operation | One iteration |
| --- | --- |
| [Capture](../src/workspace/shadow/capture.rs) | Scan 1,024 small files in 16 folders into a new private Git store or rescan the unchanged project after saving a baseline. Includes Git subprocesses. |
| [Merge](../src/workspace/merge.rs) | Merge 2,048 lines in memory with 32 replacements on each side. Separate, adjacent and conflicting changes run independently. |
| [History](../src/history.rs) | Read the latest 500 events or eight new events and one edit from 100,000 events over 1,000 runs in SQLite. |
| [Archive](../crates/memory/src/archive.rs) | [Copy, hash, sync and register](../crates/memory/src/archive/write.rs) a 1 MiB log in a fresh store, or [verify and recall](../crates/memory/src/archive/read.rs) a match near its end. |
| [Replay](../crates/memory/src/replay.rs) | Rebuild input for 128 exchanges with 4 KiB previews, then repeat with 16 outputs hidden. |
| [Sheets](../benches/hot_paths/sheets.rs) | Parse a weighted average formula or evaluate it over 1,024 rows. Change one price and recalculate 10,000 invoice lines and their total in memory, then measure the full XLSX edit separately. |
| [Data Studio](../benches/hot_paths/data.rs) | Profile the amount column and sum amounts by city over the same 100,000 orders in CSV and Snappy Parquet. The source index stays warm. Each SQL query runs again with `refresh`. |
| [CAD](../benches/hot_paths/cad.rs) | Set the gear width to 9 mm in the gearbox example and build it with a fresh cache. Separately measure STL export, GLB export and STEP import including tessellation. |
| [Office](../benches/hot_paths/documents.rs) | Build viewer models from a DOCX with 1,024 linked paragraphs and a PPTX with 64 slides and speaker notes. |
| [Memory](../benches/hot_paths/memory.rs) | Search 480 archived exchanges for a single literal match, including verification and ripgrep startup. Estimate the effect of hiding 16 tool results spaced across the same history. |

The [service cases](../benches/hot_paths/service.rs) use in-memory SQLite and disposable files. They exclude service startup, IPC and UI work.

## One window over many cycles

Build the fixture as above. `/usr/bin/python3 -B scripts/ui_soak.py` drives one window through eight cycles. In each cycle it switches between a long and a short chat, streams an answer into a new chat and deletes that chat, opens two Workspace documents (Markdown, code, HTML, PDF, XLSX and DOCX in turn), opens a copy of the 3D gearbox, opens and closes a browser tab, Activity, Changes, Memory, one Settings pane, Quick Open and Quick Entry, switches theme and resizes the window. For a long run pass `--cycles 500 --every 25 --classes --out FILE`. Use `--only solid entry themes` to isolate the 3D tab, Quick Entry and theme switches. Pass `--themes` followed by the theme IDs to change the rotation.

The window soak waits for the first gearbox mesh on disk. Later cycles wait for the tab to open and may close it before Metal finishes drawing. To check every upload and draw, run `HELIX_SOLID_CYCLES=100 macos/Workspace/Tests/check-solid.sh "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/helix-service"`. Each cycle opens the gearbox, reads back one completed offscreen frame, closes the tab and verifies that the view, renderer, meshes and Metal buffers are released. It prints Metal allocation bytes before and after close.

To check the actual model and effort a Quick Entry draft sends, run `scripts/build.sh --fixture --release` and then `/usr/bin/python3 -B macos/UI/Tests/check-quick-choice.py` in the same checkout. Keep the same `CARGO_TARGET_DIR` for both commands. The check links the test to the fixture’s Swift objects, saves a restart checkpoint and starts a chat with the scripted service.

Each sample shows the footprint, resident memory, file descriptors and threads of the interface and the service, and the memory and number of the WebKit processes that belong to the interface. macOS assigns those processes to whatever started the script, so run no other WebKit program from the same terminal during a run. The end of the report gives the growth per cycle over the second half of the run, by least squares. `--classes` also counts live objects with the system tool `heap`, which covers web views, timers and observers, and lists the classes that only rise. A cache fills in the first cycles, so judge a class over at least 50 of them. `--graphics` uses macOS `footprint` to report dirty and compressed bytes in the interface’s graphics categories, including IOSurface and IOAccelerator when available. These figures cover offscreen allocations. They cannot tell you GPU utilization or frame rate. The script checks for surviving WebKit helpers and child processes seen at cycle boundaries after the fixture shuts down. `--hold` keeps the window open at the end for `leaks`, `vmmap` or `malloc_history`.

AppKit, SwiftUI and WebKit keep some small objects each time a text view or text field appears, the window changes size or a page closes. In a run of 500 cycles on 25 December 2026 (macOS 26.6) they added about 30 KiB a cycle, while the footprint, descriptors and threads stayed level. A SwiftUI program without Helix code leaves the largest group, `NSKeyValueDependency` and its blocks, behind in the same way. The window stays off screen, so memory that belongs to frames on a display is not measured.

## Long histories and parallel agents on PR #1

Build the optimized fixture as above. Use `/usr/bin/python3 -B scripts/long_load.py` for one chat or add `--parallel` for three waves of five chats. The script seeds a closed, disposable database with 1,000 completed runs, 100,000 events, 10,000 request records, 5,000 background jobs and their consumed inbox entries. It then starts the service, loads the first window and measures two phases.

1. Rename the chat 40 times. After each rename request an incremental snapshot without moving the event boundary. The latency measures IPC through decoding the reply. Service CPU includes the renames. This exercises a changed cursor without new messages.
2. Submit a parent turn that delegates to 20 children per chat. Each child uses a real local command and the scripted provider. Poll the first chat with both cursors and compare reconstructed runs against a full snapshot. Verify every chat, worker shutdown, SQLite integrity and foreign keys. The normal eight active runs and five concurrent model requests still apply. One hundred submitted children do not all run at once.

The table compares the original tool schema baseline (`Give Astra concise tool schemas and focused help for workspace and screen`) with the harness changes alone. Both versions ran the same scripts on 12-core Apple silicon, macOS 27.0.1. The long-history workload measures the service process tree. The short workload uses `scripts/load.py --agents 20`, including the native client and forced full refreshes. Neither runs live models. Values are medians of five paired trials with alternating order after builds finished. Short-lived workers can start and exit between samples, particularly in the fast metadata phase.

| Workload | CPU seconds, PR → optimized | Peak footprint MiB, PR → optimized | Elapsed seconds, PR → optimized |
| --- | ---: | ---: | ---: |
| 40 changes with a stationary tail | 0.731 → 0.052 | 17.0 → 11.5 | 0.839 → 0.057 |
| 20 child agents in the seeded chat | 0.825 → 0.562 | 22.2 → 17.0 | 1.697 → 1.565 |
| 20 independent chats with UI | 1.291 → 1.301 | 341.2 → 340.2 | 1.579 → 1.612 |

The median incremental snapshot took 20.58 → 1.24 ms. For the 20-chat UI run the median forced frame took 22.28 → 19.14 ms and the per-trial p95 was 94.54 → 100.51 ms. These short runs are sensitive to scheduling.

In a separate `--parallel` run all 300 children finished. Peak sampled footprint across the three waves was 22.6, 19.5 and 20.0 MiB. No observed workers survived shutdown. This checks repeated scheduling on a large existing history. A multi-day soak remains untested.

The [WebKit fixture](../macos/Browser/README.md#checks) ran three batches of 300 reads on one loopback page. Median client CPU fell from 235 to 97 ms and broker-wide notifications from 900 to zero per batch. Wall time fell from 437 to 321 ms. WebKit subprocess CPU and GPU work are outside this measurement. In the native UI, covered windows pause the Metal sky and looping effects. An animation being paused does not establish a particular GPU percentage.

The extra SQLite indexes cost disk space and first-open work. A connection keeps a temporary size counter and one change cursor per touched run. The interface keeps one current row projection and indexes runs in insertion order. While following the tail it can release older pages. Reading older pages or keeping interactive documents open can retain more memory.

## Repeated work and service kills

Build the [fixture](../scripts/build.sh) with `--fixture --release` or pass `--binaries DIR` with matching copies of `helix-service` and `helix-worker`. These checks use temporary homes and a scripted provider. Neither opens a window.

```sh
python3 -B scripts/soak.py --series deleted --cycles 20 --sample-every 5
python3 -B scripts/soak.py --faults --cycles 4 --seed 7
```

[The soak](../scripts/soak.py) repeats commands, jobs, Code Mode, persistent MCP calls, forks, follow-ups, cancellation and Rewind with files. `pool` reuses ten chats, `new` adds one per cycle and `deleted` removes each chat. The default is 500 cycles of `deleted` with a sample every 50 cycles. Even a shorter run checks the last cycle.

Each sample compares the service with its idle state before the first task. More than four extra descriptors, three extra threads or one extra child fails the run. These allowances cover the project MCP server and blocking workers. No active task, job, call, request, question, fork or rewind pin may remain. For `deleted`, the footprint may grow by up to 16 MiB from idle and table counts may grow only by the workload’s receipts, retired scratch entries, snapshots and discarded forks. The check counts live documents in `message_fts`. SQLite can keep index segments after deleting the last document, so the disk budget covers `message_fts_data` and `message_fts_idx`. The service can use another 1 MiB plus 32 KiB per cycle on disk outside the project. The SQLite write-ahead log has a separate 8 MiB budget to allow page reuse. The report also shows per-cycle growth over the second half, or the full run if it took just one sample.

The deletion check exposed one `context_fit` row per deleted chat until service restart. Deletion now clears the chat’s request size estimates and those of its agents in the same transaction. Startup still clears stale estimates from older versions.

`--faults` sends SIGKILL to a worker while its service stays up, then to a service during a v7 workspace migration, a file rewind and a fork apply. A fixture-only socket stops both transfers after one of two writes. Recovery must leave both files intact, preserve the partial result and restore the original pair on explicit undo or snapshot restore. The migration must roll back before a normal restart upgrades the database.

The seeded cycles then interrupt three simultaneous tasks per service kill. Four cycles cover background work, the final streamed answer, foreground work and the first request. The script varies the delay up to 1.25 seconds. Both commands mark their writes before interruption so a check never depends on replaying an uncertain operation. Every accepted task must complete, every expected marker must occur exactly once and the ledger must match the interruption. Each recovery checks project contents, saved snapshot references, Git objects and SQLite `quick_check`, `integrity_check` and `foreign_key_check`.

Results on 24 December 2026, debug build, arm64 macOS, the three series at the same time, seed 7 for the kills:

| Series | Cycles | Footprint, cycle 50 → 600 | Descriptors | Threads |
| --- | ---: | ---: | ---: | ---: |
| `pool` | 600 | 11.2 → 12.4 MiB | 17 | 7 |
| `deleted` | 600 | 10.0 → 11.1 MiB | 17 | 7 |

The earlier script checked that all 600 accepted tasks ended after 200 kills and no command ran twice. It allowed failed runs and did not check for missing commands.

With every chat deleted, one receipt per client command, one scratch folder, one workspace snapshot and about 11 KiB of snapshot files stay per task. Scratch folders and snapshots follow their 30-day retention. The daily cleanup keeps the newest 10,000 receipts and removes the empty tickets left by saved evidence. Footprint still rose by about 2 KiB per cycle in the second half of the 600 cycles. A separate `deleted` run of 2,500 cycles (15 minutes) levelled off: every sample from cycle 1,375 to 2,500 was 11.8 MiB. A release build with this fix and the recovery fixes of the same day stayed between 8.4 and 9.9 MiB from cycle 1,000 to 2,500, with 17 descriptors, and retained all 600 task records across 200 kills without repeating a command. These runs do not replace a multi-day soak with the app open.

### Headless release fixture, 27 December 2026

These runs used separate temporary homes on arm64 macOS, one series at a time. Each row compares the first periodic sample with the last. Every periodic sample recorded 19 service descriptors, seven threads and one persistent MCP child.

| Series | Cycles | Sample interval | Service footprint | Growth over the reported interval |
| --- | ---: | ---: | ---: | ---: |
| `deleted` | 300 | 30 | 6.9 → 7.6 MiB | 2.13 KiB/cycle over 150–300 |
| `pool` | 200 | 40 | 7.6 → 13.1 MiB | 34.80 KiB/cycle over 120–200 |
| `pool` | 2,000 | 100 | 9.7 → 47.3 MiB | 8.82 KiB/cycle over 1,000–2,000 |
| `deleted` | 2,500 | 125 | 7.4 → 12.2 MiB | 2.04 KiB/cycle over 1,250–2,500 |

The ten chats in `pool` keep their history. From cycle 1,300 through 2,000 their service footprint stayed within 46.8–47.5 MiB. In `deleted` the database still retained receipts and workspace records. All checks for unfinished work, retained rows and disk growth passed.

Two separate instrumented fixtures measured `deleted` over cycles 500–1,000. With the [usual SQLite cache](../src/store.rs), footprint grew by 2.14 KiB per cycle and SQLite allocations by 1.95 KiB. Setting only the test writer’s cache to 1,024 KiB reduced those rates to 0.35 and 0.17 KiB. The service still uses its original cache setting.

In a further run the [diagnostic history](../src/diagnostics.rs) filled its 64 slots. Live Rust allocations then stayed at 445,944 bytes at cycles 700, 800, 900 and 1,000. The temporary run and event change tables were empty at each sample. The [list cursor](../src/history.rs) retained the IDs of 1,000 deleted chats and 50 temporary Rewind branches until shutdown. A client reading from its initial cursor received exactly those 1,050 removals.

The four targeted interruptions passed. With `--faults --cycles 12 --seed 7`, the service recovered all 36 accepted tasks and the check found each of the 72 command markers exactly once.

## Histories of any size

`scripts/scale_load.py` seeds a closed, disposable database and measures the service over normal IPC: start, opening and switching chats, one change, an earlier page and, with `--idle`, a period with no client connected. Set `--chats`, `--projects` and `--events`, or add `--single` to put the events in one chat. Pass two fixture bundles to `--bundle` with `--pairs 5` to compare builds in alternating order on fresh copies of the same data.

## Idle memory of an installed app

Measured with `footprint` on 25 December 2026 on an Apple M4 with macOS 26.6.2. The installed release build of Helix 0.2.0 had been running for 82 minutes with its window open, five chats in the history and no active task.

| Process | Footprint |
| --- | ---: |
| `helix-service` | 7,153 KB |
| `Helix`, the interface | 85 MB |
| `helix-wake`, the wake helper | 2,096 KB |

The service used 0.92 seconds of CPU time in those 82 minutes. This is one sample on one Mac. Memory grows with open documents, browser tabs and running tasks.

## Measured on 20 December 2026

Three runs on arm64 macOS 27.0.1 with 12 logical cores used the optimized test bundle with shared workspaces, question and completion indicators and the updated sidebar. No update was pending. All nine trials recorded normal memory pressure (1), zero active builds, zero live models and zero surviving observed processes. The table reports the median of each measurement across the three trials at each concurrency level.

| Tasks | Elapsed (s) | CPU (s) | CPU (% of one core) | Peak footprint (MiB) | Peak RSS (MiB) | Peak processes | Frame median (ms) | Frame p95 (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.685 | 0.190 | 28.2 | 49.0 | 139.1 | 5 | 8.09 | 36.68 |
| 5 | 0.828 | 0.386 | 44.5 | 68.4 | 164.9 | 17 | 17.07 | 46.93 |
| 20 | 2.071 | 1.028 | 49.6 | 86.8 | 187.9 | 26 | 15.07 | 46.12 |

Each trial sampled 7–21 frames. At 20 tasks the per-trial p95 ranged from 44.36 to 52.27 ms. Before indexing questions per thread and skipping unchanged sidebar rows, three runs of the same workload measured 19.18 ms median and 54.64 ms p95 at 20 tasks. These short tests measure a full refresh including IPC. They cannot establish sustained frame rate or input latency during long conversations, network access or browsing.

## Browser and Mac controls, 26 December 2026

### Installed app and live model

The measurements recorded in `decd827` cover several Computer Use builds. The last of those builds described additional actions in every request. The integrated build keeps the original tool definitions and provides those details in [screen help](../macos/Browser/help.json) on demand. The live timings below may differ when Astra needs a help call.

On an unlocked Apple silicon Mac running macOS 27.3.1, the signed Helix 0.2.1 app ran GPT-6.3 Astra at high effort through the ChatGPT plan. Each row uses two new chats with the same Russian prompt and the same local tour page. Only the loopback port and confirmation number varied in the task. Astra had to choose the first tour after a cutoff with room for three guests, fill three fields, submit once and report the receipt. The test runner checked the submitted values, the number of submissions and the receipt in the answer.

| Version | Elapsed seconds | Model requests | Screen calls | Failed screen calls |
| --- | ---: | ---: | ---: | ---: |
| Installed baseline | 56, 57 | 12, 13 | 20, 20 | 3, 3 |
| Dropdown options and IDs for unchanged fields | 54, 52 | 12, 12 | 11, 11 | 0, 0 |
| Read after each action and a short wait after a click | 33, 33 | 8, 8 | 7, 7 | 0, 0 |
| Grouped field edits | 26, 26 | 6, 6 | 5, 5 | 0, 0 |
| Repeat with polling guidance | 26, 28 | 6, 6 | 5, 5 | 0, 0 |
| Final build, browser on another Space | 30, 26 | 6, 6 | 5, 5 | 0, 0 |

All runs in the table produced exactly one correct submission. The service clock has one-second resolution. Counts include screen calls from Code Mode. A call can perform more than one dispatch. For example, the service records each field in a form separately and asks the interface for a new view after the last edit. Timing depends on model decisions, the connection and service load.

The [live checks](../macos/Browser/README.md#live-astra-checks) ran in four more chats with the browser window full screen on a separate macOS Space. The English form took 25.8 seconds, the canvas drag and click took 27.3, the moving light took 29.8 and the optional Cloudflare test widget took 34.9. All four pages reported hidden at submission. Each received one valid submission and the model returned each receipt. All 48 screen calls succeeded. The main window stayed on the current Space, Helix received no activation events and the system pointer ended at the same point. Opening pages in the user's own browser panel during the test did not pause the task.

On the final build, the same four checks took 25.2, 30.3, 31.8 and 38.4 seconds respectively. They produced four correct receipts and 53 successful screen calls, with no failures. With the two final tour runs in the table, that makes six tasks and 63 screen calls while the browser stayed on another Space.

On another moving-light task the model scored four hits on four different beats in each of three runs. It took 43 seconds with 60 small PNGs, 34 seconds with 214 calls to `sample` and 41 seconds with 25 calls to `sample` after adding a hint to wait between unchanged polls. Each sampling run needed only one PNG. The hint reduced polling in this trial. The timing varied even with the same task.

On a separate visual task, the model initially saw five labels with no drawings on two consecutive images. After the CSS clock fix, it identified the shuffled shapes but first tried to reuse an expired ID. Providing a fresh empty field with the image cut that run from eight model requests to six and from 37 to 27 seconds. A later check with a different order took 31 seconds and also produced one correct receipt.

In [I'm Not a Robot](https://neal.fun/not-a-robot/), the ninth level took 242 seconds. All 56 screen calls succeeded. The service recorded 237 seconds inside the model request path, including two requests of 65 and 76 seconds. Network and server times are combined. A separate local measurement of the first four images (5.22 MB of PNGs, 6.96 MB of image JSON) took a median 21 ms to parse and 5 ms to serialize over 11 trials. It excludes model processing and transmission.

On level 11 the observer switched to the browser Space about nine seconds into the run and returned to the main window about 12 seconds later. The model succeeded on the first try. The run took 180 seconds, with 175 in model requests. Locally re-encoding two 3024 × 1720 PNGs from that run as quality 0.9 JPEGs kept the pixel dimensions and reduced 7.66 and 10.89 MB to 2.12 and 2.69 MB. On a text and shapes page a 132 kB PNG grew to 171 kB. JPEG can lose fine detail. It is optional and the size measurements do not predict end-to-end speed.

On level 12, the installed app sent a 2000 × 1462 JPEG overview (372 kB), a 772 × 772 PNG detail (1.09 MB) and a 5.6 kB PNG of the next level's title. The model finished in 40 seconds, using 11 successful screen calls and one press of Verify. The next image showed level 13, Reverse. This level used different content from level 11, so its time cannot isolate a JPEG speedup.

On the final build the model completed level 13 on its first try with the browser on another Space. All 15 screen calls succeeded in a 43-second run. A cropped snapshot showed level 14, Affirmations. Including this run, seven consecutive background tasks completed with 78 successful screen calls.

### Follow-up runs on the installed app

The signed app on the same Mac used GPT-6.3 Astra at high effort through the ChatGPT plan. Each trial used a fresh chat. The browser pages were hidden. Local tasks used disposable data and a server or AppKit form that recorded the actual result. Counts include screen calls from Code Mode. Concurrent builds and model latency varied, so individual wall times do not establish a repeatable speedup.

| Task | Earlier build | Updated build | Independent check |
| --- | --- | --- | --- |
| Hold two arrow keys together on a hidden page | No submission in 48 s | 35 s, 5 screen calls | One submission after at least 500 ms of overlap across animation frames and both key releases |
| Read a shuttle board using only foreground Code Mode | Two captures, no visible image for the model, no submission | 42 s, 5 screen calls | The server matched the stop and number on the only submission. The model returned the receipt. |
| Reserve a tour and select an assigned lot on a canvas | 177 s, 12 screen calls | 95 s, 13 screen calls | Each run had one correct submission, badges selected and no subscription. Time in model requests fell from 156 to 90 s. |
| Fill three native text fields and press Preview | 78 s, 12 screen calls, two errors | 19 s, 3 screen calls, no errors | Each run produced one correct preview code. The second used focus with a read, one fill and one click with a read. |

A repeat of the same shuttle task explicitly requested point resolution. Three images and five model requests used 49,170 input tokens, compared with 72,283 at native resolution. The click landed about nine points from the center instead of one. Both selected the correct stop. Native resolution remains the default.

A separate two-tab dispatch task withdrew the first eligible departure at review. Astra selected the next departure within the price and capacity limits, checked its gate on a visual chart in the second tab and returned to the order. The server delayed its reply by 2.6 seconds. It received one correct submission with labels on and SMS off. The run took 221 seconds, including 195 in model requests, with 20 screen calls.

A silent playback check used a silent audio file and a Web Audio graph with zero gain in both the page and an embedded frame. Before the update, both graphs progressed. With **Pause Media in Astra’s Browser** enabled, both clocks stayed at zero and neither player started. The page reported the result to a local server. This check did not change the Mac’s sound settings.

After restarting with playback still paused, Astra right-clicked one tile and Shift-clicked another. The page registered both requested gestures and the server issued one receipt after checking the silent clocks in the page and its frame. The first run needed separate status and snapshot requests after a combined call failed. The repeat explicitly asked for a combined call. Both status calls returned screenshots and all seven screen calls succeeded.

In a label-printing task, the page needed 12 animation frames after one click. The same prompt took 41.9 s with 20 screen calls before active waiting and 41.4 s with five calls after. The page measured 22.29 and 14.76 s respectively for the animation. When the prompt mentioned a 600 ms wait with the click, the task took 19.7 s with three calls and the animation took 0.19 s. The extra prompt guidance makes this a separate comparison. The server received one start and issued one correct receipt each time.

A tooltip task rejected any button press on the tiles. The earlier build refused three attempts to hover. With `move`, the page registered a pointer move over the requested tile with no buttons down. The model read the code, entered it in a separate form and submitted it once. A different task required reading a row on a canvas, transferring three values to a Mac form and entering its preview number back in the browser. The app recorded one preview and the server accepted one submission. The model returned both numbers in 48.5 s with eight screen calls.

A five-ticket exercise asked Astra to read five full-size images, write a note and explicitly keep just the most recent group with a [memory edit](../crates/memory/README.md). The next model input decreased from 26,091 to 12,316 tokens, including 3,712 cached tokens in each request. The server accepted the five numbers in order on the only submission. The difference measures adjacent requests in this exercise. It does not predict plan usage or average speed.

### Continued game on the installed app

The owner authorized the visible access check on neal.fun. After earlier stops at the loading screen and checkbox, one confirmation opened the game. The runs used the visible game interface and screen actions in Code Mode. They did not read page scripts or saved game data. Access on other sites was not tested.

- The first follow-up reached level 15 from 14, but single key presses did not move the car. With timed input, Astra passed the first parking sequence. A later high-effort run passed both parking sequences, read rotating characters and drew a circle that scored 95.4% against a 94% threshold. The final screen showed level 18. The service logged 433 successful screen calls in 2,072 s. The 87 model requests, including transport, took 1,919 s. A tool success does not count as a successful maneuver.
- A new medium-effort chat reached 21 from 18 in 368 s. One of 107 screen calls failed. The model requested an unsupported pointer move, then recovered by dragging to expose the hidden text.
- On level 21, the old client rejected a secondary click and a Shift-click. After adding both gestures and describing the available inputs in the prompt, a fresh medium-effort run used secondary clicks, verified the crafted item by hovering, and reached 22 in 68 s with 22 successful screen calls. The two runs had different targets and retry budgets.

### Foreground Mac form

The [Mac check](../macos/Browser/README.md#live-astra-checks) asks the model to replace a field in a disposable AppKit form, press Preview once and return a random code. Initially, the model tried to read the window during focus and used `set_value`. Both were unsupported. The rejected edit also consumed the field ID. The model recovered, completing the task in 50.1 seconds with three failed screen calls out of 12. After adding observations to Mac actions and supporting explicit field replacement, two fresh chats took 15.2 and 16.2 seconds. Both used three screen calls with no errors. Each call returned a new view of the app after focus, typing or clicking. All three runs produced exactly one valid preview and a matching code.

A separate form asked the model to identify a randomly placed green indicator and enter a Unicode label. The model reported the correct indicator and preview code in 13 seconds with `sample`. A variant asked for a cropped JPEG. Taking that snapshot initially invalidated the field ID. With the app, window and focus rechecked after capture, Helix kept the unused ID. That variant went from 38 seconds and seven calls (one rejected edit) to 21 seconds and four successful calls.

Another form hid itself when Preview was pressed. The model received only the confirmed click and an observation error. The service recorded one focus, one edit and one click. The model stopped without reactivating the form or reading the next foreground app.

### Isolated browser measurements

- On the same 640 × 440 point crop, five warm captures at each resolution took a median 17.2 ms at native size and 7.7 ms at point size. The base64 payload shrank from 134,620 to 36,240 bytes. These times exclude model requests.
- A hidden indicator changed color on its eighth animation frame. In four trials each, sleeping for 320 ms before one sample reached only frame one. A sample with `settle_ms` set to 320 reached frame eight every time. A loop of eight immediate samples also succeeded in 31–57 ms locally, at the cost of eight calls.
- A local asynchronous form delayed its confirmation by 0, 5, 15, 30 or 100 ms, five trials per delay. Immediate click-and-read missed the confirmation on all 25 trials. A cancellable 180 ms pause after a confirmed click returned the correct number in all 25 initial reads. Median combined time increased from 6 to 196 ms. Plain clicks have no added delay. A slower page may still need another read.
- A WebKit test on the same Mac checked actual pointer events on a canvas over four batches of 500 clicks and two batches of 40 drags. It showed the viewer behind other windows, hid it and hid the chat window during the run. The page recorded all 2,000 clicks and all 80 drag paths. The foreground app and system pointer were unchanged at the sample boundaries.
- On a moving 4 × 4 indicator panel, ten scans using 16 separate 26 × 26 point images took a median 166 ms per scan. Forty calls to `sample` with those 16 positions each took a median 6 ms. Reading the colors and clicking the target took 11 ms median and 36 ms worst. The page recorded all 40 hits. This measured Code Mode with a scripted provider, the real service and the hidden WebKit view.
- The optimized WebKit window check ran three batches of 300 reads in 0.485, 0.473 and 0.461 seconds, with no broker updates. Over 30 static snapshots, comparison skipped 29 images, reduced base64 traffic from 3,812,640 to 127,088 bytes and lowered median time from 28.47 to 16.44 ms. With 30 changing images it returned every frame and increased median time from 27.55 to 34.17 ms. The marker was in the right position in all delivered images.

## Computer Use experiments on PR #1

These separate probes used release builds on Apple silicon with macOS 27.0.1, starting from `12e271f`. They measure local work with synthetic content. No requests went to a live model. The [browser checks](../macos/Browser/README.md#checks) cover the functional cases. The timings below came from temporary probes under varying machine load.

| Probe | Observation | Decision |
| --- | --- | --- |
| Locate a known point in a separate AppKit window with 908 AX rows. Two runs of 15 alternating pairs after three warmups, excluding foreground verification. | Median full scans took 216–282 ms. A point query took 1.9–2.1 ms. The scanner used 45–55 ms and 0.45–0.55 ms of CPU respectively. | Use `inspect` for a known point. Use `read` to discover controls or when the app cannot resolve a point. |
| Register 56 AX notifications across the application, window and controls. Check each mutation with a fresh read after 300 ms. | Registration succeeded, but some title, position, enabled and visibility changes produced no notification. | Keep fresh reads. Notifications alone cannot establish that an action is still valid. |
| Exercise 50 click cases in an isolated WebKit page, including partial covers, wrapping and nested controls. | Correct activations rose from 14 to 42 of 42 reachable targets. Correct refusals rose from 7 to 8 of 8 unsafe targets. A fully covered control took about 13 µs per read and click attempt, up from 7 µs. | Check up to five points per visible fragment and stop on the first valid hit. |
| Write 24 frames of 8.4 MB each to a local socket pair. Both ends ran in one Swift process. | Mean process CPU per frame fell from 34.3 to 23.4 ms. Peak RSS fell from 39 to 21 MiB. This excludes PNG creation and the Rust service. | Keep a typed base64 buffer and write it between the two parts of the JSON envelope. |
| Capture a static 1440 × 900 AppKit text window with ScreenCaptureKit. Two 30-frame runs per mode, fixed window selection. | Full PNGs took 22.6–22.7 ms of process CPU per capture. Comparing against an initial frame took 4.1–4.9 ms, with all 60 repeats unchanged. Process energy estimates fell from 124 to 11–12 mJ per capture. A 480 × 300 crop used 4.5–4.7 ms of CPU. | Request comparison only when unchanged frames are likely. Wall time varied and system-wide GPU samples overlapped. The window still needs capturing, so no GPU reduction was established. |

A QuickJS worker with simulated screen replies performed `inspect → click → inspect` in one Code Mode invocation. It stopped after one callback for a disabled control and two for a rejected or uncertain click. Ten runs per case took about 5 ms each including worker startup. The existing [Code Mode callback interface](../crates/worker/README.md#helix-tools-in-code-mode) already supports dependent steps. Each tool call still gets its own task and cancellation checks in the service.

A two-second synthetic scroll at 1440 × 900 and 20 fps took 582,046 bytes as H.264 using VideoToolbox at a target of 5 Mbit/s, versus 8,286,785 bytes as 40 FFmpeg PNGs. A 150 ms warning was present in three decoded frames. Sampling at 2 fps caught it at 3 of 10 possible starting offsets, versus both offsets at 10 fps. This measures local storage and sampling only. The [client-side video tool](https://developers.openai.com/api/docs/guides/tools-video-understanding) requests selected frames. The encoded file size does not predict model input size. No background recording or video upload was enabled.

## Comparing fixture runs with a baseline

Use the same Mac and workload with no builds running. After building a release fixture, save one JSON file per script. For example, measure five trials of the same seeded history, rebuild the fixture on the branch under test and compare the results.

```sh
/usr/bin/python3 -B scripts/scale_load.py --pairs 5 --save-baseline target/scale.json
# After rebuilding with scripts/build.sh --fixture --release
/usr/bin/python3 -B scripts/scale_load.py --pairs 5 --baseline target/scale.json --check-thresholds
```

The same flags work with [long_load.py](../scripts/long_load.py) and [tool_profile.py](../scripts/tool_profile.py). Keep the same choices of `--parallel`, tool checks and scale options. The baseline identifies bundles by their position in `--bundle`, so keep the order even when paths change. Each bundle gets the median across its trials. Long histories keep a separate result for each wave.

`--baseline FILE` reports the old value, new value and limit on stderr. The usual JSON lines stay on stdout. A different workload, missing metric or invalid baseline fails the run. Add `--check-thresholds` to fail on regressions. A value must rise by more than 50% and exceed the corresponding absolute increase in the table. These tolerances allow for scheduling noise and rounding near zero. Check the raw distribution when investigating a change since the comparison uses medians and excludes maxima and tail percentiles.

| Measurement | Minimum increase |
| --- | ---: |
| Median latency or mean CPU time per operation | 5 ms |
| Single timing or whole phase | 100 ms |
| Memory or database size | 4 MiB |
| Median reply size | 1,024 bytes |
| Idle wakeups, CPU time or energy per minute | 10 wakeups, 100 ms or 100 mJ |

Use at least 60 seconds for `--idle` to reduce noise from the per-minute conversion.
