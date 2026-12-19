# Local tools on macOS

The Rust service calls `Worker::with_private_root`, then `execute`. The service owns project grants, durable jobs, recovery, archive redaction and cancellation. The model supplies only tool arguments. The service supplies the job ID, canonical project path, a fresh private spool path and a cancellation token. Install the `helix-worker` binary next to the service. The packaged app also puts its independent copy of `rg` there.

## Operations

| Operation | Arguments and behavior |
|---|---|
| `bash` | `command`, optional `stdin` and `interactive`. Bash starts with `-e -o pipefail` and no profile. Send later input through `jobs` with `job`, `stdin` and optional `eof`. `signal` accepts `INT`, `TERM` or `KILL`. Stdin is a pipe. |
| `code` | `script` is a JavaScript async function body in QuickJS. `bash(command)` returns combined text. `patch(diff)` returns an edit summary. Failures throw and stop dependent statements unless the script catches them. Use `print(value)` or `return`. No Node.js APIs or account bridge. |
| `patch` | `patch` is a unified diff for one existing UTF-8 project file up to 8 MiB. Supply `--- a/path` and `+++ b/path`. Each hunk must still match at its old location. Atomic replacement preserves the basic permission bits. Extended attributes and ACLs may change. |
| `image` | `path` names a PNG, JPEG, WebP or GIF up to 12 MiB. Decode under limits before returning the original bytes, dimensions and MIME type. |
| `wait_file` | `path` names a regular project file. Two matching observations 250 ms apart report readiness even if the file existed at registration. A writer that pauses longer can appear finished. Prefer a final rename by the producer. |

Use `background: true` to create a separate service job. A shell process detached with `&` cannot be relied on after that job ends. `timeout_secs` accepts 1 to 86,400, defaulting to 300 for Bash, 60 for JavaScript and 3,600 for file waits. When provided, `HELIX_CONTEXT_DIR` contains the current checkout of `memory.md` and `context.json`. The service validates and versions edits separately.

For a temporary project containing `sample.txt` with one line `old`, compare a patch followed by a separate check with this single Code Mode call.

```json
{
  "op": "code",
  "script": "patch('--- a/sample.txt\\n+++ b/sample.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n'); return bash('cat sample.txt').trim()"
}
```

A failed check leaves any already completed edit in place. Read back the result before deciding whether to retry.

## Temporary files

The first Bash or Code Mode call in a run gets a private directory outside the project. Both `$TMPDIR` and `$HELIX_SCRATCH` point there, including in Bash calls from JavaScript. Jobs in that run share it across service restarts. A subagent or a later run in the same chat gets a different directory. Commands still start in the project, so explicitly writing a relative file creates a project file.

```bash
work=$(mktemp -d -t helix)
printf 'temporary data\n' > "$work/input.txt"
```

Keep deliverables in the project. Once per UTC calendar month, the running service checks for scratch directories belonging to runs that finished more than 30 days ago. It catches up when available, without a model call or a Mac wake request. Paused, waiting, active and leased work stays in place. Cleanup uses the registered directory's filesystem identity and skips unrecognized or replaced folders. Links inside temporary data are removed without following their targets. This policy does not apply to project files, chat history, evidence, attachments or artifacts.

## Isolation and limits

- The service invokes [sandbox-exec](https://man.freebsd.org/cgi/man.cgi?manpath=macOS+27.0&query=sandbox-exec&sektion=1) with a deny-by-default macOS profile. Missing support or invalid policy fails the job. Apple has deprecated this interface, so repeat the boundary tests after OS changes.
- Workers get a clean environment, system utilities, the project and at most one dedicated notes directory. No network, inherited service descriptors, Keychain broker or control socket is granted. The read-only MCP launcher also denies forks. Some system commands depend on unavailable services. Shell startup files, external toolchains and Homebrew packages are outside the grant.
- A project can contain the running Helix app. The app bundle and its helpers stay protected against changes, including moves of parent directories. The adjacent `Updates`, `.helix-update-*` and `.build.*` paths and the local `.helix-local` signing directory are unavailable to commands. Ordinary project files alongside them remain editable.
- A standalone chat works inside its own `chats/<UUID>/workspace` in private storage. Neither the chat's parent folder nor neighboring chats are included. The service chooses the workspace before it dispatches a command.
- Treat all ordinary files under a granted project as accessible. Keep credentials and unrelated projects outside that folder. Rules block common secret filenames, Git internals and directories named `archive`. Filename rules cannot recognize arbitrary secrets already in ordinary project files or model input.
- Limit the initial payload to 1 MiB. Interactive writes accept 64 KiB per request, with a queue of eight and a three-second delivery deadline. A timeout may leave partial input. Check before resending. Direct Bash output streams to a private file up to 64 MiB, with an 8 KiB preview. Code Mode limits each nested command to 1 MiB of output and the JS heap to 64 MiB.
- Per-process limits include 300 CPU seconds, 128 MiB per written file and 256 descriptors. The service samples aggregate resident memory and process count every 500 ms, stopping groups over 768 MiB or 48 processes. These samples can miss short peaks. Limits do not provide a total disk quota. The helper monitors its parent and group cleanup happens before the leader is reaped. No cancellation uses a PID loaded from disk.

## Verification

Run `cargo test -p helix-worker` and `cargo clippy -p helix-worker --all-targets -- -D warnings` on macOS. The tests use temporary files, real shell processes and the OS sandbox. They cover standalone chat boundaries, protected files, inherited descriptors, read-only work with editable notes, dependent steps after a failed check, graceful signal handling and cancellation of an interactive process tree. One test copies its executable and the real worker into a temporary app layout to check the running bundle and local update channel without touching the installed app.
