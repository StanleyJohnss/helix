# Local tools on macOS

The Rust service calls `Worker::with_private_root`, then `execute`. The service owns durable jobs, recovery, output history and cancellation. The model supplies only tool arguments. The service supplies the job ID, canonical project path, a fresh private spool path and a cancellation token. Install the `helix-worker` binary next to the service. The packaged app also puts its independent copy of `rg` there.

## Operations

| Operation | Arguments and behavior |
|---|---|
| `bash` | `command`, optional `stdin` and `interactive`. Bash starts with `-e -o pipefail` in the project and inherits the user environment described below. Send later input through `jobs` with `job`, `stdin` and optional `eof`. `signal` accepts `INT`, `TERM` or `KILL`. Stdin is a pipe. |
| `code` | `script` is a JavaScript async function body in QuickJS. `bash(command)` returns combined text. `patch(diff)` returns an edit summary. Failures throw and stop dependent statements unless the script catches them. Use `print(value)` or `return`. Call network clients, Node.js or other installed programs through `bash()`. |
| `patch` | `patch` is a unified diff for one existing UTF-8 project file. Supply `--- a/path` and `+++ b/path`. Each hunk must still match at its old location. Atomic replacement follows a symbolic link to its target and preserves basic permission bits. Other hard links keep the original file. Extended attributes and ACLs may change. |
| `image` | `path` names a PNG, JPEG, WebP or GIF up to 12 MiB. Decode under limits before returning the original bytes, dimensions and MIME type. |
| `wait_file` | `path` names a regular project file. Two matching observations 250 ms apart report readiness even if the file existed at registration. A writer that pauses longer can appear finished. Prefer a final rename by the producer. |

Use `background: true` to create a separate service job. A shell process detached with `&` cannot be relied on after that job ends. Set `timeout_secs` to a positive integer to request a wall-clock timeout. Without one, a command can run until it finishes, fails or is cancelled. When provided, `HELIX_CONTEXT_DIR` contains the current checkout of `memory.md` and `context.json`. The service validates and versions edits separately.

For a temporary project containing `sample.txt` with one line `old`, compare a patch followed by a separate check with this single Code Mode call.

```json
{
  "op": "code",
  "script": "patch('--- a/sample.txt\\n+++ b/sample.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n'); return bash('cat sample.txt').trim()"
}
```

A failed check leaves any already completed edit in place. Read back the result before deciding whether to retry.

For a long download, use an ordinary command. Query parameters and redirects follow the HTTP client's rules.

```json
{"op":"bash","command":"curl -fL -o report.csv 'https://example.org/report.csv?year=2026'","background":true}
```

After the service returns a job ID, call `wait` with `{"for":"job:ID"}` to resume on completion. Use the actual job ID in place of `ID`. Ordinary shell rules apply to output paths and overwrites.

## Temporary files

The first Bash or Code Mode call in a run gets a private directory outside the project. Both `$TMPDIR` and `$HELIX_SCRATCH` point there, including in Bash calls from JavaScript. Jobs in that run share it across service restarts. A subagent or a later run in the same chat gets a different directory. Commands still start in the project, so explicitly writing a relative file creates a project file.

```bash
work=$(mktemp -d "$TMPDIR/helix-XXXXXXXX")
printf 'temporary data\n' > "$work/input.txt"
```

Keep deliverables in the project. Once per UTC calendar month, the running service checks for scratch directories belonging to runs that finished more than 30 days ago. It catches up when available, without a model call or a Mac wake request. Paused, waiting, active and leased work stays in place. Cleanup uses the registered directory's filesystem identity and skips unrecognized or replaced folders. Links inside temporary data are removed without following their targets. This policy does not apply to project files, chat history, evidence, attachments or artifacts.

## Process environment

Bash, Code Mode and stdio MCP servers run as the current macOS user. They have ordinary network, proxy and filesystem access, including Git metadata, dotfiles and linked files. A project selects the starting directory. Shell commands can also access files elsewhere on the Mac. Subagents use the same project, so coordinate edits to shared files. A standalone chat starts in its own `chats/<UUID>/workspace` folder.

The first tool launch in the production service reads exported variables once from an interactive login shell in the user's home. Explicit service variables take precedence, including proxy settings. PATH keeps the login shell's order, adds missing inherited entries and includes common Cargo, Homebrew and system directories. The bundled ripgrep directory is a final fallback. Each Bash command uses that environment without rerunning startup files. Restart the service to pick up profile changes. If the shell fails or takes more than ten seconds, Helix uses the inherited environment and fallback paths. Shell aliases and functions local to another terminal session need to be defined in the command itself.

Helix keeps its own OAuth credentials in Keychain. The launcher closes inherited service descriptors and removes the one-time update handshake from tool environments. Avoid printing private data. Command output flows unchanged to a private file with an 8 KiB preview. Code Mode holds the result of each nested Bash call in memory, so direct large downloads to files. Normal process and disk limits apply. Interactive input uses a queue of eight and a three-second delivery deadline. A timed-out write may leave partial input.

The project picker and patch helper exclude the app, update channel and service database as direct targets. These checks do not constrain arbitrary Bash commands. Each job has a process group. The helper monitors the service and the service stops the group before reaping its leader. Cancellation never uses a PID loaded from disk.

## Verification

Run `cargo test -p helix-worker` and `cargo clippy -p helix-worker --all-targets -- -D warnings` on macOS. The tests use temporary projects and real processes. They cover Bash and Git, Code Mode downloading from a local redirect with query parameters, patching linked files, scratch sharing, descriptor handling, process cancellation, standalone chats and direct installation path checks in a temporary app layout.
