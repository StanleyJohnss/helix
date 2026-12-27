# Token and tool audit

Measured on 24 December 2026 against `747ed54` on arm64 macOS 26.6.2 with 10 cores. No live model was called.

## What the numbers are

| Source | What it can show |
| --- | --- |
| **Local proxy**: JSON bytes and common prefix of the request body | What Helix sends, what repeats and where two consecutive requests first differ |
| **Provider usage**: `input_tokens`, `cached_tokens`, `output_tokens` | Real tokens and cache hits. In this audit the fixture supplies them, so they test arithmetic only |

Bytes are not tokens. A kept prefix makes a cache hit possible and does not prove one.

## Run it

```sh
scripts/build.sh --fixture --release
/usr/bin/python3 -B scripts/payload_audit.py --details
/usr/bin/python3 -B scripts/tool_profile.py
```

With `HELIX_PAYLOAD_DUMP` set, the fixture service writes the exact serialized request after provider preparation. Builds without the fixture feature omit this code. `payload_audit.py` gives each of 23 scenarios its own temporary home and service. Name scenarios on the command line to run a subset. Use `--save DIR` to keep request bodies in an existing directory.

The audit is strict by default. Each JSON report keeps the raw prefix and settings counts and the final request’s size breakdown and `repeated_bytes`. Check `ledger` for accounting errors and `violations` for unexpected changes. Either kind of error makes the command fail.

- Every model request, including each child’s, has a budget of 3,800 bytes of instructions and 6,200 bytes for the complete tools array, including namespace overhead. The first `short_chat` request must fit in 10,300 bytes including the envelope.
- The previous prompt must remain a prefix of the next one. The audit checks each chat and child separately and compares the first requests of sibling agents. It permits only the scripted changes [listed below](#where-the-prefix-changes) and rechecks the rest of the prefix. Any change to the model, effort or other request settings fails. Only sibling histories may have different prompt cache keys. For requests with a cache key, the first video must append its tool after all shared tools.
- The audit checks every input for repeated text of at least 160 characters, repeated images and duplicate JSON data. The [allowlist](../scripts/payload_audit.py) caps each known source and destination separately. It covers overlapping file reads, repeated attachments and selections, user messages that contain the fixture’s own tool arguments and the working note that the fixture asks to save.

The wire sorts JSON keys, so `input` comes first there. The comparison uses prompt order instead: tools, instructions, input. That order is an assumption about the provider.

## Verdicts

| # | Hypothesis | Verdict | Evidence |
| --- | --- | --- | --- |
| 1 | Content is duplicated between history, memory, attachments and tool results | **Confirmed for MCP, fixed** | MCP servers repeat structured content as text. A 200-row reply took 23,392 bytes of tool results and now takes 9,718. Other repeats follow an explicit request: the same file attached again (about 5 KB in the test) or the same image opened again by the model (307,726 bytes) |
| 2 | Unchanged files or media are sent again after a switch, restart or follow-up | **Rejected** | An image stays one item at the same position across a follow-up and a restart. The document and text cases add no copy by themselves. Each request does carry the whole history, because the plan route has no `previous_response_id` |
| 3 | The cache prefix breaks | **Rejected for ordinary turns** | 100% of the previous request is kept between turns, after restart, retry, steer, pause, cancellation and between sibling agents. Exceptions are listed below |
| 4 | Usage is counted twice or part of an answer is lost | **Not found for usage. Lost text confirmed, fixed** | Ledger and totals agree in all 23 scenarios, including a dropped stream, pause and restart. The fixture replaces the network client, so the counting of real attempts rests on the existing provider tests: a refused request with three attempts counts three, and an interrupted one stays incomplete. An agent's answer over 8 KiB reached its parent cut, with no way to read the rest |
| 5 | Rebuilding context is expensive, or small commands cause extra requests | **Rejected for requests, confirmed for project scans** | 12 commands took 13 requests. A Code Mode script with five commands took one call. The workspace scan before a command grows with the project, see [Tools](#tools) |
| 6 | Agent usage is summed at several levels | **Rejected** | A parent with 20 children of 200 input tokens each reports only its own requests |
| 7 | The interface or database distorts usage | **Rejected for storage and display** | Cached never exceeds input. For two scripted requests with missing fields, known fields were added, both were marked as missing, and no cost estimate was shown |

### Where the prefix changes

| Case | First difference | Previous request kept | Decision |
| --- | --- | ---: | --- |
| Working memory note | The note after the history | 91% with a 900-byte note | Historical baseline. New notes now [keep their position](../crates/memory/README.md#stable-working-notes) when history grows |
| Context usage reminder | The reminder after the history | 98.5% | Historical baseline. Threshold warnings still follow history. A per-step reading now stays with each measured exchange |
| `AGENTS.md` edited | `input[0]`, byte 265 | 96% in a short chat, but all history follows it | Kept. New instructions must apply |
| First video attached | `tools[0]`, byte 2 | 2 of 10,904 bytes | Historical baseline. The current build appends `video_read` after `web_search` |

On 26 December, the 0.3.0 fixture kept the entire previous prompt across all four transitions in `working_memory`. The audit now rejects a moving note. It counts the note and the tool arguments separately, with the same combined allowance for repeated text. The video fixture kept 5,935 bytes of shared tool definitions before appending `video_read`. These are local measurements of serialized requests.

The current `thresholds` fixture also raises the configured context window in its first turn. This changes the instruction from 400,000 to 1,050,000 tokens, the reference model window. The audit allows that specific substitution on the first transition.

### One short request

The original audit measured about 8.3 KB, including 2,143 bytes of instructions and 5,788 bytes of tool definitions.

With the [updated behavior instructions](../src/behavior.md), the first request in the `short_chat` fixture measured 9,771 bytes. Instructions used 3,590 bytes, tool definitions 5,826, the envelope 305 and the message 50. This follow-up measures the serialized request only. It does not measure how often Astra finishes a task or how well it responds to corrections.

On 27 December, the fixture at `67c16e2` exceeded the budgets after the addition of subtask titles. Shortening the [agent and title descriptions](../src/tools.rs) reduced the first request from 10,319 to 10,237 bytes. The complete tools array fell from 6,230 to 6,148 bytes, or from 6,273 to 6,191 with `video_read`. Both runs used 3,758 bytes of instructions. The argument names, types and order stayed the same.

## Fixed here

- **False successes in the audit.** All eight scripted code edits used an unsupported patch format and both spreadsheet reads had invalid addresses. The scripts now check the resulting file after every unified diff and require both reads to return the actual value of B249.
- **MCP results sent twice.** When a text part is the same JSON as the structured content, the model receives the text without its layout whitespace, and `[Same as text]` in place of the structured copy. The text keeps the server's key order, exact numbers and repeated keys, which parsing loses. Both copies still go out when the text matches only a part of the structured content, for example data wrapped as `{"result": […]}`, when the two print a number differently, such as `1` and `1.0`, or when the marker would save nothing. Code Mode scripts receive the whole result. The timeline is unchanged and keeps up to 16 KiB.
- **Long agent answers cut.** The result still includes the first 8 KiB. Beyond that the complete answer is archived with the agent's files and the result has a `source_id`, which the parent can pass to `memory read`. This also covers agents that fail or are stopped after answering.
- **Browser check.** `check.py --access` did not compile, because it left out the file that defines `HelixDocumentAddress`.
- **Long load check.** `long_load.py` asks for 20 agents and timed out, because the default limit is four. It now raises the limit in its temporary home.

## Tools

One run each unless stated, on a Mac that was also building other branches. Treat these as orders of magnitude.

| Check | Result |
| --- | --- |
| Bash call, 25 in a row | median 77 ms, p95 86 ms. A quieter earlier run gave 32–33 ms |
| Code Mode call | median 18 ms, p95 28 ms |
| Time outside the tool until the next request | about 5 ms |
| 64 MiB of output, one stream or two | complete archive in 0.7–1.0 s |
| 200 MB of output | stopped at the 128 MiB cap in 2.9 s |
| Cancel 32 running and 9 queued commands | all 32 processes ended in 23–170 ms, median 98, in five runs. No queued command started |
| Code Mode with a failed command and a failed tool | both errors caught, the next step ran. Cancelling a nested command took 20 ms |
| MCP over stdio | first call 0.3–0.4 s, then about 1 ms. 2 MB reply 11 ms. One start per run |
| MCP server that starts in 2 s | commands in another chat were not delayed |
| 3 parents with 21 agents | 5.5 s. No result reached another parent |
| 3 chats writing 75 files, 2,000-file repository | snapshot median 2 ms, Changes 17 ms, Rewind preview 172 ms |
| First command in a folder of 2,000 / 20,000 files | 2.0 s / 10.9 s |
| First command of a later message, same folders | 0.4 s / 1.5 s |
| Browser snapshot, unchanged and changed page | median 4.8 and 5.6 ms, 67 KB. The marker was at the expected point in 60 of 60 |

The scan of large projects is the one cost worth reducing. It is independent of this audit and has its own change.

A process that starts its own session with `setsid` outlives cancellation, as the [worker guide](../crates/worker/README.md) states. The check expects exactly that one process, fails on any other and then stops it.

## Not verified in the original audit

- Real cache hits, token counts and the provider's prompt order. These need live requests.
- Whether the plan route accepts `prompt_cache_key`. The original build omitted it. The live runs below used [per-chat cache keys](../crates/provider/README.md#service-contract).
- Mac control capture on real windows. Only the simulated window checks ran, without Accessibility permission.
- Remote MCP latency. Helix now [caches tool lists per session](../crates/extensions/README.md#session-lifetime) over both stdio and HTTP. For protocol `2026-07-28`, the first page to expire determines when to refresh the list. If any page omits `ttlMs` or sets it to zero, each call still needs a fresh `tools/list` and at least one extra round trip. Legacy lists have no time limit. Explicit tool or schema lookups and change notices trigger a refresh. [Loopback tests](../crates/extensions/tests/cache.rs) check request counts without measuring a remote server.

## Live tool selection, 27 December 2026

GPT-6.3 Astra ran at medium effort on the isolated [evaluation sign-in](../scripts/eval/README.md#measure-astra). These measurements are separate from the fixture audit above. We used the service from `2869696` and temporary variants of its model-facing definitions. Each attempt started in a new project with the standard tools. We compared the same three requests twice per variant.

- Drag a point from (108, 354) to (466, 246) in a specified Helix tab using one gesture. A simulated interface checked the tab and path endpoints.
- Plot 11, 17 and 9 orders for Monday through Wednesday as a native interactive chart. We checked the saved labels and values.
- Write a sample code in the chat’s working note and report its revision. We checked the index and edit calls.

The prompts were in Russian and described the tasks without function names. The table sums six attempts per row. Input includes cached tokens. All six attempts in each row finished with complete usage.

| Definitions | Model requests | Help calls | Failed calls | Input | Cached | Output |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Original | 20 | 6 | 0 | 139,768 | 106,262 | 719 |
| Longer names | 20 | 6 | 0 | 139,953 | 106,322 | 752 |
| First argument hints | 22 | 4 | 4 | 148,807 | 114,422 | 861 |
| Revised arguments and required chart fields | 14 | 0 | 0 | 89,663 | 66,987 | 539 |

The longer names were `computer_use`, `interactive_reply`, `working_memory` and `document_editor`. We kept the original names. The first hints led Astra to omit the chart description twice and use `revision` instead of `base` twice. The revised schema marks the four existing artifact fields as required. The descriptions show the chart series, drag path and note replacement arguments.

The final definitions cost **39 more input tokens** on the first request of each matched chat. The three targeted tasks saved one request per attempt, with uncached input down from 33,506 to 22,676 tokens. Three further requests in English on the final build covered a two-series chart, a note and a drag. All three completed without a help call or retry. A separate document lookup returned 490 bytes of help for `show` instead of 2,931. Omitting the topic still returns the full reference.

### Other tasks and limits

- The original and revised builds each passed one attempt of `dispatch-code`, `dispatch-holds`, `contract-terms`, `memory-handoff` and `parallel-report`. The five tasks together went from 41 to 40 model requests, 83,312 to 79,995 uncached input tokens and 3,629 to 3,539 output tokens. The parallel report took one more request. Task variation and cache state make these small samples unsuitable for predicting overall savings.
- Astra used Bash to edit the Word contract even with `document_editor`. The text and formatting passed the checker. When asked for citations it used `document.read`. The MCP server ran locally. Two agents worked concurrently.
- Separate live requests exercised limits, a skipped question, a background job and its result, an event wait, a timer, a patch, hosted search, separate research and a one-time schedule. We verified the saved schedule and removed it before it could run.
- The installed Helix 0.3.3 ran the [form and canvas checks](../macos/Browser/README.md#live-astra-checks) at high effort. Both saved once with matching receipts. Those prompts explicitly named the browser tool. On the canvas, Astra first sent `from` and `to`, then retried with `path`. The new endpoint conversion was verified at the broker. The installed app was unchanged.
- The status checks for Mac and shared Chrome used simulated replies. The evaluation profile had no Gmail connection. Astra chose `gmail` with `action:"search"` and stopped on the connection error. No real mailbox was read. ChatGPT refused native video on the sample clip. Astra used `memory.video` for metadata and frames and identified the four-second red-to-blue sequence correctly. This does not verify the native video calls or audio.
