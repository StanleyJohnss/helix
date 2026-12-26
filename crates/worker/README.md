# Local tools on macOS

The Rust service calls `Worker::with_private_root`, then `execute_with_tools`. The service owns durable jobs, recovery, output history and cancellation. The model supplies only tool arguments. The service supplies the job ID, canonical project path, a fresh private spool path, a cancellation token and the Code Mode tool dispatcher. Standalone worker callers can use `execute` for local operations. Version history and fork IDs require the service. Install the `helix-worker` binary next to the service. The packaged app also puts its independent copy of `rg` there.

## Operations

Call `help` with `{"name":"workspace","topic":"code"}` for a Code Mode example and job behavior. Omit `topic` for the full reference. A foreground call returns a result with fields such as `ok`, `exit_code`, `preview` and `source_id`. Use `memory` with `{"op":"read","source_id":"ID"}` to read omitted output.

| Operation | Arguments and behavior |
|---|---|
| `bash` | `command`, optional `stdin` and `interactive`. Helix finds Bash on `PATH` and starts it with `-e -o pipefail` in the project. Send later input through `jobs` with `job`, `stdin` and optional `eof`. `signal` accepts `INT`, `TERM` or `KILL`. Stdin is a pipe. |
| `code` | `script` is a JavaScript async function body in QuickJS. `bash(command)` returns combined text. `patch(diff)` returns an edit summary. `tool(name, args)` calls a Helix tool in the same run. Use `print(value)` or `return`. Use `bash()` for installed programs such as Node.js. |
| `patch` | `patch` is a unified diff for one existing UTF-8 project file. Supply `--- a/path` and `+++ b/path`. Each hunk must still match at its old location. Atomic replacement follows a symbolic link to its target and preserves basic permission bits. Other hard links keep the original file. Extended attributes and ACLs may change. |
| `image` | `path` names a PNG, JPEG, WebP or GIF up to 12 MiB. Helix decodes the image in the foreground and returns the original bytes, dimensions and MIME type. |
| `wait_file` | `path` names a regular file. The file and its parent directory can appear after registration. Two matching observations 250 ms apart report readiness. A writer that pauses longer can appear finished. Prefer a final rename by the producer. |

All five operations accept an optional `fork` ID. The service selects the corresponding directory before launch. Local Code Mode helpers and nested calls, including extensions, inherit that directory. A nested workspace call can select another fork. The `jobs` list retains each job’s fork after completion.

For `image` and `wait_file`, use a project path or a run file such as `$HELIX_SCRATCH/plot.png`. With Protected Mode off, you can also reach other files through absolute paths, `..`, `$TMPDIR/plot.png`, `~/Desktop/plot.png` or `$HOME/Desktop/plot.png`. Helix expands these directory prefixes without interpreting filenames as shell commands. It resolves links and checks the destination before reading.

Use `background: true` to create a separate service job. Interactive Bash and `wait_file` always start jobs. With the returned `job` ID, call `wait` with `{"for":"job:ID"}` to resume on completion. Use `jobs` with `{"job":"ID"}` to retrieve a result later. A shell process detached with `&` cannot be relied on after that job ends.

Set `timeout_secs` to a positive integer to request a wall-clock timeout. Without one, a command can run until it finishes, fails or is cancelled. Optional JSON fields set to `null` behave like omitted fields. When provided, `HELIX_CONTEXT_DIR` contains the current checkout of `memory.md` and `context.json`. The service validates and versions edits separately.

For a temporary project containing `sample.txt` with one line `old`, compare a patch followed by a separate check with this single Code Mode call.

```json
{
  "op": "code",
  "script": "patch('--- a/sample.txt\\n+++ b/sample.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n'); return bash('cat sample.txt').trim()"
}
```

A failed check leaves any already completed edit in place. Read back the result before deciding whether to retry.

## Snapshots and forks

For a project with linked folders, pass the exact `folder` value from the task’s folder list to `workspace` for Bash, Code Mode, patch, image, wait_file or fetch. The service resolves it to that task’s working directory for the folder, including in protected mode and background jobs. Nested calls inherit the selection. Linked folders are shared across agents and remain separate from snapshots and forks, which cover the primary folder.

Use these operations through `workspace` or `tool("workspace", args)`. The service saves a baseline on demand before a command, edit, extension operation, delegation or request for workspace history. A conversation alone does not scan the project. For projects under review, history and merges operate on the working copy. Applying changes to the original still requires Review Changes. The baseline includes the owner's uncommitted and untracked sources. The private Git store requires `/usr/bin/git`. It records actual bytes, symlink targets and executable bits. Project branches, commits and the index stay unchanged.

| Operation | Action | Fields and result |
|---|---|---|
| `snapshot` | `create` | Optional `fork`, `label`, `parent` and any JSON `metadata`. The parent defaults to the current base or latest version in that context. Returns `id`, `parent`, `changed_files`, `insertions`, `deletions` and `skipped_large_files`. |
| `snapshot` | `list` | Returns `baseline` and the project's `snapshots` in creation order. Pass `format: "tree"` for depth-first `tree` rows with `depth` and child IDs in `children`. Filter by `fork` or include the full metadata with `metadata: true`. |
| `snapshot` | `diff` | Compare `from` and `to` snapshot IDs or pass `fork` for a live comparison with its base. |
| `snapshot` | `restore` | Pass `id` and `mode: "fork"` for a new copy. The default `mode: "project"` merges into the main project. |
| `snapshot` | `pin`, `metadata` | Pass `id` and `pinned: true` or `false` to change retention. With `action: "metadata"`, object keys update at the top level. Other JSON values replace the previous metadata. |
| `fork` | `create` | Copy the current directory or supply a snapshot or fork ID in `from`. Returns `fork`, `path` and `base_snapshot`. |
| `fork` | `list` | Inspect `forks`, including owner `run`, optional `agent`, status, base and `size_bytes`. Allocated sizes include blocks shared on APFS. |
| `fork` | `diff` | Compare `fork` to its base, or `from` to `to` using two fork IDs. |
| `fork` | `apply`, `discard` | Apply clean changes from `fork` to the main project. Discard removes that working copy once all its agents and jobs have stopped. |

Both diff operations accept `format: "summary"` (default) or `"patch"`. Use `files: ["src/main.rs"]` for a selection in diff or apply. The service excludes `.git`, paths matched by project `.gitignore` files, `target`, `node_modules`, `.venv`, `venv`, `.build`, `DerivedData` and `__pycache__` directories. It reports untracked binaries larger than 5 MiB separately. To detect binary data it checks the first 8 KiB for NUL or invalid UTF-8. Snapshots and forks are disabled for the home directory and filesystem root.

The source tree and Helix data must be on the same APFS volume. The native `clonefile` copy includes dependencies, caches and local settings. Creating a fork from history overlays the chosen sources on that copy. Absolute paths and links can still reach outside it. Use `agent` with `workspace: "fork"` or `workspace: {mode: "fork", from: id}` to run a subagent there. Wait for `child:ID` to get `result_snapshot` and the changes from `base_snapshot`.

```js
const ws = args => tool("workspace", args);
const trials = ws({op: "snapshot", action: "list", format: "json", metadata: true});
const best = trials.snapshots.filter(s => s.metadata?.passed && Number.isFinite(s.metadata.ms))
  .sort((a, b) => a.metadata.ms - b.metadata.ms)[0];
if (!best) return "No passing trial";
const copy = ws({op: "fork", action: "create", from: best.id});
const check = ws({op: "bash", fork: copy.fork, command: "cargo test"});
return ws({op: "snapshot", action: "create", fork: copy.fork,
  label: "recheck", metadata: {passed: check.ok, trial: best.id}});
```

Before a project restore or apply, Helix saves a `safety_snapshot`. A three-way merge preserves independent owner edits and leaves conflicted files untouched. Inspect `files`, `conflicts`, `excluded`, `preserved`, `errors` and `head_changed`. Other files may already have changed. Restore the safety ID to undo. The merge base for a restore includes foreground command edits since the last project snapshot. Changes observed during one foreground command cannot be attributed to individual writers. Background edits stay on the live side until explicitly captured. Use forks for concurrent work and explicit snapshots for comparison points.

Daily cleanup skips projects with open work. After 30 days of inactivity, unpinned snapshots and completed forks can expire. Pinning a fork snapshot or its base also keeps that fork out of automatic cleanup. See [service recovery](../../docs/runtime.md#snapshots-and-forks).

## Helix tools in Code Mode

`tool(name, args = {})` runs one Helix function synchronously and returns its JSON result. In a foreground script, an object reply with `_user_message_pending: true` means a new message is waiting. Return when it is safe to let Astra read it. Pass the same arguments as in a direct call, including an optional `status` for the activity feed. For example, with Protected Mode off, `tool("help", {name: "screen", topic: "mac"})` returns the Mac controls. To work on several tasks at once, start background jobs or agents and keep their IDs.

```js
const stats = tool("memory", {op: "stats"});
return {
  cached: stats.last_request.cached_tokens,
  jobs: tool("jobs").jobs
};
```

The service checks the current task, revision and accounts before dispatch. Each call appears in activity and has its own operation ID. The model receives what the script prints or returns. A dispatch failure or a failed `bash()` or `patch()` throws. Check structured results such as `ok: false`, `retry_allowed: false` and `error` before taking another action. If a call reports an unknown outcome, use `error.operation_id` to check the original operation before retrying. A later exception cannot undo a completed action.

When a later action depends on an earlier one, use `screen(args)` in Code Mode. It returns the usual screen result on success. A refusal, an unknown outcome or a wait for the interface throws before the next step. An uncaught exception stops the script. If you catch it, inspect `error.result` for the original reply and `error.operation_id` for the operation. Check the actual state before retrying an uncertain action. Use `tool("screen", args)` for scripts that handle structured replies themselves.

To show Astra a screen capture, print or return the original result in a foreground Code Mode call. For example, `return screen({surface: "browser", action: "snapshot", tab})` sends the picture and its crop and scale. You can also return an object such as `{before, after}` containing two results. Helix attaches each printed capture once, in order, and keeps its `source_id` in `frames`. Unprinted captures stay in the archive. Scripts can still read `image_base64`. Explicit `JSON.stringify`, background jobs and nested workspace calls return text.

For short pauses between observations, `sleep(ms)` blocks just the script. The worker also supports `Atomics.wait`. Neither holds the screen controls between calls. The worker still occupies a command slot, so use the service’s `wait` tool for longer waits. Stop cancels a sleeping worker as usual.

```js
const target = {surface: "mac", bundle: "com.apple.TextEdit"};
screen({...target, action: "focus"});
return screen({...target, action: "read"});
```

The local `bash()` helper returns a string. For example, `bash('cat "$HELIX_SCRATCH/report.txt"')` reads the file even when its directory contains spaces. The separate `tool("workspace", {op: "bash", command})` call returns an object with a `preview` field for foreground output.

Each lead can have four unfinished subagents by default. `tool("config", {})` shows the current `max_subagents` setting. Queued, running, waiting and paused subagents count across restarts. Lowering the limit leaves existing work intact. Zero blocks new delegations. At capacity, use `tool("wait", {for: "child"})` to wait for a slot. All chats share the service’s eight running tasks and five concurrent model requests, so additional work may queue.

In a foreground script, `tool("wait", {for: "job:" + id})` returns a receipt immediately and schedules the chat's wait at the end of the turn. Return the receipt when the script has finished its other work. In a background script, the same call suspends that script until the requested event or deadline. It reports `resumed_by` and, for an event, `source`. The script follows events from its launch in order. The chat keeps its own wait and inbox. A notification about an answer conveys no choice or permission.

If a background `screen` call reports `executed: false` and `waiting_for: "interface"`, use `tool("wait", {for: "interface"})` to wait for the Helix window to reconnect. Check the target again before sending input.

QuickJS and the service exchange JSON on a private socket pair. The worker keeps the channel out of shell subprocesses. A suspended script releases its process and CPU slots while the service handles its call, including nested Code Mode. Stop and timeout propagate through outstanding calls. Jobs launched with `background: true` belong to the run and receive their own job IDs.

Use `bash()` to inspect edits staged in the current `$HELIX_CONTEXT_DIR` before the script returns. `tool("memory", args)` works directly with saved versions. Changing both in one script can leave the checkout out of date. In that case the final `memory_error` reports the conflict and the saved version stays intact.

## Downloads

With Protected Mode on, Bash runs offline. For Rust dependencies, use `{"op":"fetch","tool":"cargo"}`. Helix checks the manifests, requests approval when needed and fetches from crates.io without running project code. Set `update: true` only when locked versions need to change. Build and test offline.

With Protected Mode off, use an ordinary command for a long download. Query parameters and redirects follow the HTTP client's rules. Ordinary shell rules apply to output paths and overwrites.

```json
{"op":"bash","command":"curl -fL -o report.csv 'https://example.org/report.csv?year=2026'","background":true}
```

## Temporary files

Use `$HELIX_SCRATCH` for a run's private directory at `~/.helix/scratch/<UUID>`. Bash and Code Mode jobs in that run share it across service restarts. A subagent or a later run in the same chat gets a different directory. Commands still start in the project, so explicitly writing a relative file creates a project file.

```bash
work=$(mktemp -d "$HELIX_SCRATCH/helix-XXXXXXXX")
printf 'temporary data\n' > "$work/input.txt"
```

In Protected Mode, each job has a private `$TMPDIR` that disappears on exit. Otherwise, `$TMPDIR` keeps the normal temporary path from the environment, with `/tmp` as a fallback. Helix leaves cleanup of that directory to the tools and macOS.

Keep deliverables in the project. At startup and once an hour, the service deletes scratch directories for runs that finished at least 30 days ago. This check runs without a model call or a Mac wake request. Existing runs keep any directories allocated under the service data folder before the update, with the same retention period. Paused, waiting, active and leased work stays in place. Cleanup uses the registered directory's filesystem identity and skips unrecognized or replaced folders. Links inside temporary data are removed without following their targets. This policy does not apply to project files, chat history, evidence, attachments or artifacts.

## Process environment

Protected Mode confines jobs to the project and temporary storage, with read access to system and developer tools. Git metadata and `$HELIX_CONTEXT_DIR` are read-only. Use the `memory` tool for notes. MCP is unavailable.

The following environment applies with Protected Mode off. Bash, Code Mode and stdio MCP servers run as the current macOS user. They have ordinary network, proxy and filesystem access, including Git metadata, dotfiles and linked files. A project selects the starting directory. Shell commands can also access files elsewhere on the Mac. Subagents share the caller’s directory by default. Choose a fork for independent edits. A standalone chat starts in its own `chats/<UUID>/workspace` folder.

The first shell or MCP launch in the production service reads exported variables once from an interactive login shell in the user's home. Login shell exports take precedence over launchd defaults, including proxy and locale settings. PATH preserves custom prefixes and adds missing Cargo and Homebrew directories before `/usr/bin` and `/bin`. It retains inherited paths and uses the bundled ripgrep directory as a final fallback. Each Bash command uses that environment without rerunning startup files. Restart the service to pick up profile changes. If the shell fails or takes more than ten seconds, Helix uses the inherited environment and fallback paths. Shell aliases and functions local to another terminal session need to be defined in the command itself.

Bash, Code Mode and stdio MCP servers start with umask `022`. Ordinary files default to `0644` and directories to `0755` unless a tool requests stricter permissions. The service keeps umask `077` for its private data.

Helix keeps its own OAuth credentials in Keychain. The launcher closes inherited service descriptors and removes the one-time update handshake from tool environments. Avoid printing private data. Command output flows unchanged to a private file with an 8 KiB preview. Code Mode holds the result of each nested Bash call in memory, so direct large downloads to files. Helix stops jobs whose output exceeds 128 MiB. Interactive input uses a queue of eight and a three-second delivery deadline. A timed-out write may leave partial input.

For successful Bash and Code Mode calls, Helix can send a numbered excerpt to the model. Above 8 KiB, it selects the first and last eight lines, changes after runs of identical lines, recognized diagnostics and matches from the latest user message or assignment and the command. It includes one line on either side of a match. At 2–8 KiB it only shortens repetitive output or output with a match in the middle. The excerpt must save at least 512 bytes. It may miss relevant lines.

Selection runs while copying the transcript and costs CPU for large text files. Failed commands, binary output, oversized lines and selections that do not fit keep the usual preview. The timeline and nested `tool()` calls also retain that preview. The model’s copy stays fixed on replay.

Add `# CCM_FULL` to a Bash command or `// CCM_FULL` to a Code Mode script to keep the usual head and tail. This respects the existing preview limit. Use [memory read or recall](../memory/README.md#planning-a-batch) with the returned `source_id` to check the original.

The project picker and patch helper exclude the app, update channel and service database as direct targets. These checks do not constrain arbitrary Bash commands. Each job has a process group. The helper monitors the service and the service stops the group before reaping its leader. Cancellation never uses a PID loaded from disk. A process that creates its own session can outlive the job. On completion, timeout or cancellation, Helix saves the output already in the pipes and closes its read ends without waiting for detached writers.

## Verification

Run `cargo test -p helix-worker` and `cargo clippy -p helix-worker --all-targets -- -D warnings` on macOS. The tests use temporary projects and real processes. They cover Bash and Git, Code Mode downloading from a local redirect with query parameters, patching linked files, scratch sharing, descriptor handling, process cancellation, standalone chats and direct installation path checks in a temporary app layout. After `scripts/build.sh --fixture`, run `/usr/bin/python3 -B scripts/recovery.py` for service callbacks, nested cancellation, background waits, the simulated lost Gmail receipt and two simultaneous APFS agents selected from Code Mode.
