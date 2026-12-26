# Helix implementation log

Helix 0.3.3 is the current version of the [Rust service](../Cargo.toml) and the [Mac app](../macos/Info.plist). The checks below refer to the builds named in each entry.

20 December 2026 · Apple silicon · macOS 27.0.1 · Rust 1.98.0 · Swift 6.4 in Swift 5 language mode for the app.

The initial checkpoint was [`6085e890f`](https://github.com/StanleyJohnss/helix/commit/6085e890f6741cf113912069df3f8f967558e61b). The first integrated path was project creation, a test response, a real command, then a UI restart with the same service and saved result. The [Rust service](../src/main.rs) owns the inbox, SQLite, recovery, questions, calendar and execution. [Workspace crates](../crates/) implement providers, storage, tools, extensions and the updater. The [desktop launcher](../desktop/) links the [native macOS client](../macos/UI/README.md). The [GPUI trial](gpui.md) explains the accessibility finding and the additional Swift build step.

## Tool selection, 27 December 2026

[Live tool comparison](token-audit.md#live-tool-selection-27-december-2026) with GPT-6.3 Astra on a ChatGPT plan. The installed app completed both local browser tasks at high effort. The canvas task needed a second drag call. The service now accepts the first call’s two endpoints. A Rust regression test checks the request reaching the broker. A separate WebKit window check exercised real path gestures.

## Mid-turn steering, 26 December 2026

The [provider tests](../crates/provider/src/tests/steering.rs) use a private Unix socket to simulate Responses WebSocket and HTTP SSE. They cover automatic continuation, client tool input, failed and withdrawn offers, reconnects, plan refusals and the Persistent HTTP path. Service tests use a real SQLite inbox and a fixture model. They check the order of messages and tool results, a send racing completion, recovery, and a Code Mode script that receives a message during a nested tool call.

The separate evaluation registration could not authorize Keychain access without interaction (OSStatus `-25293`). The fixed-effort `gpt-6.3-astra` check stopped before inference. Persistent uses the same registration and was not dispatched. There is no live result for WebSocket admission, `response.steer`, HTTP fallback or cache share from this check. See [transport behavior](openai.md#mid-turn-steering).

## Helix 0.2.0, 25 December 2026

[The integration report](https://github.com/StanleyJohnss/helix/pull/81) covers the 65 pull requests since 0.1.0. The [versioned build](https://github.com/StanleyJohnss/helix/commit/7a7554cbd71e42f67708cc20a875f4d20de9c077) was checked separately on Apple silicon with macOS 27.3.1, Xcode 27.1 and Rust 1.98.0.

- Rust formatting passed. The release workspace suite passed 853 tests, with five ignored. Two filtered child runs also passed and are excluded from that count.
- A clean `scripts/build.sh --fixture --release` passed ad hoc signature and interface checks. The bundle included the GPL and third-party notices. The staged fixture update had a higher build number and reported 0.2.0 in both the manifest and the archived app.
- [The 3D viewer check](../macos/Workspace/Tests/check-solid.sh) ran with the fixture service and five example models. The [sheet example](../crates/cad/examples/sheet.rs) reproduced the [gearbox illustration](images/gearbox.png) byte for byte. The [print check](../crates/cad/examples/check.rs) flagged the underside of the crank arm.

These release checks used isolated data. They did not exercise a personal installation, live accounts, a hardware wake, Intel or macOS 14.4.

## Navigation and scheduling update, 24 December 2026

On Apple silicon, the [navigation and scheduling changes](https://github.com/StanleyJohnss/helix/commit/76c33f11aa9795960c648280597e112223962e74) passed formatting, 426 Rust tests, the planner check and 14 scripted UI scenarios. The UI ran against a clean release fixture with a simulated provider. The planner check exercised schedule identity and Persistent eligibility.

On the same Mac, the installed app updated from the old Now page through **Update & Restart**. The replacement app and service launched, the bundle passed signature and interface checks, and SQLite returned `ok` from `PRAGMA quick_check`. This used the local signing channel. Public distribution and notarization remain unverified.

## Personal Mac access model

The owner’s Mac supplies the working environment and network. Bash, Code Mode, MCP and subagents share the project. Tools are available by default across edits and restarts. Downloads are ordinary background commands. Search terms come from Astra. Web navigation and macOS input use the browser’s and OS’s own permissions. Working text passes through unchanged. Helix keeps OAuth secrets in its own Keychain entries and out of logs at the source. The records below distinguish historical checks from the verification of this change.

## Verified live

These checks exercised the named Mac or public network boundary. Plan requests used the owner’s selected Helix registration.

### Browser and Mac controls, 26 December 2026

A signed local update preserved the ChatGPT sign-in, development signer and update channel on macOS 27.3.1. GPT-6.3 Astra used the built-in browser in a separate Space for a form, a canvas drag, changing visual targets and Cloudflare’s interactive test widget. Each task produced one submission and a matching receipt while its page was hidden. Switching to the browser window during a game and returning to chat did not interrupt input. The model reached level 14 of [I'm Not a Robot](https://neal.fun/not-a-robot/) over multiple runs. The widget used a [Cloudflare test key](https://developers.cloudflare.com/turnstile/troubleshooting/testing/). The game opened directly in that earlier series.

On the same unlocked Mac, the model edited a disposable AppKit form and reported its preview code. A variant hid the app after a click. The service recorded the click once and returned an observation error without reading the app that took focus. The personal Chrome profile was not attached. The extension had separate isolated tests. See the [measurements](load.md#browser-and-mac-controls-26-december-2026) and [live checks](../macos/Browser/README.md#live-astra-checks).

[Follow-up runs](load.md#follow-up-runs-on-the-installed-app) used the installed app with the same model and plan. Astra read an image returned from Code Mode, held two keys together, filled three native fields and completed a two-tab order after availability changed. The receiving fixtures checked each submission and receipt. A separate playback fixture confirmed that pausing task media stopped both the page and its embedded player.

In a [later series](load.md#continued-game-on-the-installed-app), the game showed a live access check. With permission, Astra used its visible confirmation control and the site opened. This one observation cannot establish access on other sites. Across several chats Astra progressed from level 14 to level 22, including both parking stages and a task that used secondary clicks. In separate local exercises it read a tooltip without pressing the tile, transferred a record between the browser and a Mac form, and kept a note while omitting four old screenshots from the next request.

### Working memory, 26 December 2026

The [live comparison](context-benchmark.md#live-measurements-on-26-december-2026) used an isolated ChatGPT plan sign-in. Both service builds passed four attempts each. Two controlled note sizes gave 32 correct readings with no provider cache reads. An indexed rejection of a working note was tested with a local HTTP fixture. No live request triggered recovery.

### Tool guidance, 22 December 2026

Six independent Astra requests used low effort, synthetic user messages and the Helix plan adapter. The two comparisons used identical prompts on `189c98f` and the revised [instructions](../src/inference.rs) and [tool definitions](../src/tools.rs). The client inspected local calls without dispatching them. Counts cover each entire request, including the user message. Cached tokens are included in input.

| Task | Input before | Input after | Cached in each | First calls |
|---|---:|---:|---:|---|
| Open example.org in Helix, identify the foreground Mac app and check for a shared Chrome tab | 6,148 | 5,470 | 3,840 | All three old calls used `op`. All three new calls supplied `surface` and `action` for browser/open, mac/status and personal/status. |
| Protected Mode, run offline Cargo tests in background Bash and get the directory name in Code Mode | 1,500 | 818 | 0 | Both versions requested background Bash and a separate script using `bash` and `return`. |

The two remaining requests used the new descriptions. Astra chose `{"for":"timer","seconds":90}` for a pause independent of job completions and `{"for":"job:build-42"}` for a specific job. No call needed a preliminary help request. These are individual observations. They do not establish a general cost or success rate.

### Earlier checks

- [ChatGPT plan](openai.md). Two authorized Astra requests with high effort, automatic summaries, native web search and a local function each returned a search, a cited reply and cache metadata. Neither carried public summary parts, summary deltas or plan percentages. Both final output arrays were empty. On the second request the adapter reconstructed both completed items from the stream. The installed service resumed after each check. Other catalog choices and native Persistent were exercised with fixtures.
- [Build and launch](../desktop/README.md). The Rust release build in a clean directory with locally cached sources took 116 s. The resulting app passed signature and interface checks. In an earlier v5 check, the regular app in a temporary empty home presented setup once, refused a duplicate window process and reconnected to a single surviving service. The new v5 database passed `quick_check` with zero threads and zero requests. The data directory was 0700 and database 0600. No login item was registered.
- [Local installation](../scripts/install.sh). The stopped app moved to `~/Applications/Helix.app`. Spotlight and Launch Services each returned that single production path. A warm, unchanged build found the installed app in 0.63 s, preserved its inode and left no `dist/Helix.app`. The test bundle has a separate name and lives under `dist/.fixture.noindex`. In a temporary home, installation refused untrusted paths and keys, the service discovered a prepared update in the hidden channel, and undo left user data intact.
- The menu bar test found a visible status item using both 18 and 36 pixel template images. The real editor supported selection, marked text and a single Return submission. VoiceOver speech and a hardware IME were not exercised.
- [Mac and browser checks](../macos/Browser/README.md). An isolated WebKit profile retained a loopback login across restarts. Two local sites exercised cross-origin links, redirects, a screenshot with an iframe and Unicode input in a contenteditable region. A disposable AppKit window received a targeted CGEvent click, ⌘A and Unicode input. ScreenCaptureKit returned a 200 × 60 crop from a window with more than 340 Accessibility controls. The runner used existing macOS permissions. A later WebKit pass checked lock reporting and manual handoff separately with the desktop locked.
- [Public OpenAI discovery](https://auth.openai.com/.well-known/openid-configuration) and the published key set loaded. The models URL returned HTTP 401 without credentials. This establishes reachability only.
- A local WebKit host exercised parent and child tabs. Closing or hiding a surface suspends unavailable input without persisting a pause. The user can explicitly take over. The Chrome extension ran against a simulated tab and a test native peer. A personal Chrome profile was not opened.
- The optimized test app ran a real Bash job that fetched 577 bytes from `https://example.com/?check=1`, checked the content and returned one completion event to the simulated agent. With 4,140 extra descriptors open in the test process the worker launched and closed the inherited control socket. The download process exercised Git, a hidden file, both link types, an exported variable and a custom executable path with whitespace.
- On this macOS version, both a complete ad hoc app and one missing its login item could report `SMAppService.Status.notFound`. A read-only inspection of fresh test bundles distinguished a valid unconfirmed helper from an incomplete installation. No service was registered.

## Regression checks on the review build

- The previous v5 fixture and the v6 service opened the same temporary database in sequence. All 32 events and seven memory blocks kept their IDs and contents. SQLite integrity and foreign key checks passed. A pending question accepted an answer and the task produced all four native views. The installed database was untouched.
- The window, Ask with Stop still accessible, model picker, fixed effort, Persistent, context ring, settings and memory revisions were checked in both appearances. Isolated events exercised Thinking, Working, search, public summary text and cancellation. The service kept owner guidance across restarts and out of shared archive records and receipts.
- Local WebKit handled native key events, asynchronous JavaScript and handoff. A disposable Mac window accepted focus by bundle identifier, coordinate scrolling and a real crop using existing permissions.
- A project chat found stored conversation text and research from another chat. A subagent could retrieve parent evidence. Tests covered literal and regex queries, cancellation, previous workspace isolation, restoration and missing cache metrics. A live fixture exposed 36 revisions on two pages.
- Code Mode called service tools, including nested commands and an isolated mail transport. An uncertain send stayed blocked after restart. A background script observed its event while preserving the foreground wait. Per-run MCP sessions preserved state across calls and ended on cancellation.
- With 24 file watchers and eight Bash jobs running in a single chat, the extension catalog and help topics remained available. Foreground Code Mode created the file they needed. All 32 jobs completed. The separate 1, 5 and 20 task runs left no worker processes after cancellation.
- While one real Bash command produced 128 MiB on the test profile, the longest observed local snapshot took 536 ms with the old archive writer. With the copy, digest and file sync outside the database lock, three runs peaked at 1.2, 6.5 and 8.7 ms. These are wall-clock samples on this Mac. A separate archive search covered 480 synthetic files while the writer remained available.
- The desktop fixture exercised Wake, a queued image from a private pasteboard, ⌘F with a hidden sidebar, ⌘1 from both secondary pages, ⌘W in a focused WebKit tab and ⌘. on a waiting task. The WebKit runner exercised links and masked password fields. Mail and phone handlers were substituted. Screen Recording without Accessibility used simulated window state.
- Temporary databases covered a scheduled parent reading descendant images and stderr, cancellation of a failed agent’s jobs and descendants, account reset deadlines, and clipboard uploads across queue intake and withdrawal. Mock transports supplied Gmail batch responses, OpenAI admission failures and early 401s.

## Verified locally

| Path | Observed behavior and substituted boundaries |
| --- | --- |
| [Account and inference](../crates/provider/README.md) | A local HTTP issuer, callback and in-memory credential vault exercised state, OIDC validation, refresh, cancellation, catalog choice, usage, retries, a cited search and native deadline continuity. Requests carry the actual catalog ID and role. An unavailable effort fails before committing a new chat. The adapter never switches to a paid API. |
| [Chat](../macos/UI/README.md) | The isolated app rendered a scripted stream, grouped real commands, an error, a background result, two synthetic web queries and their source grids. The model button and picker kept their dimensions across all effort levels, including Persistent. Command-B toggled the sidebar with an active draft. In a hidden window, button clicks skipped a question, restored the draft after restart, changed the choice and submitted a mixed response once. A long thread retained questions, interactive objects and the leading visible event while loading another page. Native Markdown checks covered Cyrillic headings, tables, citations, nested lists, code, links and incomplete streams. Changing the font and size kept the active editor and multilingual draft. |
| [Standalone chats](../scripts/project_scope.py) | A project containing the test app ran a command. The attachment reader refused the app’s update files. A new draft stayed out of SQLite and the sidebar until the first accepted send. Rejected sends rolled back. A simulated title request was charged once to the original conversation, and manual names and deletions survived late results. Project moves retained the draft and workspace files. |
| [Activity](../macos/UI/README.md) | An agent inherited its task’s effort, read the shared project sample and returned its own result. The transcript stayed open beside the browser. Opening the panel retained editor focus and moving to a new draft cleared the old agent. A live command kept its output and lost its process controls on completion. Tests covered foreign cursors and transcript isolation. |
| [Limit indicator](../macos/Settings/README.md) | Synthetic response headers and events exercised session isolation, reset times, expiry and invalid values. The in-app countdown passed day/hour, hour/minute and minute-only boundaries. Opening the native panel causes no request. |
| [Screen Recording](../macos/Browser/README.md) | Injected preflight and ScreenCaptureKit results covered delayed access, a stale negative, refusal and revocation. Launch Services restarted only the test interface with its original socket, standalone chat and multilingual draft. No saved action was sent. |
| [Recovery](../scripts/recovery.py) | A stopped job produced one interruption. Task A kept its answer and file event across pause and restart. Only A consumed them. Scheduled task B ran separately. No calls occurred during the pause. Two child agents used the same project with separate run records. Code Mode edited and checked a file, and the bundled ripgrep found the saved value. |
| [Worker](../crates/worker/README.md), [extensions](../crates/extensions/README.md) | Code Mode followed a redirect with a query on a loopback server. Real processes exercised cancellation, Git, linked files, user tool discovery and per-run scratch. A synthetic login profile supplied exported paths. Local MCP fixtures exercised stdio, environment variables, stderr, HTTP and server-sent events. A fixed clock verified scratch retention, identity checks and open leases. |
| [Memory](../crates/memory/README.md) | The same 22,001-line input and 120 exchanges were used in three scripted trials. Every trial kept the user's restriction and reread the changed file as 11. Compact-only input lacked the multiplier. Archive search recovered 17 in two calls. A selected excerpt recovered it with no new retrieval. Both computed 187. This measures evidence availability. Astra's decisions were scripted. |
| [Interactive replies](../macos/Artifacts/README.md) | A custom HTML/CSS/JS/SVG page in ephemeral WebKit responded to a click, resized and restored saved data. Light and dark previews used the same live page for expansion. Its HTML export omitted local edits. All 15 exports passed, including the four native templates whose state survived restart. |
| [Gmail](../crates/gmail/README.md) | A synthetic public client ID appeared in the signed personal build and was absent from both the fixture and an ordinary rebuild. Mock Gmail transport and real MIME handling covered reads, attachments, drafts, reply, forwarding, labels, archive and Trash. The service fixture executed a draft, three label changes and a Trash operation directly. A missing send receipt remained uncertain after restart and blocked the same delivery in another chat. A synthetic Sent match reconciled it. No real delivery. |
| [Morning briefing](../macos/Planner/README.md) | Three missed dates became one run with the UI closed. The fixed clock measured 17 minutes of lateness. The bundled scenario recovered an Ask, two exact shell lines and four saved views. It used simulated ChatGPT, search, Gmail and power events. An agent created a daily task in a chat without a project. The task kept its files across restart and a second run while another schedule had a separate folder. A separate test isolated a failed calendar history write from other due work. |
| [Wake](../macos/System/README.md) | Local XPC, caller identity rejection, event ownership and cancellation used a fake power queue. The background panel separates a running service, automatic startup at macOS login and wake. The ad hoc helper passed temporary installation, replacement and removal checks with simulated launchd and power events. |
| [Update](../crates/updater/README.md) | A fixture from before the access changes restored an unsent draft and Persistent selection. Separate idle and busy runs checked window acknowledgment, one command completion, and a fresh command after the update. A changed archive and a downgrade failed verification. A broken UI restored the original signed bundle and test project. A startup transaction retired obsolete tool prompts and moved live child work to the project, preserving ordinary pending questions. |
| [Load](load.md) | Real app processes with a scripted provider ran 1, 5 and 20 tasks. The test measured CPU, process-tree memory, pressure and frame latency. No tracked processes survived shutdown. |

## Reproduce

The initial workspace check passed 178 Rust tests, formatting and Clippy with warnings treated as errors. Scripted runs used optimized test bundles.

If a test reports that rustup cannot choose a Cargo version in a temporary home, run the test suite with the installed toolchain first on the command’s path. This leaves your shell settings unchanged.

```sh
PATH="$(dirname "$(rustup which cargo)"):$PATH" cargo test --release --locked --workspace --all-features -j 4
```

The memory and service tests search with ripgrep. If `rg` is not installed, run `scripts/build.sh --fixture --release` first and put the copy it compiles on the path of the test command.

```sh
export PATH="$PWD/target/helix-tools/$(uname -m)-14.4/bin:$PATH"
```

Run from the repository root. The fixture commands create private temporary profiles. Only the normal app is for personal use.

```sh
cargo fmt --all -- --check
cargo clippy --release --locked --workspace --all-targets --all-features -j 4 -- -D warnings
cargo test --release --locked --workspace --all-features -j 4
cargo run --release --locked -p helix-memory --example memory_experiment
macos/UI/Tests/check-effort.sh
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
# Run this in a checkout that has not installed Helix. An installed one stages the build as an update.
scripts/build.sh --release
/usr/bin/python3 -B scripts/test_install.py
```

## Blocked

- **Personal accounts.** Native Persistent, other live models, Gmail, personal Chrome tabs, public summary emission and plan percentages remain unverified. Percentages depend on optional provider metadata. Unknown balances are never inferred from token usage.
- **System and distribution.** No system permission changes, service registration, physical wake, Developer ID signing, publication or hosted deployment were performed. The user’s Accessibility and Screen Recording status after installation was not tested. The personal ad hoc and notarized Developer ID [wake paths](../macos/System/README.md) both require administrator approval. Local checks staged the signed image in a temporary directory, used anonymous XPC and substituted launchd and IOKit. Intel and older macOS versions remain untested.
- **Long-term comparison.** No multi-day live run, native compaction benchmark, actual plan-cost comparison or quality comparison with Codex was possible with the local adapters.

## Not implemented

- Personal-tab integration outside stable Google Chrome. Helix also offers its own independent WebKit profile.
- Migration of other applications’ profiles or credentials. Helix has its own data directory. No external publishing service is included. The [local channel](../crates/updater/README.md) is colocated with the app. An existing HTTPS source can be selected for a separate distribution at build time.

## Operational choices

Keep a private backup of the data directory and local update key before moving or deleting the checkout. Back up external projects separately. Ordinary quits discard unsent drafts. Updates and a Screen Recording restart use a one-time private checkpoint. Since schema v6, the database pins the selected model and context window, stores owner guidance and indexes eligible project history. This makes text from prior project chats searchable even across ChatGPT registrations on this Mac. The current schema version is v9. A chat moved between projects keeps previous records private. A manual downgrade after a successful migration requires a matching pre-update backup. Deleting history leaves workspace files on disk. [Manual rollback and removal](../desktop/README.md) explain recovery after a schema change.

Local continuation and available tools are the defaults. The main run has 2,048 decisions and a child inherits its parent’s budget unless given a different value. Additional children spend the same plan allowance. A new schedule defaults to once tomorrow at 09:00 in the local zone, without wake. Jiff follows the system zone database after a detected one-hour discrepancy in Vancouver. Astra chooses search queries for the task and follows the owner’s directions for Gmail. Workspace commands and configured project servers have the user’s file and network access. Their outputs may enter history and model requests. In an ordinary chat with no project, each new schedule gets its own folder. All its runs share files, and each starts a fresh conversation. Delete chat history and workspace files separately.

- Astra is the initial model. Choosing another model keeps a compatible effort or uses that model's default. The service pins the selected model during a run and for schedules created from it. Switching models later can change cost and context size. The main turn can search with conversation context. An optional list of all sources can be dropped independently of search.
- **System** follows the Mac appearance. Owner instructions take effect on **Save** for the next request across accounts. They guide the model and depend on its compliance. The title generator omits them. Compacting context affects subsequent input and can reduce cache reuse. The originals remain in the archive.
- New Gmail connections default to **Manage mail**. Changing access requires Google consent for the same address. A failed attempt leaves the previous session usable. Only disconnect requests revocation, so old Google grants can survive a downgrade. A bundled client ID is public.
- The ad hoc wake helper requires administrator approval. Its signature does not identify the publisher. Another process under the same login could manage that user's wake events. Disable and re-enable wake to replace the installed copy.
- A self-contained HTML artifact runs in an isolated WebKit view without network access. State survives reopening only when the page saves it. The HTML export omits local state. In a regular browser tab, cancellation signals an asynchronous script, which can keep running if it ignores the signal.
- Bash, Code Mode and MCP have no default command timeout. Long jobs can use CPU, network and storage until completion or cancellation. The service loads login shell exports once. Restart the service after changing those exports. MCP reuses a process or HTTP session for each server in a run, including during waits. Project settings override the user configuration. MCP stderr and command output can include any data printed by the tools.
- The child’s default budget rose from 24 decisions to its parent’s budget. Parallel jobs can consume more of the ChatGPT plan and write to the same files. Gmail keeps the original account binding across edits. An uncertain delivery requires reconciliation before retry.
- The editor uses Inter at 14 pt by default and respects saved preferences. Command-B toggles the sidebar and the old Control-Command-S shortcut remains available. Question drafts distinguish a skipped item from an empty input. Read markers contain only thread and run IDs. A local display name is available when ChatGPT supplies none. The lightning button selects the lowest supported effort. The context ring remains visible without a quota reading. Only fresh provider percentages create a badge.
- The optional title request includes up to 1,024 characters from the first message. Paths, numbers and identifiers can appear in titles up to 120 characters. A saved search topic is folded into the task prompt. Schedule instructions share the 256 KiB message limit.
- Cargo reuses locked dependencies. Calendar enables Jiff system time zones. Extensions use reqwest, hyper-util and Core Foundation for HTTP and system proxy selection, base64 for headers and tempfile for process output. Provider uses base64 to read the saved profile name. Memory drops its direct regex dependency. Reusing MCP sessions saves startup time and keeps idle servers and temporary diagnostic files alive until the run ends.
