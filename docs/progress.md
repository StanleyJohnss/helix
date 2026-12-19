# Helix implementation log

20 December 2026 · Apple silicon · macOS 27.0.1 · Rust 1.98.0 · Swift 6.4 in Swift 5 language mode for the app.

The initial checkpoint was `c4a2703e4`. The first integrated path was project creation, a test response, a real command, then a UI restart with the same service and saved result. The [Rust service](../src/main.rs) owns the inbox, SQLite, recovery, approvals, calendar and execution. [Workspace crates](../crates/) implement providers, storage, tools, extensions and the updater. The [desktop launcher](../desktop/) links the [native macOS client](../macos/UI/README.md). The [GPUI trial](gpui.md) explains the accessibility finding and the additional Swift build step.

## Verified live

These checks exercised the named Mac or public network boundary. They did not use a personal account.

- [Build and launch](../desktop/README.md). A fresh offline release build with cached Cargo sources took 117.8 s. The regular app in a temporary empty home presented setup once, refused a duplicate window process and reconnected to a single surviving service. The new v5 database passed `quick_check` with zero threads and zero requests. The data directory was 0700 and database 0600. No login item was registered.
- [Local installation](../scripts/install.sh). The stopped app moved to `~/Applications/Helix.app`. Spotlight and Launch Services each returned that single production path. A warm, unchanged build found the installed app in 0.63 s, preserved its inode and left no `dist/Helix.app`. The test bundle has a separate name and lives under `dist/.fixture.noindex`. In a temporary home, installation refused untrusted paths and keys, the service discovered a prepared update in the hidden channel, and undo left user data intact.
- The menu bar test found a visible status item using both 18 and 36 pixel template images. The real editor supported selection, marked text and a single Return submission. VoiceOver speech and a hardware IME were not exercised.
- [Mac and browser checks](../macos/Browser/README.md). An isolated WebKit login on loopback survived a process restart. A temporary form, with the test runner's existing permissions, accepted only the intended field change. Focus changes and manual handoff blocked input. ScreenCaptureKit rejected a protected form and returned a 200 × 60 crop from an ordinary test window. The window test exercised a popup and declined a file picker.
- [Public OpenAI discovery](https://auth.openai.com/.well-known/openid-configuration) and the published key set loaded. The models URL returned HTTP 401 without credentials. This establishes reachability only.
- The browser now occupies the right side of the main window. A temporary WebKit host preserved the selected tab across hiding and reopening. Input in the conversation left browser automation running. Clicking the controlled page or hiding it returned control to the user. A hidden interface could not start a navigation.
- On this macOS version, both a complete ad hoc app and one missing its login item could report `SMAppService.Status.notFound`. A read-only inspection of fresh test bundles distinguished a valid unconfirmed helper from an incomplete installation. No service was registered.

## Verified locally

| Path | Observed behavior and substituted boundaries |
| --- | --- |
| [Account and inference](../crates/provider/README.md) | A local HTTP issuer, callback and in-memory credential vault exercised state, OIDC validation, refresh, cancellation, catalog choice, usage, retries, a cited search and native deadline continuity. Requests carry the actual catalog ID and role. An unavailable effort fails before committing a new chat. The adapter never switches to a paid API. |
| [Chat](../macos/UI/README.md) | The isolated app rendered a scripted stream, grouped real commands, an error, a background result, two synthetic web queries and their source grids. A long thread retained questions, interactive objects and the leading visible event while loading another page. Native Markdown checks covered Cyrillic headings, tables, citations, nested lists, code, links and incomplete streams. Changing the font and size kept the active editor and multilingual draft. |
| [Standalone chats](../scripts/project_scope.py) | A test project containing its own app ran a command and protected update files. A new draft stayed out of SQLite and the sidebar until the first accepted send. Rejected sends rolled back. A simulated title request was charged once to the original conversation, and manual names and deletions survived late results. Project moves reset permissions. |
| [Activity](../macos/UI/README.md) | An agent inherited its task’s effort, received a private copy of the sample and returned its own result. The transcript stayed open beside the browser. Opening the panel retained editor focus and moving to a new draft cleared the old agent. A live command kept its output and lost its process controls on completion. Tests covered foreign cursors and transcript isolation. |
| [Limit indicator](../macos/Settings/README.md) | Synthetic response headers and events exercised session isolation, reset times, expiry and invalid values. The in-app countdown passed day/hour, hour/minute and minute-only boundaries. Opening the native panel causes no request. |
| [Screen Recording](../macos/Browser/README.md) | Injected preflight and ScreenCaptureKit results covered delayed access, a stale negative, refusal and revocation. Launch Services restarted only the test interface with its original socket, standalone chat and multilingual draft. No saved action was sent. |
| [Recovery](../scripts/recovery.py) | A stopped job produced one interruption. Task A kept its answer and file event across pause and restart. Only A consumed them. Scheduled task B ran separately. No calls occurred during the pause. Two child agents used independent directories. Code Mode edited and checked a file, and the bundled ripgrep found the saved value. |
| [Worker](../crates/worker/README.md), [extensions](../crates/extensions/README.md) | Real sandboxed commands, cancellation, private files, descriptors, a skill and local read-only MCP exercised worker boundaries. Bash and Code Mode shared run-scoped scratch. A fixed clock verified monthly collection, retention of active work, identity checks, symlinks and open leases. |
| [Memory](../crates/memory/README.md) | The same 22,001-line input and 120 exchanges were used in three scripted trials. Every trial kept the user's restriction and reread the changed file as 11. Compact-only input lacked the multiplier. Archive search recovered 17 in two calls. A selected excerpt recovered it with no new retrieval. Both computed 187. This measures evidence availability. Astra's decisions were scripted. |
| [Interactive replies](../macos/Artifacts/README.md) | Chart, diagram, simulation and mockup state survived restart. Thirteen applicable HTML, PNG, SVG and CSV exports passed. Offline HTML used fixed templates with no external loads or real actions. |
| [Gmail](../crates/gmail/README.md) | Mock Gmail transport and real MIME handling covered reads, attachments, drafts, reply, forwarding, labels, archive and Trash. A missing send receipt remained uncertain after restart and blocked the same delivery in another chat. A synthetic Sent match reconciled it. No real delivery. |
| [Morning briefing](../macos/Planner/README.md) | Three missed dates became one run with the UI closed. The fixed clock measured 17 minutes of lateness. The bundled scenario recovered an Ask, two exact shell lines and four saved views. It used simulated ChatGPT, search, Gmail and power events. A separate test isolated a failed calendar history write from other due work. |
| [Wake](../macos/System/README.md) | Local XPC, caller identity rejection, event ownership and cancellation used a fake power queue. The background panel separates a running service, automatic startup at macOS login and wake. The ad hoc build reports **Off in this build** for wake. |
| [Update](../crates/updater/README.md) | Starting from the v4 fixture at `995cddc5f`, a signed upgrade to v5 restored the editor and cleared grants. The idle run acknowledged the window in 645 ms, the busy run in 794 ms. In a second test starting from a draft that had no chat row, the idle and busy runs acknowledged the update in 713 and 908 ms. The draft and Persistent selection survived and the command finished once. A changed archive and a downgrade failed verification. A broken UI restored the original signed bundle and project. |
| [Load](load.md) | Real app processes with a scripted provider ran 1, 5 and 20 tasks. The test measured CPU, process-tree memory, pressure and frame latency. No tracked processes survived shutdown. |

## Reproduce

The workspace check passed 94 Rust tests, formatting and Clippy with warnings treated as errors. The scripted runs used optimized test bundles.

Run from the repository root. The fixture commands create private temporary profiles. Only the normal app is for personal use.

```sh
cargo fmt --all -- --check
cargo clippy --release --locked --workspace --all-targets --all-features -j 4 -- -D warnings
cargo test --release --locked --workspace --all-features -j 4
cargo run --release --locked -p helix-memory --example memory_experiment
macos/UI/Tests/check-markdown.sh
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
/usr/bin/python3 -B scripts/update_smoke.py --draft
/usr/bin/python3 -B scripts/update_smoke.py --draft --busy
/usr/bin/python3 -B crates/updater/tests/rollback.py
# Use previously compiled non-fixture release binaries with a temporary home.
/usr/bin/python3 -B scripts/test_install.py
```

## Blocked

- **Personal accounts.** The isolated checks did not use personal credentials, a mailbox, Chrome tabs or plan allowance. Real access to Astra, search, native Persistent, Keychain renewal, Gmail and plan percentages remains unverified. Percentages depend on optional provider metadata. Unknown balances are never inferred from token usage.
- **System and distribution.** No system permission changes, service registration, physical wake, Developer ID signing, publication or hosted deployment were performed. The user’s Accessibility and Screen Recording status after installation was not tested. Privileged wake requires Developer ID, notarization and administrator approval. Intel and older macOS versions remain untested.
- **Long-term comparison.** No multi-day live run, native compaction benchmark, actual plan-cost comparison or quality comparison with Codex was possible with the local adapters.

## Not implemented

- Automatic merging of child workspaces, arbitrary model-supplied executable visualizations, remote MCP transports and personal-tab integration outside stable Google Chrome. The supported alternatives are [isolated child files](../macos/UI/README.md), bounded native artifact types, local read-only stdio and an independent WebKit profile.
- Migration of other applications’ profiles or credentials. Helix has its own data directory. No external publishing service is included. The [local channel](../crates/updater/README.md) is colocated with the app. An existing HTTPS source can be selected for a separate distribution at build time.

## Operational choices

Keep a private backup of the data directory and local update key before moving or deleting the checkout. Back up external projects separately. Ordinary quits discard unsent drafts. Updates and a Screen Recording restart use a one-time private checkpoint. Schema v5 records the selected effort and observable stream phase. A manual downgrade after a successful migration requires a matching pre-update backup. Deleting history leaves workspace files on disk. [Manual rollback and removal](../desktop/README.md) explain recovery after a schema change.

Local continuation and no tool access are the initial defaults. The main run has 2,048 decisions and a child defaults to 24. Additional children spend the same plan allowance. A new schedule defaults to once tomorrow at 09:00 in the local zone, without wake. Jiff follows the system zone database after a detected one-hour discrepancy in Vancouver. Gmail changes require exact confirmation, even when requested in prose. A web topic is kept separate from private mail and files. Workspace commands use macOS sandbox-exec, a deprecated interface. If unavailable, they fail closed. The component guides above detail the limits and data costs of these choices.
