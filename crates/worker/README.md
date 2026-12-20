# Local tools on macOS

The Rust service calls `Worker::with_private_root`, then `execute_with_tools`. The service owns durable jobs, recovery, output history and cancellation. The model supplies only tool arguments. The service supplies the job ID, canonical project path, a fresh private spool path, a cancellation token and the Code Mode tool dispatcher. Standalone worker callers can still use `execute` for local operations. Install the `helix-worker` binary next to the service. The packaged app also puts its independent copy of `rg` there.

## Operations

| Operation | Arguments and behavior |
|---|---|
| `bash` | `command`, optional `stdin` and `interactive`. Helix finds Bash on `PATH` and starts it with `-e -o pipefail` in the project. Send later input through `jobs` with `job`, `stdin` and optional `eof`. `signal` accepts `INT`, `TERM` or `KILL`. Stdin is a pipe. |
| `code` | `script` is a JavaScript async function body in QuickJS. `bash(command)` returns combined text. `patch(diff)` returns an edit summary. `tool(name, args)` calls a Helix tool in the same run. Use `print(value)` or `return`. Call network clients, Node.js or other installed programs through `bash()`. |
| `patch` | `patch` is a unified diff for one existing UTF-8 project file. Supply `--- a/path` and `+++ b/path`. Each hunk must still match at its old location. Atomic replacement follows a symbolic link to its target and preserves basic permission bits. Other hard links keep the original file. Extended attributes and ACLs may change. |
| `image` | `path` names a PNG, JPEG, WebP or GIF up to 12 MiB. Decode under limits before returning the original bytes, dimensions and MIME type. |
| `wait_file` | `path` names a regular file. The file and its parent directory can appear after registration. Two matching observations 250 ms apart report readiness. A writer that pauses longer can appear finished. Prefer a final rename by the producer. |

`image` and `wait_file` accept absolute paths and paths relative to the project, including `..`. Use `$HELIX_SCRATCH/plot.png` for a run's private file, `$TMPDIR/plot.png` for an ordinary temporary file and `~/Desktop/plot.png` or `$HOME/Desktop/plot.png` for a file on the Desktop. Helix expands these directory prefixes without interpreting filenames as shell commands. It resolves links and checks the destination before reading.

Use `background: true` to create a separate service job. A shell process detached with `&` cannot be relied on after that job ends. Set `timeout_secs` to a positive integer to request a wall-clock timeout. Without one, a command can run until it finishes, fails or is cancelled. Optional JSON fields set to `null` behave like omitted fields. When provided, `HELIX_CONTEXT_DIR` contains the current checkout of `memory.md` and `context.json`. The service validates and versions edits separately.

For a temporary project containing `sample.txt` with one line `old`, compare a patch followed by a separate check with this single Code Mode call.

```json
{
  "op": "code",
  "script": "patch('--- a/sample.txt\\n+++ b/sample.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n'); return bash('cat sample.txt').trim()"
}
```

A failed check leaves any already completed edit in place. Read back the result before deciding whether to retry.

## Helix tools in Code Mode

`tool(name, args = {})` runs one Helix function synchronously and returns its JSON result. Pass the same arguments as in a direct call, including an optional `status` for the activity feed. Use `tool("help", {name: "screen"})` for a tool's fields. To work on several tasks at once, start background jobs or agents and keep their IDs.

```js
const stats = tool("memory", {op: "stats"});
const catalog = tool("extensions", {op: "catalog"});
return {
  cached: stats.last_request.cached_tokens,
  jobs: tool("jobs").jobs,
  servers: catalog.servers
};
```

The service checks the current task, revision and accounts before dispatch. Each call appears in activity and has its own operation ID. The model receives what the script prints or returns. A dispatch failure or a failed `bash()` or `patch()` throws. Check structured results such as `ok: false`, `retry_allowed: false` and `error` before taking another action. If a call reports an unknown outcome, use `error.operation_id` to check the original operation before retrying. A later exception cannot undo a completed action.

In a foreground script, `tool("wait", {for: "job:" + id})` returns a receipt immediately and schedules the chat's wait at the end of the turn. Return the receipt when the script has finished its other work. In a background script, the same call suspends that script until the requested event or deadline. It reports `resumed_by` and, for an event, `source`. The script follows events from its launch in order. The chat keeps its own wait and inbox. A notification about an answer conveys no choice or permission.

If a background `screen` call reports `executed: false` and `waiting_for: "interface"`, use `tool("wait", {for: "interface"})` to wait for the Helix window to reconnect. Check the target again before sending input.

QuickJS and the service exchange JSON on a private socket pair. The worker keeps the channel out of shell subprocesses. A suspended script releases its process and CPU slots while the service handles its call, including nested Code Mode. Stop and timeout propagate through outstanding calls. Jobs launched with `background: true` belong to the run and receive their own job IDs.

Use `bash()` to inspect edits staged in the current `$HELIX_CONTEXT_DIR` before the script returns. `tool("memory", args)` works directly with saved versions. Changing both in one script can leave the checkout out of date. In that case the final `memory_error` reports the conflict and the saved version stays intact.

## Downloads

For a long download, use an ordinary command. Query parameters and redirects follow the HTTP client's rules.

```json
{"op":"bash","command":"curl -fL -o report.csv 'https://example.org/report.csv?year=2026'","background":true}
```

After the service returns a job ID, call `wait` with `{"for":"job:ID"}` to resume on completion. Use the actual job ID in place of `ID`. Ordinary shell rules apply to output paths and overwrites.

## Temporary files

Use `$HELIX_SCRATCH` for a run's private directory outside the project. Bash and Code Mode jobs in that run share it across service restarts. A subagent or a later run in the same chat gets a different directory. Commands still start in the project, so explicitly writing a relative file creates a project file.

```bash
work=$(mktemp -d "$HELIX_SCRATCH/helix-XXXXXXXX")
printf 'temporary data\n' > "$work/input.txt"
```

For tools that use Unix sockets, `$TMPDIR` keeps the normal temporary path from the environment, with `/tmp` as a fallback. Helix leaves cleanup of that directory to the tools and macOS.

Keep deliverables in the project. Once per UTC calendar month, the running service checks for scratch directories belonging to runs that finished more than 30 days ago. It catches up when available, without a model call or a Mac wake request. Paused, waiting, active and leased work stays in place. Cleanup uses the registered directory's filesystem identity and skips unrecognized or replaced folders. Links inside temporary data are removed without following their targets. This policy does not apply to project files, chat history, evidence, attachments or artifacts.

## Process environment

Bash, Code Mode and stdio MCP servers run as the current macOS user. They have ordinary network, proxy and filesystem access, including Git metadata, dotfiles and linked files. A project selects the starting directory. Shell commands can also access files elsewhere on the Mac. Subagents use the same project, so coordinate edits to shared files. A standalone chat starts in its own `chats/<UUID>/workspace` folder.

The first shell or MCP launch in the production service reads exported variables once from an interactive login shell in the user's home. Login shell exports take precedence over launchd defaults, including proxy and locale settings. PATH preserves custom prefixes and adds missing Cargo and Homebrew directories before `/usr/bin` and `/bin`. It retains inherited paths and uses the bundled ripgrep directory as a final fallback. Each Bash command uses that environment without rerunning startup files. Restart the service to pick up profile changes. If the shell fails or takes more than ten seconds, Helix uses the inherited environment and fallback paths. Shell aliases and functions local to another terminal session need to be defined in the command itself.

Bash, Code Mode and stdio MCP servers start with umask `022`. Ordinary files default to `0644` and directories to `0755` unless a tool requests stricter permissions. The service keeps umask `077` for its private data.

Helix keeps its own OAuth credentials in Keychain. The launcher closes inherited service descriptors and removes the one-time update handshake from tool environments. Avoid printing private data. Command output flows unchanged to a private file with an 8 KiB preview. Code Mode holds the result of each nested Bash call in memory, so direct large downloads to files. Normal process and disk limits apply. Interactive input uses a queue of eight and a three-second delivery deadline. A timed-out write may leave partial input.

The project picker and patch helper exclude the app, update channel and service database as direct targets. These checks do not constrain arbitrary Bash commands. Each job has a process group. The helper monitors the service and the service stops the group before reaping its leader. Cancellation never uses a PID loaded from disk. A process that creates its own session can outlive the job. On completion, timeout or cancellation, Helix saves the output already in the pipes and closes its read ends without waiting for detached writers.

## Verification

Run `cargo test -p helix-worker` and `cargo clippy -p helix-worker --all-targets -- -D warnings` on macOS. The tests use temporary projects and real processes. They cover Bash and Git, Code Mode downloading from a local redirect with query parameters, patching linked files, scratch sharing, descriptor handling, process cancellation, standalone chats and direct installation path checks in a temporary app layout. After `scripts/build.sh --fixture`, run `/usr/bin/python3 -B scripts/recovery.py` for service callbacks, nested cancellation, background waits and the simulated lost Gmail receipt.
