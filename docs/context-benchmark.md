# Context evaluation

## Transport regression checks

Run `cargo test --locked -p helix-provider steering` and `cargo test --locked -p helix --all-features replay_boundary`. Two concurrent simulated child streams make 28 requests each, with 27 linked continuations per stream. The service test produces the turn-20 budget reminder, the 116,571-token crossing for a 272,000-token window and a real archive excerpt together. Separate tests advance the idle clock ten minutes, exercise close detection and check handoff after history changes.

These tests measure frames on private Unix sockets. The automatic successor to an accepted image steer starts before the next client request. Local serialization of the image and the replay agreed in the fixture, so a cold successor alone cannot identify a provider cause. Helix queues screenshots for the next ordinary request. Compare that request’s reported cached input with the preceding input to measure the effect on a live plan. A matched local prefix does not guarantee a cache hit.

## End-to-end comparison

Run both versions of the [evaluation service](../scripts/eval/README.md#measure-astra) with the same tasks and helpers. Use the same version of the runner and task files, even if the earlier build predates the new task. Run this command once per build, changing the output filename for the second run.

```sh
/usr/bin/python3 -B scripts/eval/eval.py run memory-handoff long-trail --live \
  --state ~/helix-eval --model gpt-6.3-astra --effort medium --repeat 2 \
  --output ~/helix-eval/before-ocm.json
/usr/bin/python3 -B scripts/eval/eval.py compare ~/helix-eval/before-ocm.json ~/helix-eval/after-ocm.json
```

The first task asks for a working note, an appended correction, hiding a command output and looking up a verification label. The checker scores the final report. The second task lets Astra choose its own strategy for a chain of 40 records. These short tasks do not measure autonomous memory use over thousands of steps.

## Long runs with changing requirements

Run `scripts/eval/eval.py run canary-rollout connector-migration --output /tmp/helix-trails.json` with the fixture bundle. The canary review processes 64 large reports and receives a threshold correction during the run. The migration splits 150 files across two agents and changes the requirements while they work. Both check that the follow-up reached the original run. Their reference solutions take 70 and 162 requests respectively, including children. Live runs may take a different number of turns.

Use `compare` on two independent runs of the same task versions. A fall in reported cached tokens is a measurement. The transport reason describes what Helix did on that request. It cannot establish which replica served a request or why the provider missed its cache. Count the next full input after a batch of rereads as an upper bound on extra input. A changed source can legitimately require reading again. The fixture provider supplies synthetic usage and no network route.

## Live measurements on 26 December 2026

The baseline service (the merge of `codex/astra-behavior-draft` in PR #88) and the integration build used GPT-6.3 Astra, medium effort, an isolated evaluation sign-in and the same worker and helpers. Both services were debug builds. The baseline ran first. The runner recorded the checkout at report time while development continued. The service source snapshots were `0b817b98` and `68e1a2ef`. Both used the same checker and tasks. Each row sums two attempts. No usage counts were missing.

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
