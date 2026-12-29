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

## Live long sessions

These are single runs on the owner’s separate evaluation profile on 28 December 2026. The catalog reported 272,000 tokens for GPT-6.3 Astra. The long tasks used medium effort and release builds. The service revisions below identify the actual binaries. The original runner stamped its checkout at report time, which sometimes differed from the binary. The runner now records it at launch.

### Where the role instructions go

A separate plan experiment used the lead instructions from `76715d8c` and the same synthetic table in each trial. One pair asked four lookup questions per trial. A second pair reversed the order and used six local tool calls plus a final receipt per trial. The adapter kept the model identity in `instructions`. Moving the role text to the first `developer` message left the adapter's short default instruction alongside the identity.

| Lookup | Role location | Uncached tokens per linked request | Linked cache share | Cache share including first request |
| --- | --- | ---: | ---: | ---: |
| Direct | Top-level instructions | 846 | 85.49% | 64.29% |
| Direct | First developer message | 84 | 98.56% | 74.12% |
| With tool | Top-level instructions | 852 | 85.63% | 73.63% |
| With tool | First developer message | 90 | 98.48% | 84.68% |

All 22 responses and eight additional controls were correct. All 24 continuations linked the previous response. Moving the role added nine tokens to the first request and reduced reported uncached input by 762 tokens on each continuation. Extending only the tool description by 560 tokens left the direct control's uncached input unchanged at 84 tokens per continuation.

The service now uses the developer placement. These were short trials with the earlier role text. They do not measure the revised wording, subscription charges or the effect on a full engineering task.

An offline comparison captured the fixture service’s full request bodies before and after the change across `memory-handoff`, `parallel-report`, `archive-recall`, `dispatch-code` and `dispatch-bash`. All 39 revised bodies contained one leading developer message. The lead’s role text fell from 3,892 to 2,241 UTF-8 bytes, excluding the adapter’s identity and default instruction. The local function names and order stayed the same for leads and children. The fixture does not report real cache usage.

### Plan request options

Two short series on the same isolated ChatGPT plan used the adapter at `c03f2ba3` with experimental fields, fixed-effort Astra and synthetic tables. All nine rejected probe cases were followed by successful ordinary requests on the same model. The second series refreshed the catalog after a generic refusal because the old adapter disabled WebSocket for later requests. All 34 completed responses in this series passed the numeric and function-call checks. In the earlier series both variants missed a follow-up instruction inside a tool result. The repeat placed the receipt requirement in the initial user message.

| Change | Observed result |
| --- | --- |
| Put the unchanged identity and default instruction in the first developer item | Uncached input fell from 90 to 40 tokens after a tool result and from 76 to 26 on a direct follow-up. Prior input minus current cached input fell from 53 to 3. |
| Unique key, shared key or no key | Zero cached input across 18 fresh WebSocket connections, three per condition in each series. Each condition reused its own fixed reference with changing final questions. These simulated separate chats, without spawning children. |
| Set explicit or implicit mode, or mark an input text block alone | The route rejected the supplied mode or breakpoint with `invalid_parameter`. |
| Supply `comparison_response_id` in `prompt_cache_options` | Accepted on a linked turn and a full request. Both returned `unavailable` for diagnostics. |
| Change effort from low to medium | The route refused the `configuration_update` item. Changing the top-level effort on a linked request returned medium and reused 5,608 of 5,661 prior tokens. |
| Change a function description | The linked request reused 5,607 of 5,659 prior tokens. This did not test replacing an agent role enum. |
| Append `additional_tools` | Astra called the new function correctly both alone and in a new namespace. The route refused `video_read` both here and at the top level. |

All 72 completed responses reported zero writes. Of these, 55 also reported zeros for both lifetimes. Positive writes and their [price estimates](https://developers.openai.com/api/docs/models/gpt-6.3-astra) were checked with fixtures. Subscription consumption cannot be determined from these API prices.

Helix keeps per-history keys and automatic breakpoints. Each create still sends current tools and effort. The local prefix comparison covers durable input, so a tool change alone does not force a replay. The [caching guide](https://developers.openai.com/api/docs/guides/prompt-caching) describes how settings can still affect server-side reuse. These observations apply to the tested plan and requests only.

The full service repeated `dispatch-bash` on builds `9422e26f` and `9837924c` with medium effort. Both produced identical bookings for eight orders and used ten requests each. All nine continuations linked on both builds. Prior input minus current cached input went from 53 to 3 on the first continuation and from 78 to 28 on each of the remaining eight. The extra 25 tokens are consistent with the [assistant reading](../crates/memory/README.md#per-step-feedback) after the last tool result, outside the automatic breakpoint. The [meter trial](#per-step-meter) below isolates that reading.

Uncached input on linked turns fell from 2,514 to 2,050 tokens (18.5%). Including the initial request it fell from 5,004 to 4,536 (9.4%). Overall cache share rose from 93.01% to 93.65%. The nine linked requests took 26.42 and 27.52 seconds in total, excluding the first requests that waited for Keychain access. The revised ledger recorded zero writes for all ten requests, with lifetime counts only on the first. This single pair measures neither a general speedup nor the effect on a 500-turn run.

### Media and cache on 29 December 2026

**Direct Helix sign-in.** An isolated service ran GPT-6.3 Astra at low effort. A control text turn, a blue PNG and a question about its color established a warm chat. Before the fix, attaching a WAV led to three refused attempts, then two more on an ordinary text follow-up because the recording was still in the input. The plan named the supported types rather than the rejected one. A separate direct probe with `image_generation` enabled only in the probe received HTTP 400 `unsupported_parameter` for `tools`.

In the repaired seven-message trial the service reported the WAV refusal once, kept the local recording and continued without it. The successful retry reused 6,603 of 6,811 input tokens on the original WebSocket. A build that discarded the socket after response metadata reused only 3,712 of 6,809. After the next text turn, the provider rejected `video_read` on an MP4. The idle connection dropped and the retry used a full request (3,712 of 7,031 cached). The final question about the PNG returned blue (6,911 of 7,059 cached). Neither refusal included usage. No recording was understood on this route.

**Standalone experiment, not a shipped integration.** The [app-server trial](../scripts/eval/README.md#standalone-media-experiment) used ChatGPT Pro, a fresh managed login and the macOS arm64 app-server package 0.180.0. It did not reuse Helix credentials. This does not establish Plus availability or eligibility for distribution under [app-server authentication guidance](https://developers.openai.com/codex/app-server/#auth-endpoints). The [direct plan restrictions](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) also apply if app-server uses the direct plan token instead.

Two trials used one ephemeral Astra thread each. Helix decoded a 4.5-second MP4 into nine frames and a soundtrack. Native image and audio parts in the user message carried both, not an MP4 reference or a transcript. Both trials returned red, the correct sequence `HHLLLH`, its reverse and a PNG with a red circle and six black dots. The model recalled the original order after generation. In separate standalone WAV trials it added one beep to a six-beep sample and answered a five-beep sample correctly.

| Step | Uncached input, prototype | Uncached input, repeat |
| --- | ---: | ---: |
| Warm-up | 3,117 | 2,547 |
| Clip | 1,030 | 1,031 |
| Reverse | 36 | 29 |
| Generate and answer | 2,394 | 2,389 |
| Recall | 38 | 24 |

In a different ordinary thread, returning those same nine frames and sound as dynamic tool output instead of message parts left 39,904 uncached input tokens on the request after the call. Astra got the color but reported truncated audio. A tool-only ephemeral session without built-ins passed that check, so it is not a representative test for a thread with image generation. Avoid passing data URLs as text. These were separate runs with different tool configurations, not a controlled price comparison.

A separate persistent thread answered four synthetic lookups across a process restart. The first post-resume request reported 11,839 of 11,861 cached. Resume also replayed the prior usage notification. Count changes in cumulative totals, not each notification. A completed turn alone did not prove generation: the binary without the Code Mode host returned text but no image. Check the completed image item and decoded pixels. None of these counters measures image quotas, subscription charges or long-term retention.

### Rust app-server trials

On 29 December 2026 the [evaluation service](../scripts/eval/README.md#rust-app-server-benchmark) ran Astra at low effort on a Pro account with managed ChatGPT sign-in and the complete 0.180.0 package. The ordinary app uses neither this provider nor the experimental instructions. There is no Plus result.

**Does Astra know what it can do?** The layered trial ran the current Helix instructions, then the draft. The replacement-base trial reversed the order. Each self-report used a fresh thread without media. Neither control clearly described both direct audio and sampled video. Both drafts did. All four mentioned image generation and chose code or a chart artifact for exact data. Self-reported sound generation was not tested.

In four separate performance threads, without naming a tool, Astra returned the exact six tones from a WAV and the correct three colors and different six tones from a video. No analysis tool was called. Helix decoded two frames per second and supplied the actual soundtrack, not a transcript or a native video reference. A timestamp legend identified clips with no audio track. All four identified the silent clip and the missing attachment. Each returned one decodable image with an orange lighthouse and two blue moons, verified visually. Two-tone patterns do not establish speech accuracy, continuous video understanding or editing quality.

| Performance thread | Input | Cached | Uncached | Uncached after first request |
| --- | ---: | ---: | ---: | ---: |
| Layered, control | 213,995 | 194,229 | 19,766 | 5,404 |
| Layered, draft | 225,708 | 204,972 | 20,736 | 5,392 |
| Replacement, draft | 154,646 | 139,038 | 15,608 | 4,701 |
| Replacement, control | 181,294 | 164,633 | 16,661 | 4,910 |

The independent self-report threads are excluded. After generation, recall cost 37 uncached input tokens, the first answer after restarting app-server 41, and the follow-up after reading a receipt with `helix.workspace` 26 in each trial. Every first WAV request reported zero cached input. No extra warm-up requests were made. Compare absolute misses, not just cache percentages. These counters do not measure image charges or plan limits.

**Ordinary tasks.** One run per variant. The direct service used separate evaluation sign-ins. Both direct first requests reused 3,712 input tokens. App-server first requests with measured breakdowns reused none. Different built-in tools and different call counts mean this is a comparison of working routes, not an isolated prompt-length experiment.

| Task and route | Bash calls via Helix | Input | Cached | Uncached | Uncached after first request | Files |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| dispatch-bash, direct | 9 | 74,773 | 70,128 | 4,645 | 1,806 | Pass |
| dispatch-bash, layered | 10 | 168,461 | 152,192 | 16,269 | Not recorded | Pass |
| dispatch-bash, replacement | 10 | 140,759 | 127,999 | 12,760 | 1,939 | Pass |
| long-trail, direct | 3 | 29,109 | 24,678 | 4,431 | 1,642 | Pass |
| long-trail, replacement | 0 | 83,428 | 70,177 | 13,251 | 2,476 | Failed to write |
| long-trail, replacement with workspace guidance | 6 | 80,743 | 68,125 | 12,618 | 1,810 | Pass |

The replacement used `baseInstructions` instead of adding Helix on top of the default instructions. It still used 2.75 times the direct uncached input on dispatch. On the 40-note trail the built-in shell requested write approval from a noninteractive client. It reported the right total but created neither file. The revised replacement prompt points to `helix.workspace`; both files then passed the checker (33 rows, 6,126 credits). This is guidance, not a routing guarantee. The runner now includes it for `--replace-base`. Keep the production path unchanged until startup cost and tool ownership are resolved.

### Per-step meter

On 28 December 2026 the isolated ChatGPT profile ran three versions of a five-request receipt task twice, reversing the order on the second pass. The adapter at `e0785546` used fixed medium effort, the same GPT-6.3 Astra instructions, table, tool schema and receipt sequence. The model had to return the exact previous reading alongside the next number, or an empty string if absent. Each version started on a fresh connection with 3,854 input tokens. All 24 continuations linked on the first attempt and all 30 decisions were correct.

| Reading placement | Prior input minus current cached input on the four continuations | Uncached input per continuation | Exact readings returned |
| --- | --- | --- | --- |
| Separate assistant message | 3, 28, 28, 28 | 64, 109, 109, 109 | 8 of 8 |
| No reading | 3, 3, 3, 3 | 39, 39, 39, 39 | 8 of 8 empty |
| Text part in the last tool result | 3, 3, 3, 3 | 58, 78, 78, 78 | 8 of 8 |

Both passes gave the same counts. The first continuation introduces the reading. From the next request onward the separate message left 25 more previous tokens uncached. Including the reading in the tool response also reduced new input by six tokens per step in this trial. The control without feedback has shorter model replies too, so its total uncached input cannot isolate the cost of delivering feedback alone.

The full service repeated `dispatch-bash` at `6e9d82cd` using the same task version, model and effort as the earlier `9837924c` run. Both booked all eight orders identically, with ten requests and nine linked continuations. The archived readings matched the ledger on all nine tool steps in each build.

| Metric | Separate message | Last result part |
| --- | ---: | ---: |
| Median previous input minus current cached input | 28 | 3 |
| Median uncached input per linked request | 246 | 216 |
| Uncached input across nine continuations | 2,050 | 1,806 |
| Linked cache share | 96.859% | 97.223% |
| Uncached input including the first request | 4,536 | 4,292 |
| Overall cache share | 93.65% | 93.98% |
| Combined duration of linked requests | 27.52 s | 26.07 s |

The earlier run had a gap of 3 on the first continuation and 28 on the other eight. The revised run had a gap of 3 throughout. Uncached input fell 11.9% on the continuations and 5.4% overall. Initial requests waited for macOS authorization and are excluded from the timing comparison. One pair cannot establish general latency or plan savings.

### Restored Astra instructions

The release restores the role text from `76715d8c` while keeping it in the first developer message and retaining the per-step meter inside the last function response. Sixteen locally rendered cases matched the original bytes across the lead, shared agent, forked agent and scheduled roles with two context sizes and both deadline settings.

On 28 December 2026 the isolated GPT-6.3 Astra plan at medium effort ran the same `dispatch-bash` task at `3cc406be` as the earlier short-prompt run at `6e9d82cd`. All eight bookings matched. The first input increased from 6,198 to 6,551 tokens with 3,712 read from cache in both cases. The nine linked requests used 1,806 and 1,807 uncached tokens respectively. Prior input minus cached input remained three on every continuation. Overall uncached input increased from 4,292 to 4,646. Linked duration was 26.07 and 32.28 seconds in these single runs.

The restored build also passed `parallel-report` with two concurrent agents and a rebuild on new data. All eleven continuations linked with a full local prefix match, including five child continuations. Four gaps were larger than three (143 to 166 tokens). The three-token observation applies to the dispatch sequence. Local matches alone do not guarantee the same cache reads across tasks.

### Paired engineering runs

Compared release builds `76715d8c` and `9422e26f` on the isolated plan with the same runner, task files and helpers. Each task ran once per build. Both versions passed all four checkers. The controls ran together, earlier build first. The engineering tasks ran together in reverse build order. Totals include children and reported retries. Usage was complete.

| Task | Requests before → after | Uncached input before → after | Cached share before → after |
| --- | ---: | ---: | ---: |
| Change routing | 521 → 506 | 604,970 → 141,014 | 97.80% → 99.48% |
| Trace analyzer | 14 → 14 | 30,802 → 20,959 | 85.47% → 89.70% |
| Connector migration | 163 → 166 | 184,405 → 57,458 | 91.36% → 97.15% |
| Canary rollout | 71 → 69 | 322,141 → 142,634 | 93.91% → 97.22% |

The engineering study used local data outside the default suite. Each lead made 500 blind predictions in order, one per turn, from actual Helix change subjects. Each case offered the touched path and four generated alternatives. A separate program learned from 250 earlier labeled changes. The lead could choose its workflow and delegate engineering work. Only the earlier run delegated, adding 15 child requests. Both leads made 506 requests each.

Of the 500 predictions, 472 were right on both builds, six only before and four only after. The separate programs scored 19/40 and 23/40 on unseen changes. With alternatives drawn from the same top-level folder on those 40 changes, the scores were 22/40 and 21/40. This is a candidate ranking experiment. It does not measure open-ended code search.

| Matched lead decisions | Before | After |
| --- | ---: | ---: |
| Uncached input | 556,135 | 132,589 |
| Uncached input on 499 pairs linked on both builds | 513,144 | 132,330 |
| Median uncached tokens per decision | 1,024 | 262 |
| Median previous input minus current cache reads on linked requests | 840 | 78 |
| Time from first prediction request to last prediction response | 2,403.1 s | 2,412.3 s |
| P95 request duration | 7.38 s | 7.93 s |

One reconnect affected the earlier run. On pairs with a single attempt and a full local match on both builds, uncached input fell 74.2%. The 762-token difference between medians matches the short placement experiment. Total time for the 500 predictions was almost unchanged. The timings exclude initial macOS authorization, which delayed the earlier build’s first research requests by about 160 seconds.

Both trace analyzers processed 434 anonymized real request records, handled two requirement revisions and passed hidden input checks. Their results on the 467 new control turns also matched an independent calculation. In the migration, child cache share went from 91.95% to 97.61%. The earlier canary needed HTTP recovery after a disconnect. The 68.3% reduction in pooled uncached input across the four tasks includes these differences. Total input fell 2.0%. Neither build needed a memory plan, an edit or automatic compaction in this comparison. These runs do not isolate the effect of shorter instructions or predict subscription charges.

### Concurrent agents and follow-ups

With service `05b155ae`, the two agents in `connector-migration` completed 150 file migrations with the late zero-override rule. The checker passed in 299.4 seconds, including 162 model requests across the task. The children made 153 requests on two distinct lanes. Their first two requests were full creates and all 151 subsequent requests linked the previous response. This includes steps 22, 42 and 62 on each lane. The provider reported 1,831,306 cached of 1,991,350 input tokens for the children (91.96%). The lead’s share was 76.64%. This run has no matched HTTP control.

The original canary run on that build passed all 64 final decision checks and the final count. It failed the direct Bash requirement because Astra used the Bash helper in Code Mode for 64 calls. The task now explicitly requires direct Bash so each large report goes through Helix’s preview selection. The original run also exposed a compression hint sent on text-only HTTP recovery. The provider refused the hint before work. A second request without it succeeded. The service now omits that hint when no image is present. This avoids the redundant attempt but cannot prevent a WebSocket disconnect.

Two runs of the updated canary passed the same checker, including the correction to earlier approvals. On `5d880ffb`, the changed prompt caused the preview to keep the diagnostic but lose the report heading with the ticket. Astra made 35 archive reads. The following requests totaled 3,980,885 input tokens, an upper bound that includes the rest of the conversation. On `61d0464e`, Helix kept the heading with the diagnostic. Astra made no archive reads. All 68 continuations linked the preceding response, including the window crossing and steps 22, 42 and 62.

| Service | Requests | Rereads | Total input | Uncached | Cache share | Seconds |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `5d880ffb` | 107 | 35 | 9,652,656 | 367,457 | 96.19% | 443.7 |
| `61d0464e` | 69 | 0 | 5,151,128 | 194,785 | 96.22% | 251.0 |

Uncached input fell 47% despite a nearly unchanged cache share. The first run overlapped a relay audit and recorded two WebSocket reconnects. The second ran alone. The comparison does not isolate the effect of the heading on time or token use.

### Working across windows

The same `relay-audit` task (version `51cad28e9b99`) supplied twelve large numeric registers and changed the decision rule at the end. Both runs returned the full corrected list and boundary receipts. Neither used automatic compaction. The twelve large additions alone increased measured input by approximately 592,000 tokens in each run. A single request never exceeded the catalog window.

| Service | Plan calls | Edits | Peak input | Total input | Uncached | Cache share | Seconds |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `05b155ae` | 1 | 11 | 61,912 | 1,076,663 | 669,328 | 37.83% | 118.6 |
| `5d880ffb` | 5 | 5 | 114,498 | 1,666,930 | 659,752 | 60.42% | 111.4 |

On the earlier build, Astra first used the index and removed individual results. The edited request lost its local prefix eleven times. On the updated build, Astra used five batches of two results and needed 27 requests instead of 29. Planning estimated about 99,559 tokens saved per pair. Actual input fell by 98,227–98,321 tokens after each edit, including new messages and receipts. On the earlier build the four-byte heuristic estimated about 31,600 tokens per selected result and the measured drop was about 49,000.

Fewer replays reduced uncached input by 9,576 tokens (1.43%) while retaining more material raised total input by 54.8%. The second run shared the machine and plan with a canary task. These observations cannot establish a speedup or a billing saving. The much shorter active windows in the migration and original canary runs required no plan or edit calls. The larger task elicited both even before tuning, well before the first window reminder. Lack of calls in ordinary work alone cannot identify a discoverability issue. The new tool description distinguishes output IDs from source IDs and the input meter calls out large new returns before the next measurement.

### Screenshot retention

The [visual probe](../scripts/eval/README.md#screenshot-comparison) used live Astra at low effort, eight successive images per trial and synthetic browser tool messages or user attachments. The two images were the repository’s public document and gearbox examples. The classifier answered all 32 questions correctly. No actual browser or desktop interaction was measured.

| Input and policy | Linked creates | Peak input | Total input | Cached | Uncached |
| --- | ---: | ---: | ---: | ---: | ---: |
| Browser, keep all | 7/8 | 12,451 | 56,319 | 43,448 | 12,871 |
| Browser, keep two once at step six | 6/8 | 7,629 | 39,147 | 24,427 | 14,720 |
| Browser, keep two after every capture | 1/8 | 4,125 | 26,521 | 1,748 | 24,773 |
| User image follow-ups, keep all | 7/8 | 11,897 | 53,820 | 41,503 | 12,317 |

All ordinary replies reported image compression enabled. Both explicit settings were refused and retried without the setting, so neither trial measures a forced compression mode. Helix leaves the setting to the provider on ordinary requests and retains images while they fit. When space is tight the model can use a single batched edit. Repeated rolling removal nearly doubled uncached input in this short trial. This does not predict performance on a long sequence of distinct screens or prove the cause of a cold steer successor.

Repeating the two keep-all trials on `61d0464e` after switching to archive references gave 16/16 correct answers. Both trials linked all seven continuations. In the browser trial, `memory_blocks.items` fell from 1,736,900 to 6,540 bytes across eight screenshots. The updated user trial included the normal source label and used 5,068 bytes. The change in labeling prevents a direct token comparison for user attachments.

An independent storage fixture reduced `memory_blocks.items` for a 512 KiB upload and three 512 KiB screen appearances from 2,797,227 to 1,215 bytes while preserving the exact hydrated request. These figures exclude archive files, indexes and the WAL. Existing inline records are left intact.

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
