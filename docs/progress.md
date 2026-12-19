# Helix implementation log

19 December 2026 · Apple silicon · macOS 27.0.1 · Rust 1.98.0 · Swift 6.4 in Swift 5 language mode for the app.

The initial checkpoint was `c4a2703e4`. The first integrated path was project creation, a test response, a real command, then a UI restart with the same service and saved result. The [Rust service](../src/main.rs) owns the inbox, SQLite, recovery, approvals, calendar and execution. [Workspace crates](../crates/) implement providers, storage, tools, extensions and the updater. The [desktop launcher](../desktop/) links the [native macOS client](../macos/UI/README.md). The [GPUI trial](gpui.md) explains the accessibility finding and the additional Swift build step.

## Verified live

These checks exercised the named Mac or public network boundary. They did not use a personal account.

- [Build and launch](../desktop/README.md). A clean copy of 178 project inputs with a fresh target directory and cached Cargo sources built the optimized macOS app offline in 124.92 seconds. Rechecking that copy with no changes took 0.68 seconds. All eight arm64 binaries passed signature checks. Only system libraries are linked. The original icon resources match. Two normal launches in an isolated home opened a window and used the same service. A concurrent copy exited. The original build’s SQLite v3 database passed `quick_check`. The data directory was 0700 and the database was 0600. A graceful stop released the socket and the unprivileged observer. No login item was registered.
- The menu bar test found a visible status item using both 18 and 36 pixel template images. The real editor supported selection, marked text and a single Return submission. VoiceOver speech and a hardware IME were not exercised.
- [Mac and browser checks](../macos/Browser/README.md). An isolated WebKit login on loopback survived a process restart. A temporary form, with the test runner's existing permissions, accepted only the intended field change. Focus changes and manual handoff blocked input. ScreenCaptureKit rejected a protected form and returned a 200 × 60 crop from an ordinary test window. The window test exercised a popup and declined a file picker.
- [Public OpenAI discovery](https://auth.openai.com/.well-known/openid-configuration) and the published key set loaded. The models URL returned HTTP 401 without credentials. This establishes reachability only.
- The browser now occupies the right side of the main window. A temporary WebKit host preserved the selected tab across hiding and reopening. Input in the conversation left browser automation running. Clicking the controlled page or hiding it returned control to the user. A hidden interface could not start a navigation.
- On this macOS version, both a complete ad hoc app and one missing its login item could report `SMAppService.Status.notFound`. A read-only inspection of fresh test bundles distinguished a valid unconfirmed helper from an incomplete installation. No service was registered.

## Verified locally

| Path | Observed behavior and substituted boundaries |
| --- | --- |
| [Account and inference](../crates/provider/README.md) | A local HTTP issuer, loopback callback and in-memory credential vault exercised state, OIDC validation, single refresh, cancellation, catalog selection, partial usage, retries, a cited search and a two-request Persistent probe. Each request carries the actual catalog identifier and role. No paid API fallback. |
| [Chat](../macos/UI/README.md) | The isolated app rendered a scripted stream, grouped real commands, an error, a background result, two synthetic web queries and their source grids. A long thread retained pending questions and interactive objects while loading earlier events. The [Usage test](../macos/Settings/README.md) used visible, hidden and conflicting English and Russian labels in WebKit. Sample percentages are confined to the fixture. |
| [Standalone chats](../scripts/project_scope.py) | A temporary project containing its own `dist/Helix.app` ran a command. Its update files were rejected as attachments. An unlinked chat obtained a separate workspace only when granted. Link, unlink, pin, unpin, project deletion, section collapse and relaunch preserved the intended chat, history and draft. Previous project permissions were cleared. |
| [Activity](../macos/UI/README.md) | Two scripted agents returned separate results. A live background process became a completed record without process controls and kept its saved source. Switching chats excluded the other thread’s activity. The right browser panel used the same native window as the draft. |
| [Limit indicator](../macos/Settings/README.md) | A fixed clock verified day/hour, hour/minute and minute-only countdowns and invalidation at a recognized clock time. Fixture percentages and dates are synthetic. |
| [Screen Recording](../macos/Browser/README.md) | Injected preflight and ScreenCaptureKit results covered delayed access, a stale negative, refusal and revocation. Launch Services restarted only the test interface with its original socket, standalone chat and multilingual draft. No saved action was sent. |
| [Recovery](../scripts/recovery.py) | A stopped job produced one interruption. Task A kept its answer and file event across pause and restart. Only A consumed them. Scheduled task B ran separately. No calls occurred during the pause. Two child agents used independent directories. Code Mode edited and checked a file, and the bundled ripgrep found the saved value. |
| [Worker](../crates/worker/README.md), [extensions](../crates/extensions/README.md) | Real sandboxed commands, failed checks, cancellation, protected files, descriptors, a local skill and a read-only stdio MCP fixture exercised the process boundary. The service restored an interrupted spool with an incomplete status. |
| [Memory](../crates/memory/README.md) | The same 22,001-line input and 120 exchanges were used in three scripted trials. Every trial kept the user's restriction and reread the changed file as 11. Compact-only input lacked the multiplier. Archive search recovered 17 in two calls. A selected excerpt recovered it with no new retrieval. Both computed 187. This measures evidence availability. Astra's decisions were scripted. |
| [Interactive replies](../macos/Artifacts/README.md) | Chart, diagram, simulation and mockup state survived restart. Thirteen applicable HTML, PNG, SVG and CSV exports passed. Offline HTML used fixed templates with no external loads or real actions. |
| [Gmail](../crates/gmail/README.md) | Mock Gmail transport and real MIME handling covered reads, attachments, drafts, reply, forwarding, labels, archive and Trash. A missing send receipt remained uncertain after restart and blocked the same delivery in another chat. A synthetic Sent match reconciled it. No real delivery. |
| [Morning briefing](../macos/Planner/README.md) | Three missed dates became one run with the UI closed. The fixed clock measured 17 minutes of lateness. The bundled scenario recovered an Ask, two exact shell lines and four saved views. It used simulated ChatGPT, search, Gmail and power events. A separate test isolated a failed calendar history write from other due work. |
| [Wake](../macos/System/README.md) | Local XPC, caller identity rejection, event ownership and cancellation used a fake power queue. The background panel separates a running service, automatic startup at macOS login and wake. The ad hoc build reports **Off in this build** for wake. |
| [Update](../crates/updater/README.md) | Temporary copies of the optimized fixture installed a signed archive, restarted, restored a Russian/Japanese draft and cleared new-task grants. The busy case finished its command exactly once. In a separate [upgrade check](../crates/updater/README.md#isolated-verification) from `b44e53fb4` to schema v4, the idle app acknowledged the new window in 614 ms. The draft was checked at 1.15 seconds. Tampering and downgrade were rejected. A broken UI rolled back to the prior project. Closing the replacement before its first window acknowledgment also rolled back a test schema upgrade. |
| [Load](load.md) | Real app processes with a scripted provider ran 1, 5 and 20 tasks. The test measured CPU, process-tree memory, pressure and frame latency. No tracked processes survived shutdown. |

## Reproduce

The workspace check passed 74 Rust tests, formatting and Clippy with warnings treated as errors. The scripted runs used the optimized test bundle. An unchanged local production build took 0.60–0.76 seconds on this machine with warm caches.

Run from the repository root. The fixture commands create private temporary profiles. Only the normal app is for personal use.

```sh
cargo fmt --all -- --check
cargo clippy --release --locked --workspace --all-targets --all-features -j 4 -- -D warnings
cargo test --release --locked --workspace --all-features -j 4
cargo run --locked -p helix-memory --example memory_experiment
macos/Settings/test.sh
macos/System/test.sh
macos/Planner/Tests/verify.sh
macos/Artifacts/Tests/verify.sh
node macos/Browser/Tests/extension.mjs
/usr/bin/python3 -B macos/Browser/Tests/check.py
/usr/bin/python3 -B macos/Browser/Tests/check.py --access
/usr/bin/python3 -B macos/Browser/Tests/check.py --window

scripts/build.sh --fixture --release
/usr/bin/python3 -B macos/UI/check.py
/usr/bin/python3 -B scripts/project_scope.py
/usr/bin/python3 -B macos/Planner/Tests/briefing.py
/usr/bin/python3 -B scripts/recovery.py
/usr/bin/python3 -B scripts/load.py
scripts/build.sh --fixture --release --update
/usr/bin/python3 -B scripts/update_smoke.py
/usr/bin/python3 -B scripts/update_smoke.py --busy
/usr/bin/python3 -B crates/updater/tests/rollback.py
```

## Blocked

- **Personal accounts.** Review the selected profile in **Settings → ChatGPT** before running the optional capability checks. A connected profile does not require a fresh sign-in for these checks. These use plan allowance. Live Keychain persistence, model access, generated answers, search, Persistent, actual cache efficiency, plan percentages and Google OAuth were outside the isolated test session. Usage requires a separate web sign-in. Helix cannot verify its identity against the selected profile. No personal mailbox, Chrome tab, usage limit or user session was tested.
- **System and distribution.** The installed app's own Accessibility and Screen Recording grants, real personal Chrome attachment, login registration and a physical wake need owner action. Privileged wake needs Developer ID, notarization and administrator approval. No authorizations, installation, physical wake, signing identity, hosted update feed, publication or deployment were performed. Older macOS versions and Intel remain untested.
- **Long-term comparison.** No multi-day live run, native compaction benchmark, actual plan-cost comparison or quality comparison with Codex was possible with the local adapters.

## Not implemented

- Automatic merging of child workspaces, arbitrary model-supplied executable visualizations, remote MCP transports and personal-tab integration outside stable Google Chrome. The supported alternatives are [isolated child files](../macos/UI/README.md), bounded native artifact types, local read-only stdio and an independent WebKit profile.
- Migration of unrelated applications' profiles or credentials. Helix uses a new data directory. No external publishing service is included. Local updates work from the sibling Updates folder. An existing HTTPS source can be configured at build time.

## Operational choices

Keep a private backup of the data directory and local update key before moving or deleting the checkout. Back up external projects separately. Ordinary quits discard unsent drafts. Updates and a Screen Recording restart use a one-time private checkpoint. Schema v4 makes the project optional and stores pins. The previous build requires a matching pre-update database backup for a manual rollback after a successful migration. Deleting history leaves workspace files on disk. [Manual rollback and removal](../desktop/README.md) explain recovery after a schema change.

Local continuation and no tool access are the initial defaults. The main run has 2,048 decisions and a child defaults to 24. Additional children spend the same plan allowance. A new schedule defaults to once tomorrow at 09:00 in the local zone, without wake. Jiff follows the system zone database after a detected one-hour discrepancy in Vancouver. Gmail changes require exact confirmation, even when requested in prose. A web topic is kept separate from private mail and files. Workspace commands use macOS sandbox-exec, a deprecated interface. If unavailable, they fail closed. The component guides above detail the limits and data costs of these choices.
