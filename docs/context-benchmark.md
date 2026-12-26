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
