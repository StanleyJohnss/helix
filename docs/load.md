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

## Measured on 20 December 2026

Three runs on arm64 macOS 27.0.1 with 12 logical cores used the optimized test bundle with shared workspaces, question and completion indicators and the updated sidebar. No update was pending. All nine trials recorded normal memory pressure (1), zero active builds, zero live models and zero surviving observed processes. The table reports the median of each measurement across the three trials at each concurrency level.

| Tasks | Elapsed (s) | CPU (s) | CPU (% of one core) | Peak footprint (MiB) | Peak RSS (MiB) | Peak processes | Frame median (ms) | Frame p95 (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.685 | 0.190 | 28.2 | 49.0 | 139.1 | 5 | 8.09 | 36.68 |
| 5 | 0.828 | 0.386 | 44.5 | 68.4 | 164.9 | 17 | 17.07 | 46.93 |
| 20 | 2.071 | 1.028 | 49.6 | 86.8 | 187.9 | 26 | 15.07 | 46.12 |

Each trial sampled 7–21 frames. At 20 tasks the per-trial p95 ranged from 44.36 to 52.27 ms. Before indexing questions per thread and skipping unchanged sidebar rows, three runs of the same workload measured 19.18 ms median and 54.64 ms p95 at 20 tasks. These short tests measure a full refresh including IPC. They cannot establish sustained frame rate or input latency during long conversations, network access or browsing.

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
