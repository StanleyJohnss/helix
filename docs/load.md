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
