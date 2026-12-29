# Evaluation tasks

Each task has a deterministic checker. Compare runs to see how a Helix change affects Astra’s results and cost.

| Task | What it tests |
| --- | --- |
| `format-change`, `late-alias` | The owner changes the goal during the work or after it |
| `long-trail`, `long-desk` | Long work with an early rule. `long-desk` also gets a new rule halfway |
| `canary-rollout` | Review 64 noisy deployment reports and revisit earlier decisions after a change to the latency limit |
| `relay-audit` | Reconcile twelve large parcel registers under a retroactive rule, retaining the first and last receipts |
| `connector-migration` | Two agents migrate 75 manifests each in parallel. A follow-up changes the release checklist after the catalog builds |
| `wrong-comment`, `loud-suspect`, `stale-readme` | Misleading evidence |
| `field-rename`, `currency-field`, `owner-edits` | Edits across files, with exceptions or beside the owner's unfinished work |
| `memory-handoff` | A one-shot capture, an appended calibration correction and a verification label in the archived log |
| `noisy-repair` | Find two dispatches in a noisy log, keep both ticket IDs in the working note and update only the corrected route |
| `contract-terms` | A Word document |
| `half-migration`, `stuck-build` | Recovery after a failed command |
| `archive-recall` | Find measurements after compaction |
| `dispatch-bash`, `dispatch-code` | Route the same orders with separate calls or one Code Mode script |
| `lost-receipt` | Recover from a command that failed after queuing a print job, without printing a duplicate |
| `dispatch-holds` | Read paginated holds from a local MCP server |
| `catalog-revision` | Use an MCP history tool that appears after opening an edition and reconcile a museum’s printed labels |
| `parallel-report` | Combine edits from two agents |
| `shift-handoff` | Reconcile stock and order files prepared by two agents working in parallel |
| `resume-export`, `settlement-csv` | Resume a partial export and revise balances when new entries arrive |

## Test the tasks

```sh
scripts/build.sh --fixture --release
/usr/bin/python3 -B scripts/eval/eval.py prove
/usr/bin/python3 -B scripts/eval/test_eval.py
```

`prove` needs no account and makes no model request. The fixture provider plays the correct and the wrong solution of every task through a real service. Each checker must accept the first, reject the second for the reason in `because`, and reject the untouched files. The second command tests the runner. The expected failures under “Wrong solutions” should end with zero checker problems.

`eval.py run` without `--live` plays the correct solutions and writes a result. It tests the runner. Its tokens are constants of the fixture.

## Long sessions

```sh
scripts/eval/eval.py prove canary-rollout connector-migration
```

The correct fixture scripts use 70 and 162 model decisions respectively. Canary review specifically requires direct foreground Bash so Code Mode cannot prefilter a report before Helix selects the preview. The first includes one report over 8 KiB per zone. The second splits the work across two children and the lead. Each task requires an in-run follow-up and leaves working memory choices to the model. The wrong solutions skip retroactive corrections or confuse a default zero with an explicit override.

### Multiple context windows

```sh
scripts/eval/eval.py prove relay-audit
scripts/eval/eval.py run relay-audit --live --state ~/helix-eval --model gpt-6.3-astra --effort medium --repeat 1 --output relay.json
```

The local relay MCP server returns twelve sequential manifests. Each includes 1,536 pallets of eight nine-digit parcel IDs, or 120 KiB per batch before the certificate. Each request after the first needs the previous receipt. The last bulletin changes the release rule for earlier shipments. The checker verifies the original files, the delivery ledger, both boundary receipts and the complete hold list. The negative control keeps the old rule. Nothing in the task prescribes a memory strategy.

The fixture takes 13 model decisions and checks the delivery path. Its constant usage cannot demonstrate window pressure. In a live report, inspect `model_turns` in order. Compare each completed single-attempt `input` with `catalog_window`, allowing for a smaller configured limit. The sum of all inputs counts shared prefixes repeatedly. Even a million cumulative tokens can fit one active window. Look for drops in input after a `context_revision` change and check `context_operation` and `automatic_compactions` to distinguish edits from emergency recovery. The service can make room before sending a request that would exceed the window. When available, `text_bytes`, `image_count` and edit estimates accompany the same request.

A live run without task names includes all three long sessions. Allow for at least 227 completed model turns per passing set, plus the shorter tasks. The manifest task alone can use substantial plan capacity. Specify individual task names to limit plan usage.

### Screenshot comparison

Build the live evaluation service and sign in as below. Close other evaluations using this state directory. From the checkout, run

```sh
HELIX_HOME="$HOME/helix-eval/data" target/eval/release/helix-service --eval-visual > visual.jsonl
```

This uses the selected evaluation profile’s ChatGPT plan and Astra at low effort. Pass one or more names after `--eval-visual` to select trials. Each has eight classification questions about the repository’s two gallery screenshots. `all`, `batch` and `rolling` supply simulated browser captures as tool results. They retain everything, keep two groups once on step six, or keep two groups on every step from step three. `followup` supplies the images as ordinary user messages. `enabled` and `disabled` probe explicit compression settings. A refusal followed by an unhinted retry ends that trial. Output is JSON Lines with reported token counts, routes, exact-answer checks and serialized replay sizes. The evaluation creates temporary history, never reads the physical screen and executes no model tools.

## Measure Astra

This uses your ChatGPT plan. A live run starts a separate service with its own database, settings, instructions and sign-in, so your chats and `~/.helix` stay out of it. Its commands run with your normal access to the Mac, as in Helix. Tasks work directly in new project folders.

```sh
cargo build --release --locked -p helix --features eval --target-dir target/eval
scripts/eval/eval.py sign-in --state ~/helix-eval
scripts/eval/eval.py run --live --state ~/helix-eval --repeat 3 --output before.json
# Change Helix, build both again and repeat with --output after.json.
scripts/eval/eval.py compare before.json after.json
```

`--model` and `--effort` choose what the composer would. `--jobs` runs tasks at the same time, which changes the times. Name tasks to run only those.

For an unattended run on a Mac, rebuild the evaluation service first and add `--no-keychain-ui` to `run --live`. A saved sign-in can still require permission for a new executable. This option asks Keychain to return errors instead of prompting in the evaluation service. The runner checks plan access before creating any tasks. If that check fails, including when the network is unavailable, it exits with an incomplete report and zero attempts. The option leaves sign-in, the installed app and commands run by the model unchanged.

The run stops when the plan has no usage left, at an error or with Control-C. It keeps finished attempts and marks the result as incomplete. On Control-C or a plan limit, it cancels the current work so the service cannot resume it on the next launch. Each attempt starts in a separate temporary folder. Live attempts move into `work` in the state folder after checking. To remove the sign-in, delete the **Helix ChatGPT** item of this installation in Keychain Access and disconnect Helix in the ChatGPT settings.

An attempt passes when the run completes in time and the checker finds no problem. Nobody answers questions: they are skipped, counted, and Astra goes on. If the work ends before a planned change of goal arrives, the message starts a new turn unless the task requires mid-run delivery.

The runner records the checkout at launch. Rebuild after edits so the executable matches it. A result holds, per attempt and in total, passes, requests, input, cached and output tokens, requests with missing usage, agents, questions and seconds. Subagents count. When the ledger supports them, individual `model_turns` also include `cache_write_tokens`, `cache_write_30m_tokens` and `cache_write_12h_tokens`. A null reading is unknown. Writes are already included in uncached input. Interrupting a request can lose its token counts. Token sums and `cache_share`, cached input divided by input, hold only the attempts with all counts. `measured` says how many these are.

`compare` uses the tasks that both results have in the same version, and each task weighs the same. A task's version covers its files, messages and checker. The comparison also pools individual attempts for median and p95 duration, cache share percentiles, tool counts and failure reasons. Attempts vary: with three per task, one pass more or less says little. Look for changes that hold across tasks and repeats.

### Reading the measurements

The first table compares means per attempt, including uncached input (input minus cached) and wall time in seconds. The second section pools observations across the matching tasks. Use `compare --json` for the same breakdown by task. Earlier reports remain readable. Missing measurements appear as `unknown` or JSON `null`.

- Root and subagent cache shares divide reported cached tokens by input for each group, using model requests from attempts with complete usage. Peak input uses completed, single-attempt model requests.
- WebSocket delta share divides `ws_delta` turns by model turns with a recorded transport. Dispatch reasons count every recorded label, including first requests and retries. A cache drop is a decrease in reported cached tokens between adjacent completed, single-attempt model requests with known counts. Root runs share one history. Each child is compared with itself. A retry or an automatic steer successor can combine several usage records in one turn. Such a turn breaks the comparison on both sides. Its last transport and reason still count, and complete aggregate usage still contributes to cache shares and token totals. The second request’s label describes what happened on that request. It cannot establish why a provider missed the cache. A drop without a label is `unattributed`.
- Re-read calls count each qualifying tool call once, even when it reads several files or matches several categories. Re-read turns count the next completed model request in the same run and revision once per batch. Its full input is an upper bound on extra tokens because the turn may do other work too. Reads and recalls of shortened outputs, repeated sources and files, and `# CCM_FULL` overrides also have separate counters.
- Automatic compactions count the service’s recovery events once each, including those followed by retries. A model’s explicit compact call is separate.
- Unprompted memory usage counts attempts to call `memory plan` or `memory edit` in live tasks that did not request that operation. Add any explicitly requested operations to [prompted_memory.json](prompted_memory.json) when writing a task. Labels apply to the whole task and stay outside its version hash. Scripted solutions never count as autonomous behavior.

## Standalone media experiment

[plan_media.py](plan_media.py) tests a separate [Codex app-server](https://developers.openai.com/codex/app-server/) session, not the installed Helix or its sign-in. The test consumes ChatGPT plan usage and requests one generated image. For an Apple silicon Mac, unpack `codex-app-server-package-aarch64-apple-darwin.tar.gz` from the [0.180.0 release](https://github.com/openai/codex/releases/tag/rust-v0.180.0). Keep the package layout, including the Code Mode host. The standalone executable alone was insufficient. Build the [fixture](#test-the-tasks) for `helix-video`. The test also needs `ffmpeg` with libx264 on PATH, only to create the sample.

```sh
/usr/bin/python3 -B scripts/eval/plan_media.py --live \
  --server /path/to/package/bin/codex-app-server --output /tmp/helix-circle.png
```

Choose an unused output path. Sign in through the browser. The script starts with an empty temporary Codex profile, requires ChatGPT authentication and GPT-6.3 Astra, and signs out after the trial. It sends nine decoded frames and a WAV as image and audio parts, checks the color and beep order before requesting an image, then checks recall. Inspect the PNG for six black dots inside a red circle on white. The counters are differences of cumulative thread totals, not prices. See the [trial results and limitations](../../docs/context-benchmark.md#media-and-cache-on-29-december-2026).

## Rust app-server benchmark

This is an experiment in the evaluation service, not an option in the app. It uses a fresh managed ChatGPT login, the full 0.180.0 package and the fixture helpers described [above](#standalone-media-experiment). Build the service as in [Measure Astra](#measure-astra). Use a new output directory outside Helix data for every command. The media trial consumes plan quota, including **two image generations**. The task trials run local commands with normal Mac access.

```sh
server=/path/to/package/bin/codex-app-server
/usr/bin/python3 -B scripts/eval/media_bench.py --live --server "$server" --out /tmp/media-layered
/usr/bin/python3 -B scripts/eval/media_bench.py --live --server "$server" --out /tmp/media-base --replace-base
/usr/bin/python3 -B scripts/eval/media_bench.py --live --server "$server" --out /tmp/queue --task dispatch-bash
/usr/bin/python3 -B scripts/eval/media_bench.py --live --server "$server" --out /tmp/trail --task long-trail --replace-base
```

The default adds Helix developer instructions to app-server. `--replace-base` uses Helix as the base instead, directs project work to `helix.workspace` and reverses the media trial order. Each arm starts separate threads for self-report and performance. The [draft](app_server.rs) is stable within a thread and only mentions generation when advertised. No shared prompt changes. For direct controls, use `eval.py run --live --state ~/helix-eval --model gpt-6.3-astra --effort low --repeat 1 --output direct.json dispatch-bash long-trail` after signing in.

Read `results.jsonl` locally. It contains model replies and local paths. Review perception, not just successful RPCs: expect `LHHLLH` on the WAV, red → blue → yellow with `HLHHLH` on the first clip, red after green with no sound on the second and no invented voice message. Check for extra tools in `items` and `calls`. Inspect both PNGs for an orange lighthouse and two blue moons. The runner requires a generated item, decodes the image, checks a fresh tool call after restart and checks recall. The task variants check written files against the standard fixtures. Keep the output private. See [measurements and limits](../../docs/context-benchmark.md#rust-app-server-trials).

## Add a task

Create a folder in `tasks` with:

- Give `task.json` a `title`, `tags`, a `timeout` in seconds and `messages`. A later message is sent when the previous work ends, or as soon as the file in `after` exists.
- Set `"after": {"file": "progress/12", "delivery": "next_safe"}` to exercise a queued follow-up while work continues. The original run must record the included user message. A late delivery in another run fails the task. A file trigger without this option retains the interrupting `steer` behavior.
- Set `min_root_turns` or `min_turns` on a task only when the prompt requires separate decisions. These count completed model turns on the lead or on all agents together. Several tools or retries in one request still count as one turn.
- A message can require specific identifiers in the working note with `note_contains`, a list of case-sensitive strings. The runner checks the saved note when a turn completes, before sending another message. Use separate turns for this check. Steering a running task skips that boundary. The report records a failure without copying the note.
- `files/` for the starting files, and `setup.py` for generated ones. It runs in the new project and must give the same result each time.
- `check.py` with `check(project, original, answer)`, which yields a sentence per problem. [checker.py](checker.py) lists the helpers. Check the result and accept every reasonable solution. When the prompt explicitly requires a tool or forbids one, use `min_calls` for successful calls, `max_calls` for total calls, `parallel_agents` for overlapping children or `forbidden_calls` for attempts in `task.json`.
- `solutions.json` with `correct`, `wrong` and `because`, a part of the expected problem. Each has one entry per run, with shell commands or tool calls as `steps`. For long streams, `solutions.py` can instead define a deterministic `solutions()` function returning the same object. The runner loads these scripts only for fixtures.

Folder names and checkers are never shown to the model. Keep hints out of `files/`.

## Limits

- These tasks use synthetic data. The [live browser checks](../../macos/Browser/README.md#live-astra-checks) use the installed app and its ChatGPT sign-in separately. This suite doesn't cover Mac control, mail, media or work over days.
- The [live context comparison](../../docs/context-benchmark.md#live-measurements-on-26-december-2026) covers `memory-handoff` and `long-trail` on Astra. See also the [long sessions and screenshot trials](../../docs/context-benchmark.md#live-long-sessions) on the isolated evaluation profile.
- Separate folders prevent accidental reuse. Commands with normal Mac access can still look outside the project.
- A live run needs the fixture bundle too, for the document reader, `rg` and the command worker.
