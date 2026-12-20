# Helix memory

The Rust service calls `init` in its schema transaction, then `collect` after commit and after deletions. It constructs a `Memory` from the authenticated project, thread and run. Each child uses its own thread key while working with the same project files as its parent. Only the service can mark a transcript as shared within a project. Provider exchanges, messages, notes, uploaded attachments and private outputs stay in their thread.

## Provider input

Give every incoming item a stable key within the run. Record user instructions and answers with `user` or `user_item`. Record external observations with `signal`. User text, corrections, answers, approvals and event identities stay in the request. Supply the complete ordered provider output and all matching function results to `exchange` once, after the service resolves outstanding calls. A missing, duplicate or extraneous result prevents insertion. The model can omit whole exchanges, individual upload bodies and completed job output from subsequent `input()` calls. Provider reasoning items remain opaque to archive tools.

The `memory` tool identifies eligible blocks with `hideable` in the index. For an `upload`, use the file source ID. A multi-file message keeps its original instructions, filenames and source IDs. For `job_output`, use the signal ID. The event retains the job ID, status, exit details, timestamps and transcript pointer. Use `show` to put a body back, or read selected lines from the archive. For an `exchange`, use its block ID. Each call and its result travel together.

On first open, Helix indexes earlier messages and job events in SQLite. It records an abbreviated version only for recognized service envelopes. This costs additional storage for the retained text and metadata. A fully omitted upload no longer requires decoding the original image on each call. Unrecognized formats replay intact. Keep the `file:{i}` upload keys. For text uploads, use `Attachment {name} (source {id}):` followed by a newline and the content. Earlier labels remain readable. Child assignments list optional starting files in the shared workspace.

| Operation | Input and effect |
| --- | --- |
| `index` | List accessible blocks, sizes, observation times, run IDs, selection, note and revision. Pass `next` as `before` to continue. |
| `search` | Supply a literal single-line `query`. Uses the bundled ripgrep or Homebrew's arm64 binary in development. Searches explicit, authorized text files. Returns at most eight matches per file with line numbers and a continuation cursor for older blocks. |
| `read` | Supply `id` and optional inclusive, one-based `start` and `end`. Defaults to 40 lines. Maximum 500 lines and 64 KiB. |
| `bytes` | Supply `id`, byte `offset` and optional `limit` up to 32 KiB for a base64 range, including binary attachments. |
| `edit` | Supply an optional `base` revision, `hide` and `show` eligible IDs, replacement `note` and ordered `evidence` objects with `id`, `start` and `end`. Select excerpts across permitted sources. |
| `history`, `undo`, `restore` | Inspect the revision log or a chosen `revision`. Undo or restore saves a new revision. |
| `compact` | On request, omit eligible payloads except `keep` IDs. Retain user instructions, event metadata, notes, selected source references and originals. This local fallback does not call a summarizer. |
| `stats` | Count accessible archive bytes, active history bytes and hidden payloads. These byte counts do not estimate token usage. |

A requested edit validates the entire selection before publication. The service can pass an isolated `checkout().path()` to a worker as `HELIX_CONTEXT_DIR`. It contains `memory.md` and a `context.json` with `base`, `hidden` and `evidence`. If the selection exceeds 256 KiB, `hidden` shows a read-only count. Edit the full set with the memory tool. The worker can still update notes and selected excerpts. Call `apply` only for a still-current, completed command. It rejects forged roles, stale revisions, links, invalid sources and oversized edits. Notes are limited to 64 KiB. Ordered excerpts are limited to 64 entries and 128 KiB in total. Changed context prefixes may lose provider cache or encrypted reasoning reuse. No expiration heuristic silently drops old evidence.

## Storage and recovery

The private app data directory holds file-backed evidence, SQLite replay data and revisions, and per-command working copies. Snapshot uploads with `archive_bytes`. Use `archive_file` for a completed worker transcript, then `preview` for the head and tail. Linked input files are copied from their regular file targets. Use `image` to reopen a PNG, JPEG, GIF or WebP snapshot up to 12 MiB. A SHA-256 check detects damage to stored files.

The archive keeps the original transcript and attachment bytes. Messages and notes retain their text during replay, including code and variable names. A command that prints private data can put it in history and future requests to Astra. Keep Helix OAuth credentials in Keychain and out of command environments and logs at the source. The `redacted` flag still identifies records filtered by older versions. Their missing text cannot be recovered from the archive.

A database-specific staging ticket covers writes inside a larger service transaction. Rollback immediately removes discoverability. The next collection removes incomplete writes and settles committed deletions. A missing or changed source cannot become a new selected excerpt. Previously selected unavailable sources are marked as such during replay. Explicit thread or project deletion revokes access before file removal. Existing quotations in separate conversations are independent records.

## Moving a conversation

The service calls `reassign_thread` for the completed chat and each child in one transaction. Standalone conversations use `chat:<thread_uuid>` as the group's scope. A move preserves the chat's messages, notes, attachments, saved views and original source IDs. Every previously shared output becomes private to its source thread. Moving back leaves those files private. An existing chat at the destination with the same thread key blocks the move.

A revision boundary records which selections predate the move. The original revisions keep the IDs of external sources for provenance. The memory index and revision details list retired links under `unavailable`. Restoring an earlier revision recovers its notes, hidden payloads and local excerpts. It cannot restore the old project's access or reactivate external selections, even after a return to that project. Use a new edit to select a source that the current workspace permits. Other chats that referenced a moved file can still revise their own notes. Existing quotations in actual messages or notes stay with the chat that recorded them.

## Reproduce the local checks

```sh
cargo test -p helix-memory -j 2
cargo clippy -p helix-memory --all-targets -j 2 -- -D warnings
cargo run -p helix-memory --example memory_experiment -j 2
```

The experiment creates a 22,001-line log, removes the input file, records 120 independent exchanges, changes the reading from 3 to 11, corrects an early hypothesis, closes SQLite and reopens it. All three runs retain the public API constraint and correction. The fixture rereads the changed file. Compact-only input lacks the multiplier and yields no answer. Archive search and a line read recover 17 and compute 187. A selected excerpt and a reverted note retain the same evidence with zero retrieval calls after restart.

**Verified locally.** SQLite, files, replay and ripgrep are real. The experiment scripts the selection, parsing and calculation. It measures evidence availability. Astra's judgment, native compaction, cache behavior and subscription cost require separate live checks.
