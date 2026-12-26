# Measure context and cache reuse

[context_report.py](../scripts/context_report.py) reads a Helix service database in SQLite read-only mode and prints aggregate JSON. It makes no provider calls and does not read messages, working notes, tool arguments or account details. Use an explicit path to keep [evaluation](../scripts/eval/README.md) and personal data separate.

```sh
/usr/bin/python3 -B scripts/context_report.py ~/helix-eval/data/history.sqlite3 --window 2
/usr/bin/python3 -B scripts/context_report.py \
  "$HOME/Library/Application Support/org.helix.desktop/history.sqlite3" --min-steps 100
```

The default sample covers main model requests in root runs using `gpt-6.3-astra`. Use `--scope agents` to study subagents separately, `--model` for another catalog ID and `--effort` to select a fixed effort. The optional time range uses request start times in Unix milliseconds, from `--since-ms` inclusive to `--until-ms` exclusive. After filtering, `--min-steps` keeps runs with at least that many measured steps. A follow-up that starts another run counts separately.

## Read the report

- `requests` counts logical model requests. `attempts` adds reported attempts across nonpending rows, including retries and failures. Title generation and separate research calls are outside this sample.
- `usage` covers only completed, single-attempt steps with positive input and a known, valid cache count. A retry's summed tokens would overstate the size of an individual request. The cache percentage is total cached input divided by total input. The 95th percentile uses linear interpolation.
- `tracked_steps` counts measured steps with a recorded memory revision. Older databases still yield usage statistics. No timing-based guess fills missing revisions.
- `edits` counts changes in the revision seen by consecutive tracked steps. Several edits before the same request count once. The operation is `multiple` when more than one revision separates the two requests. A positive input drop means the next request was smaller. `projection` sums available local byte measurements for the old and new views and their common prefix. These bytes cannot establish a provider cache hit.
- `plans` compares [Helix estimates](../crates/memory/README.md#planning-a-batch) with changes in provider usage for the same pairs. `input_drop` is the previous input minus the edited input. `uncached_increase` is the edited uncached input minus the previous uncached input. Both are sums. New tool results, changed instructions and cache eviction can all affect those differences. The break-even count is a forecast. For a single revision that adds only eligible output exclusions to the hidden set, the service runs the planner on the previous selection and the history available at the next request. This includes the edit receipt. It measures the selected outputs even if the model never previewed them. A simultaneous note change also affects measured input. Whole exchanges and restored results have no such estimate.
- `recovery` compares 20 measured steps before each isolated change with 20 starting at the change. Set `--window` for shorter or longer spans. The median cache percentages at offsets −1, 0, 1 and onward use the same matched changes throughout. Offset 0 is the first request with the new revision.

A run boundary, interruption that changes the run revision, retry, invalid measurement or missing memory sample breaks the sequence. An additional edit in either half disqualifies the window. Windows around different changes may overlap, so their sums describe the matched sample only.

`weighted_input_20_to_1` counts an uncached input token as 20 cached tokens, following the planning example. It excludes output, pricing tiers and other charges. It cannot measure ChatGPT plan consumption or task quality. Compare successful outcomes and elapsed time separately. Fixture token counts only exercise the arithmetic.

The recovery window follows [OCM's measurements](https://github.com/0FL01/OCM/blob/v0.2.2/docs/measurements.md). Helix uses recorded revision transitions, including note changes and restores, so the event populations differ.
