# Helix memory

The service calls `init` in its schema transaction, then `collect` after commit and after deletions. Each `Memory` identifies a project, conversation and run. Chats in the same project can search each other’s archived messages, events, tool exchanges, shared command transcripts and research. The search scope is the project, including chats in it started with another account. A standalone chat has its own scope.

Search returns the text as recorded, including quoted tool output and any text attachment previews in messages. Files marked private, such as original uploads, retain their own visibility. Each chat and subagent keeps its own notes, revisions and model input. Another conversation’s text enters the current request only when the agent retrieves or quotes it. The `research` tool also saves the query, result and citations under a separate `source_id`, including when delegated.

## Provider input

Give every incoming item a stable key within the run. Record user messages and answers with `user` or `user_item` and events with `signal`. Once calls finish, pass the ordered provider output and its matching results to `exchange`. Missing, duplicate or extra results prevent insertion. Astra selects the exchanges, attachment bodies and completed job output to keep in the next `input()`. User instructions, corrections and event identities survive compaction.

The `memory` tool identifies eligible blocks with `hideable` in the index. For an `upload`, use the file source ID. A multi-file message keeps its original instructions, filenames and source IDs. For `job_output`, use the signal ID. The event retains the job ID, status, exit details, timestamps and transcript pointer. Use `show` to put a body back, or read selected lines from the archive. An `exchange` ID removes the entire turn from replay. Use an output ID from `plan` to replace one result with a marker while keeping its call, `call_id`, adjacent results, reasoning and assistant text.

On first open, Helix indexes earlier messages and job events in SQLite. It records an abbreviated version only for recognized service envelopes. This costs additional storage for the retained text and metadata. A fully omitted upload no longer requires decoding the original media on each call. Unrecognized formats replay intact. Upload keys include the message key and file position, such as `upload:{key}:{index}`. Queued uploads become searchable on intake. For text uploads use `Attachment {name} (source {id}):` followed by a newline and the content or its preview. Earlier labels remain readable.

Helix archives the original audio and video bytes as private files. Audio replays as an inline `input_audio` part. A video replays as a client `input_video_reference` whose `video_id` is the archive source ID. Use `{"op":"edit","show":["…"]}` to restore an omitted recording in the next request. Each native video call and its result belong to the same exchange. Hiding a video also removes its metadata and read calls with their results from replay. Other calls in the same exchange stay in order. The history byte count includes the entire exchange until you hide that exchange too. Search includes attachment labels and video requests. Encoded media stays out of searchable text.

| Operation | Input and effect |
| --- | --- |
| `index` | List accessible blocks, sizes, observation times, run IDs, selection, note and revision. Pass `next` as `before` to continue. |
| `plan` | List up to 16 eligible results in the current chat, newest first. Pass `next` as `before`. Supply `hide` instead to estimate a particular batch. Optional `steps` gives the expected number of future requests. |
| `search` | Supply a single-line `query`. Matches literal text by default. Add `"regex":true` to use ripgrep regular expressions. Returns up to eight matches per file with source, thread, run and line numbers. Pass `next` as `before` for older blocks. |
| `read` | Supply `id` and optional inclusive, one-based `start` and `end`. Defaults to 40 lines. A page stops at EOF or 500 lines and must fit in 64 KiB. The response includes the actual last line and a `next` cursor when more lines exist. |
| `recall` | Read a short UTF-8 excerpt from one source, even inside a long line. Supply `id`, an optional literal `query`, zero-based byte `offset` and a byte `limit` (default 2,048, maximum 32,768). A match at or after the offset gives `match_offset`. A miss returns empty text. Continue with `next` as `offset` and omit `query`. |
| `bytes` | Supply `id`, byte `offset` and optional `limit` up to 32 KiB for a base64 range, including binary attachments. |
| `image` | Supply an image or screenshot `id` to show the archived image to Astra. The service returns its source ID, MIME type and image bytes. |
| `edit` | Supply an optional `base` revision, `hide` and `show` eligible IDs, replacement `note` and ordered `evidence` objects with `id`, `start` and `end`. Select excerpts across permitted sources. |
| `history`, `undo`, `restore` | Inspect the revision log or a chosen `revision`. Undo or restore saves a new revision. |
| `compact` | On request, omit eligible payloads except `keep` IDs. Retain user instructions, event metadata, notes, selected source references and originals. This local fallback does not call a summarizer. Unlike it, the automatic step for a request that does not fit (`auto` in the history) only adds to what is hidden and keeps the newest exchanges. |
| `stats` | Compare this thread's `history_bytes_before_edits` and active `history_bytes` in serialized blocks. Both exclude separate notes, selected excerpts and tool definitions. Archive bytes cover all accessible sources. The service adds `last_request`, `run_usage`, `elapsed_seconds`, `active_jobs` and `active_agents`. |

For example, `{"op":"search","query":"(?i)latency [0-9]+ ms","regex":true}` looks across the accessible archive. Inspect a match with `{"op":"read","id":"…","start":12,"end":18}`.

`last_request` reports the most recent completed, single-attempt main input with usage in this run. Retry totals still count toward usage. It includes `input_tokens`, `cached_tokens`, `cache_share` (a fraction of input), `output_tokens`, the window size and its source. Missing readings are null. `run_usage` counts all reported tokens for this run, including separate research and title calls. `missing` flags incomplete totals. The window warning leaves up to 65,536 tokens or one eighth of the window, whichever is smaller. It does not initiate compaction. The local archive size is independent of token counts and plan limits.

Open **View → Working Memory** to read `memory.md` or switch to its Markdown source. Under **Versions**, you can read earlier notes without changing the model’s context. Editing the current notes saves a new version for the next request.

The `read`, `recall`, `bytes` and `image` operations also accept `source_id` in place of `id`. Optional tool fields accept `null` as an omitted value. To clear an existing note, supply an empty string. To clear the evidence selection, supply an empty array.

A requested edit validates the entire selection before publication. The service passes `checkout().path()` to a worker as `HELIX_CONTEXT_DIR`. It contains `memory.md` and a `context.json` with `base`, `hidden` and `evidence`. If the selection exceeds 256 KiB, `hidden` shows a read-only count. Edit the full set with the memory tool. The worker can still update notes and selected excerpts. Call `apply` only for a still-current, completed command. It rejects forged roles, stale revisions, links in the checkout, invalid sources and oversized edits. Notes are limited to 64 KiB. Ordered excerpts are limited to 64 entries and 128 KiB in total. Changed context prefixes may lose provider cache or encrypted reasoning reuse.

## Stable working notes

Following [OCM’s anchored notes](https://github.com/0FL01/OCM/blob/v0.2.2/docs/memory.md#note-projection), Helix inserts a note after the last complete history block at the time of the edit. Appending to a note leaves the earlier text in place and adds just the continuation at the next boundary. This lets the provider reuse a longer prefix, but puts older facts farther from the end of the request. Rewriting or shortening a note replaces its fragments with one current copy. Edits at the same boundary coalesce. After 128 fragments the newest fragment grows at the latest boundary. This never truncates the note.

The editor, file and revision history still show one complete note. Only sequence numbers and UTF-8 offsets go in the new nullable `memory_revisions.note_anchors` column. Undo and restore recover the saved placement. Hiding or showing a block preserves nearby note positions. A legacy revision, a note saved before the first block or a missing boundary after a rewind falls back to one trailing note. Selected sources still follow the history and are checked on every replay. Use `input_with_anchors(false)` to compare against the previous layout.

## Per-step feedback

After a tool exchange, the service records one reading such as `[Helix previous input 22000/400000, cache 90.0%]`. The input count includes cache hits and excludes the just-returned results. The reading remains attached to its exchange across restarts and later settings changes. Missing cache counts omit the percentage. Retries and unknown input counts produce no reading. These observations cost some extra input on later steps. Threshold reminders still flag the approaching reserve.

`memory stats` includes `last_edit` for the most recent measured change in this uninterrupted run, or null. It compares the old and new selection against the same memory history, before adding folders, guidance and temporary hints. It includes serialized byte counts, common prefix size, available output estimates and the provider's reported usage on the edited request. Computing these numbers requires a second replay only when the revision changes. The service saves counters and operation names in `context_samples` alongside the request ledger. Deleting a request removes its sample.

## Command previews

A successful Bash or Code Mode transcript up to 8 KiB stays complete even when a prompt word matches a line in the middle. Starting at 2 KiB, Helix can collapse a run of at least eight identical lines if the numbered result saves at least 512 bytes. Every distinct line stays visible.

For longer text Helix reserves space at both ends and ranks sections within the 8 KiB budget. A compiler or test diagnostic keeps its context, and a declaration or diff hunk matching the question or command outranks a plain text match. Later occurrences still count. Blank lines, new declarations and hunk headers split sections. Sections longer than about 1 KiB can split between lines. Previews may still omit relevant details. Use the [worker overrides](../worker/README.md) for the usual head and tail, or read the complete transcript by source ID. The archive always keeps the original bytes.

## Planning a batch

Helix implements the [CCM approach by Kiwunaka](https://github.com/Kiwunaka/codex-context-manager/blob/b1862768c137ebcb49b3198fe4523adb0c2e41e8/docs/design.md) in Rust using its own service, archive and revision history. [Command previews](../worker/README.md) are selected once on delivery. Subsequent changes to past results require an explicit edit.

1. Call `{"op":"plan"}`. Each row identifies a result with `id`, its tool and call, `source_id` for retrieval, `hidden` and potential `saved_bytes`. The preview covers the visible rows on the page. Ask and control receipts, failed commands and results too small to shrink are excluded from individual output selection.
2. Use the returned IDs in a dry run such as `{"op":"plan","hide":["o42.0","o42.1"],"steps":80}`. It returns an estimate without another page of results or a change to the revision.
3. If both outputs have served their purpose, use the latest revision as `base`, for example `{"op":"edit","base":3,"hide":["o42.0","o42.1"]}`. A single batch changes the prefix once. Use `{"op":"edit","base":4,"show":["o42.0"]}` to restore the original preview, or `{"op":"recall","id":"…","query":"queueBackoffDelay"}` with the source ID to consult the transcript. A whole turn omitted by `compact` can be restored by exchange ID or revision.

For a row with `image_source_ids`, hiding the output leaves the command, receipt, coordinates, text preview and source IDs in place. It omits all screenshots from that one screen or foreground Code Mode call. To inspect one again, use `{"op":"image","id":"…"}` with an ID from the list. Use `show` with the output ID to put all of them back. Only newly indexed captures have this option. The original images stay in the archive.

For a long run, `{"op":"edit","keep_screen_groups":2}` keeps the two newest visible screenshot groups in this run and omits the older pictures in one revision. Each eligible result counts once, even when Code Mode returned several frames. Use a nonnegative integer, including `0` to hide all eligible pictures from this run. Earlier runs, hidden results and future captures stay as they are. The reply reports `hidden_screen_groups` and `hidden_screen_images`. If nothing changed, `undo` still targets the last change. You can supply `base` for a revision check. Send `hide`, `show`, `note` or `evidence` in a separate edit.

The preview counts bytes removed after replacements. Its `calibration` reports how those savings translate to tokens. Helix compares adjacent single-attempt model requests among the last 17 in this run and task revision. A memory revision change, missing measurement, retry or hosted search breaks the pair. The service records approximate text bytes and image counts in `context_samples` during its normal size check. It skips fixture usage and requests with other data URLs. No extra model call is needed.

- For text, Helix uses the median bytes per added token when image count stays constant, weighted by byte growth so small tool receipts do not outweigh large reports. For screenshots it estimates the median tokens per new image after subtracting estimated text growth. Each needs at least three positive observations. Until then the defaults are four bytes per token and 1,000 tokens per image. A screenshot’s encoded size does not determine its token cost.
- `prefix_reuse` divides total cached tokens by total previous input, capping each hit at the previous input. Until there are three pairs with known cache usage the planner assumes a warm prefix. The ratio is a proxy for future reuse, including any fixed system and tool prefix.
- Let S be saved tokens, L the retained tokens from the earliest change onward, p the measured reuse fraction and R the illustrative cold-to-warm input ratio from [Usage Details](../../src/usage.rs) (20 if unavailable). The expected lost hits are `round(p × L)`. Saving one token avoids `p + (1 − p) × R` warm-token units per request. `break_even_requests` divides the lost hits times `R − 1` by the saving per request, rounded up to at least one. The cold case loses the whole retained input. Both estimates assume similar replies and no compaction. Only the provider reports cache hits. These comparisons cannot measure subscription charges or change the emergency compaction threshold.

For successful text jobs the plan lists the completion event, leaving its job ID, status and transcript pointer in replay when hidden. Queued jobs remain visible when selecting individual results. Existing projections retain their IDs. `pays_off_before_reserve` compares the estimated break-even with the forecast. With `steps` supplied, `pays_off_in_steps` stays false if the task is too short and is unknown if a positive estimate would require reaching or passing the projected reserve.

The service estimates growth from the median of at least four positive differences among the last 17 completed single-attempt model inputs in this conversation for the same account and model. Child runs have separate samples. The estimate stops at the window reserve. Reminders follow the 150, 200, 230, 300 and 330 thousand token milestones scaled to the window from a 350 thousand token reference. The reserve warning remains active near the limit. These messages follow replay so the fixed instructions stay stable.

## Automatic recall

For the first request after a new user message, Helix looks for exact quoted phrases and identifiers such as `retryDelay` and `retry_delay` in shortened Bash and Code Mode results, including completed background jobs. The query comes from the latest message text. Attachments and Ask replies do not supply query terms. Results already present in a preview need no lookup. Hidden outputs, other chats and agent threads stay outside this automatic search.

To limit latency, Helix considers up to eight terms and checks up to 48 recent transcripts fitting a 16 MiB total. Matching is case-sensitive and respects identifier boundaries. Up to four short excerpts (384 bytes each) arrive as historical data with source IDs, observation times and byte offsets. They can be stale. The service verifies each transcript off the database lock and drops pending excerpts if the context changes. The hint is transient. It never edits notes or rewrites earlier calls. For missing details or larger logs use `search`, `read` or `recall` directly.

## Reading during a run

The service passes descendant and ancestor run IDs through `Memory::with_family`. It resolves them from the stored task tree for each read and again before delivery. A parent can read files produced by its descendants, including scheduled output, screenshots and MCP stderr. Children can search and read sources from ancestor runs in the same conversation. They cannot edit another agent’s memory or read a sibling’s private sources. Search uses the archived text representation. Encrypted reasoning stays in provider replay.

Resolve the current owner and call `prepare_read`, `prepare_source` or `prepare_command` while holding the database lock. These methods fetch metadata only. Release the lock, run `ReadPlan::execute_with_search_wait` on a blocking worker, then reacquire the lock and check the run again. The service wakes on ripgrep exit, cancellation or timeout. Standalone callers that have only a cancellation predicate can use `ReadPlan::execute`. `ReadResult::finish` verifies that each scanned source remains accessible. A full command is read and verified in one pass.

For a client video call, `prepare_video` accepts only a video attached to the current conversation, including earlier runs. The service calls `VideoPlan::video_path` on a blocking worker to verify the archived bytes before opening them in the local decoder. Each read verifies the entire file, even for a short segment.

Helix looks for `rg` in the app bundle, then on the service’s `PATH`, then in `/opt/homebrew/bin` and `/usr/local/bin`. Search considers up to 480 text sources or 128 MiB at a time. A larger single file gets its own page. Each batch of up to 48 files uses a separate `rg` process with a 30-second timeout. Cancellation or timeout stops the process group and reaps the child. File verification and search run without the database lock.

## Storage and recovery

On first open, the service indexes existing exchanges in `memory_views` inside the startup transaction. This takes time and extra disk space proportional to history. Large outputs can replay from a reduced copy. When that copy would duplicate an image, Helix stores replacement strings only. The original blocks and transcript files remain unchanged.

For new uploads and tool images, Helix replaces the inline data URL in `memory_blocks.items` with a source ID and MIME type only when the archive has matching bytes in the same project, chat and run. This includes browser and Mac captures and images printed by Code Mode. Existing inline rows replay unchanged. Unrecognized or unmatched images remain inline. The projection still measures the complete serialized input, so a smaller database by itself saves no model tokens.

The `memory_images` index lets the service load visible images outside the writer lock before inbox intake. Replay checks ownership and verifies the file against its saved digest before rebuilding the data URL. A missing or altered file produces a visible text marker with the source ID in place of the image. Restoring the original file makes it available on the next request. Text search and deferred search-copy recovery need no image bytes.

The [version 6 service migration](../../src/migration_006_archive.sql) retains existing source IDs and file sharing. It indexes earlier lead chat records for cross-chat search when the run’s workspace matches the current project and there is no recorded move boundary. The upgrade rewrites the archive metadata table inside the startup transaction. Large histories can take longer to open and temporarily need extra disk space.

The private app data directory holds file-backed evidence, SQLite replay data and revisions, and per-command working copies. Snapshot uploads with `archive_bytes`. For a running service, `reserve_file` captures the owner and database identity under the writer lock. Move the slot to a blocking thread for `copy` or `binary`. It creates, syncs and closes the files there. Attach the copy with `finish` inside the result transaction. Use `FileSlot::unowned` for a file whose run is created in that transaction. `preview` reads the staged head and tail. Collection skips live copies by ID. A store-specific ticket survives a crash so startup can remove uncommitted copies. `stream` copies from a reader and stops on request. For a message that waits for its run, `hold` keeps the copy outside history and `adopt` later records it without another copy. Deleting the `memory_held` row and listing the ID in `memory_unlink` releases it. Keep the original spool until commit. The synchronous `archive_file` path remains available for startup recovery. Linked input files are copied from their regular file targets. Use `image` to reopen a PNG, JPEG, GIF or WebP snapshot up to 12 MiB. A SHA-256 check detects damage to stored files.

The archive keeps the original transcript and attachment bytes. Messages and notes retain their text during replay, including code and variable names. A command that prints private data can put it in history and future requests to Astra. Keep Helix OAuth credentials in Keychain and out of command environments and logs at the source. The `redacted` flag still identifies records filtered by older versions. Their missing text cannot be recovered from the archive.

The service assigns IDs to messages, assignments and events without creating any files in the transaction. A blocking worker creates and syncs the search copies after commit and acknowledges each batch together. It serializes file publication with removal, dropping the database lock for disk operations. An immediate read verifies text directly from the replay items. Searches give ripgrep a disposable copy under a separate name so a late read can never recreate a deleted source. The transaction records pending IDs alongside the complete replay items. On restart the service rebuilds only pending copies, checks the original digest and syncs them before clearing the IDs. Attachments and other file-only sources still require a durable copy before publication. The service prepares large commands, long agent answers and research reports on a blocking worker before committing their events. When an older run resumes, it converts any queued attachment bodies from SQLite to private held copies before intake.

A database-specific staging ticket covers writes inside a larger service transaction. Rollback immediately removes discoverability. The next collection removes incomplete writes and settles committed deletions. A missing or changed source cannot become a new selected excerpt. Previously selected unavailable sources are marked as such during replay. Explicit thread or project deletion revokes access before file removal. Existing quotations in separate conversations are independent records.

## Moving a conversation

The service calls `reassign_thread` for the completed chat and each child in one transaction. Standalone conversations use `chat:<thread_uuid>` as the group's scope. A move preserves the chat's messages, notes, attachments, saved views and original source IDs. Previously shared sources lose project-wide visibility even if the chat moves back. Subsequent messages in a linked chat enter the new project’s archive. An existing chat at the destination with the same thread key blocks the move.

A revision boundary records which selections predate the move. The original revisions keep the IDs of external sources for provenance. The memory index and revision details list retired links under `unavailable`. Restoring an earlier revision recovers its notes, hidden payloads and local excerpts. It cannot restore the old project's access or reactivate external selections, even after a return to that project. Use a new edit to select a source that the current workspace permits. Other chats that referenced a moved file can still revise their own notes. Existing quotations in actual messages or notes stay with the chat that recorded them.

## Reproduce the local checks

Search needs `rg` on the path. [Install it or use the copy that the build compiles](../../docs/progress.md#reproduce).

```sh
cargo test -p helix-memory -j 2
cargo clippy -p helix-memory --all-targets -j 2 -- -D warnings
```

The tests use local SQLite databases to check replay, restart, rollback and project isolation. For results from a separate evaluation account, see the [live context measurements](../../docs/context-benchmark.md).
