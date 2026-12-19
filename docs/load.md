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

## Measured on 19 December 2026

Three runs of the command above used the optimized fixture with the updated sidebar, activity lists and native window on arm64 macOS 27.0.1, 12 logical cores. No update was pending. All nine trials recorded normal memory pressure (1), zero active builds, zero live models and zero surviving observed processes. This table reports the median of each measurement across the three trials at each concurrency level.

| Tasks | Elapsed (s) | CPU (s) | CPU (% of one core) | Peak footprint (MiB) | Peak RSS (MiB) | Peak processes | Frame median (ms) | Frame p95 (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.688 | 0.166 | 24.5 | 45.4 | 131.8 | 5 | 11.21 | 28.24 |
| 5 | 0.877 | 0.451 | 50.2 | 65.0 | 158.0 | 17 | 18.51 | 43.68 |
| 20 | 2.123 | 1.318 | 62.1 | 79.8 | 177.6 | 26 | 17.67 | 50.47 |

Only 7–21 frames were sampled per trial. At 20 tasks the per-trial p95 ranged from 49.78 to 57.37 ms. Treat these short runs as a check for regressions and leaked processes. Sustained use with a large real conversation, network requests, browser pages or large attachments can have different costs.
