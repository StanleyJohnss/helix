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

With `HELIX_PAYLOAD_DUMP` set, the fixture service writes each request body after the provider's own preparation, in the form that would go to the network. Release builds do not contain this code. `payload_audit.py` starts a separate service and home for each of 23 scenarios, splits every last request by component, compares consecutive requests, looks for text of 160 or more characters or JSON data that occurs twice, and checks run totals against the request ledger. It also counts requests that change the model, effort or another setting. The exit code covers the ledger only. `--save DIR` keeps the bodies. Name scenarios to run only those.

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
| First video attached | `tools[0]`, byte 2 | 2 of 10,904 bytes | Reported. The `video_read` tool precedes `web_search`. Placing it last would save about 5.8 KB of tool definitions once per chat, and only a live request can show whether the route accepts and caches that |

### One short request

The original audit measured about 8.3 KB, including 2,143 bytes of instructions and 5,788 bytes of tool definitions.

With the [updated behavior instructions](../src/behavior.md), the first request in the `short_chat` fixture measured 9,771 bytes. Instructions used 3,590 bytes, tool definitions 5,826, the envelope 305 and the message 50. This follow-up measures the serialized request only. It does not measure how often Astra finishes a task or how well it responds to corrections.

## Fixed here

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

## Not verified

- Real cache hits, token counts and the provider's prompt order. These need live requests.
- Whether the plan route accepts `prompt_cache_key`. Helix does not send it.
- Mac control capture on real windows. Only the simulated window checks ran, without Accessibility permission.
- Remote MCP servers. Helix lists a server's tools before each call. That takes about a millisecond locally and one more round trip for a remote server.
