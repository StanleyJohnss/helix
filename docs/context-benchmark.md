# Command preview benchmark

[The benchmark](../examples/context_benchmark.rs) generates 500 measurements in a temporary folder and archives them with Helix memory. The first and last rows name two steps. A third step, `settleQueue`, occurs only in row 249. Nearby rows use `settleQueueLegacy`. Both previews come from the same file. The baseline includes the first and last 4 KiB with an omission marker. The adaptive variant uses the command selector and its ordinary fallback.

## Local check

```sh
cargo run --locked --offline -q -p helix --example context_benchmark
```

`--offline` needs a filled Cargo cache. Build once or run `cargo fetch --locked` first. The default run uses an in-memory database and makes no provider calls. It checks that both previews preserve the edges, the adaptive preview surfaces the middle measurement when asked and the original is retrievable. JSON rows report preview bytes and whether the exact middle step appears. These byte counts exclude prompt, tool definitions and JSON encoding.

## Live comparison with the evaluation sign-in

For an existing [evaluation sign-in](../scripts/eval/README.md#measure-astra), wait for the evaluation runner to finish. Its registration can be used by one process at a time. The desktop service can keep running.

```sh
cargo run --release --locked -p helix --features eval --example context_benchmark -- --live --state ~/helix-eval
```

This uses the evaluation account's ChatGPT quota. The eval build requires a marked evaluation folder for live work. It has no fallback to the desktop registration. macOS may ask for Keychain access for the benchmark executable.

## Live comparison using the desktop sign-in

```sh
cargo run --locked --offline -q -p helix --example context_benchmark -- --live
```

`--offline` applies to Cargo. **`--live` uses the ChatGPT plan selected in Helix and consumes its quota.** Run only when the service has released its session lock. Stopping the service can interrupt active work and turn off login launch and wake support. See [background service controls](../macos/System/README.md) before stopping it. Restore any previously enabled settings afterward. macOS may ask for Keychain access for the newly built binary.

The benchmark calls the [same provider](../crates/provider/README.md) with GPT-6.3 Astra and medium effort. It sends synthetic history and a single test function backed by local `memory recall`. Each search returns up to 512 bytes from the generated transcript. The benchmark does not load chat history, run shell commands supplied by the model or launch the application. The provider performs its normal catalog, usage and session updates. No API key or alternate model is used.

- The first pair asks for all three measurements, starting with the baseline. The exact answer is `[5701,8462,3279]`.
- The second asks for the two edges, starting with the adaptive preview. The answer is `[5701,3279]`.
- Each arm starts with fresh model input. One optional round of one or more recall calls is available to both arms. The full run uses four to eight logical model requests, plus any provider admission retries. A second tool round, malformed answer or wrong array fails the score.

Compare `correct` and `recall_calls` before comparing `usage` and `elapsed_ms`. Each usage row includes the follow-up after retrieval and any admission retries. `cached_tokens` are part of `input_tokens`. Treat totals with nonzero `incomplete` as partial. Reported time includes catalog refresh when needed. A pair of synthetic tasks cannot predict subscription savings, overall app latency or model behavior on long projects.

## Position of a working note

The [note experiment](../examples/note_benchmark.rs) compares a single trailing note with [anchored fragments](../crates/memory/README.md#stable-working-notes). Each trial starts with the same synthetic sheet of 256 station readings. The third question tests a correction to an earlier reading. The fourth asks about an unchanged station. The order is trailing, anchored, anchored, trailing. Each trial has its own label to separate prefixes. Pass `--large` before `--live` to use 1,024 readings and test a longer prefix. Each size is a separate run.

```sh
cargo run --locked --offline -p helix --example note_benchmark
cargo run --locked --offline -p helix --example note_benchmark -- --live ~/helix-eval
```

The first command uses scripted answers and checks that the previous anchored input stays in place through the append, up to the JSON closing bracket. The second requires the [evaluation sign-in](../scripts/eval/README.md#measure-astra) and sole access to that evaluation profile. **It spends ChatGPT plan quota on 16 logical requests** with GPT-6.3 Astra at medium effort. The installed app can remain running. The benchmark replays the actual responses, makes no tool calls and prints measurements without notes or answer text. It isolates placement from service meters, command selection and tool scheduling.

Compare the number of correct answers first. Compare `common_bytes` with `prior_bytes` after each first question to check local prefix reuse. Only `usage.cached_tokens` measures the provider's cache. A locally identical prefix does not guarantee a hit. A nonzero `usage.incomplete` means the token totals are partial.

## End-to-end comparison

Run both versions of the [evaluation service](../scripts/eval/README.md#measure-astra) with the same tasks and helpers. Use the same version of the runner and task files, even if the earlier build predates the new task. Run this command once per build, changing the output filename for the second run.

```sh
/usr/bin/python3 -B scripts/eval/eval.py run memory-handoff long-trail --live \
  --state ~/helix-eval --model gpt-6.3-astra --effort medium --repeat 2 \
  --output ~/helix-eval/before-ocm.json
/usr/bin/python3 -B scripts/eval/eval.py compare ~/helix-eval/before-ocm.json ~/helix-eval/after-ocm.json
```

The first task asks for a working note, an appended correction, hiding a command output and looking up a verification label. The checker scores the final report. Use the [context report](context-report.md) to verify the edits separately. The second task lets Astra choose its own strategy for a chain of 40 records. These short tasks do not measure autonomous memory use over thousands of steps.

## Live measurements on 26 December 2026

The [baseline service](https://github.com/StanleyJohnss/helix/commit/0b817b98f1a3854f44e91857e4f6ee6ee9157949) and the integration build used GPT-6.3 Astra, medium effort, an isolated evaluation sign-in and the same worker and helpers. Both services were debug builds. The baseline ran first. The runner recorded the checkout at report time while development continued. The service source snapshots were `0b817b98` and `68e1a2ef`. Both used the same checker and tasks. Each row sums two attempts. No usage counts were missing.

| Task and build | Passed | Requests | Input | Cached | Uncached | Output | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| Memory handoff, baseline | 2/2 | 26 | 209,578 | 92,800 | 116,778 | 1,276 | 132.4 |
| Memory handoff, updated | 2/2 | 25 | 202,633 | 95,744 | 106,889 | 1,128 | 127.5 |
| Long trail, baseline | 2/2 | 11 | 80,390 | 40,832 | 39,558 | 1,104 | 61.8 |
| Long trail, updated | 2/2 | 12 | 86,454 | 44,544 | 41,910 | 1,320 | 70.8 |

Both builds took 37 requests. Uncached input fell 4.82% overall and elapsed time rose 2.11%. The two tasks moved in opposite directions. With two attempts per task, variable tool choices, concurrent builds on the Mac and no randomized build order, these results cannot establish an improvement in cost or speed.

The updated service recorded six revision changes. In each memory handoff, Astra saved a note, appended a correction and hid the capture output. The planner estimated 240 tokens removed on each exclusion. The next request shrank by 160 tokens in each case, after including new history. Cache reads stayed at 3,712 across each pair. The estimated break-even points of 210 and 201 requests were beyond these runs. The task explicitly requested the exclusions.

The separate placement experiment made 32 more live requests. Each layout answered all 16 of its questions correctly, including the corrections. The common prefix fraction divides the sum of shared bytes by the sum of prior input bytes within trials. The first trailing request included a Keychain prompt, so times are omitted.

| Readings | Trailing prefix | Anchored prefix | Trailing input tokens | Anchored input tokens | Cached tokens in either layout |
|---:|---:|---:|---:|---:|---:|
| 256 | 5.112% | 99.990% | 19,640 | 19,656 | 0 |
| 1,024 | 1.386% | 99.997% | 75,112 | 75,128 | 0 |

The layout preserved the local serialized prefix. The provider reported no cache reads on these synthetic requests. The end-to-end change in cache share from 46.09% to 48.53% cannot be attributed to note placement alone.
