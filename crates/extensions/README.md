# Skills and MCP tools

Helix discovers skills and MCP servers for the current workspace. Opening a catalog reads metadata. Looking up a server's tools, checking a schema or calling a tool can run project code with your Mac account's file and network access. Use projects and servers you trust.

## Configure a server

Helix reads these files in order. User server names are reserved. A project cannot override or disable a user server. Between project files, the last entry wins, including `"disabled": true`.

1. `~/Library/Application Support/org.helix.desktop/extensions/mcp.json`
2. `.mcp.json` in the working directory
3. `.helix/mcp.json` in the working directory

For example, a user configuration can include a local Node process and an HTTP server.

```json
{
  "mcpServers": {
    "reports": {
      "command": "node",
      "args": ["scripts/reports.mjs"],
      "env": { "REPORT_FORMAT": "markdown" },
      "persistent": true,
      "idle_timeout_secs": 1800
    },
    "catalog": {
      "type": "http",
      "url": "https://example.org/mcp",
      "headers": { "Authorization": "Bearer ${CATALOG_TOKEN}" }
    }
  }
}
```

- **stdio** uses the same environment as Helix commands, including the user's PATH. The default directory is the workspace. Set `cwd` to an absolute path or a path relative to the workspace. Commands can use PATH, relative paths, absolute paths or links. `env` overrides inherited values. Stdout carries JSON-RPC. Helix saves stderr separately and attaches the file's `source_id` to the result. The model receives a tail preview (8 KiB on success and 1,500 bytes on failure). Keep credentials out of diagnostic messages.
- **Streamable HTTP** uses `url` and optional `headers`. An HTTP or HTTPS URL selects this transport automatically. On macOS, Helix follows the system's routing decision for local servers and honors explicit proxy settings. Use your server's own credentials. Helix supplies no ChatGPT or Gmail credentials to MCP.
- **Variables** are supported only in the user configuration. In a command, arguments, directory, environment values, URL and headers, use `${NAME}` or `${NAME:-fallback}`. The catalog omits these fields. Keep credentials out of project files, arguments and tool results.
- **Session lifetime** defaults to one run. Set `persistent` to `true` for a project server that benefits from a warm index, such as an LSP bridge. `idle_timeout_secs` sets the number of idle seconds before Helix closes a persistent session. Use a positive integer. The default is 1800 (30 minutes).
- **Optional fields** include `description`, `projects` (a list of workspace paths) and `timeout_secs` (a positive number of seconds for the whole operation). Omit the timeout to let the caller cancel long tasks. Legacy `sha256` and `tools` settings are ignored. All tools the server advertises are available, including tools that change files or send requests.

## Add a skill

Place an [Agent Skills](https://agentskills.io/specification) document in one of these locations. Match the skill name to the folder name.

- For the current project, use `.helix/skills/check-report/SKILL.md` in its working directory.
- For all projects, use `~/.helix/skills/check-report/SKILL.md`.

Helix still reads existing skills from `~/Library/Application Support/org.helix.desktop/extensions/skills/`. When names match, the project skill takes precedence, followed by the skill in `~/.helix/skills/`, then the older location. All resources come from the selected folder. The catalog identifies the source. If you change which copy is active, reload the catalog before requesting a file.

```markdown
---
name: check-report
description: Check whether a report covers its stated period.
metadata:
  version: "1.0"
  helix-project: "/Users/me/Projects/Reports"
---

Compare the report's date range with each source. List gaps and cite the source dates.
```

To limit a user skill to one project, set `helix-project` to the project's full canonical path. A project skill can omit it. A skill can refer to UTF-8 resources under `references/`, `assets/` and `scripts/`. Helix returns text when the model requests a file. Reading a skill does not run its scripts. If a skill fails to load, the catalog's `issues` includes the skill path and error.

## Operations

| Operation | Fields | Returned data |
|---|---|---|
| `catalog` | None | Names, descriptions, versions, sources, server lifetimes and configuration issues |
| `skill` | `name`, catalog `version`, optional relative `path` | Requested document and its checksum |
| `tools` | `server` | Server identity, available tools and tool versions |
| `schema` | `server`, `tool` | One tool's schema and version |
| `call` | `server`, `tool`, optional `version` and `arguments` object | Text, structured output, success flag and count of omitted media or links |

With a version from `tools` or `schema`, a call checks for changes to the configuration, server identity and tool definition. If the tool takes no arguments, omit `arguments` or use `null` or `{}`.

## Session lifetime

The first request starts a local process or negotiates HTTP. Tool lists, schemas and calls share that connection, including requests from Code Mode. Calls on one session run in order. Each gets a fresh timeout and only the stdio diagnostics written since the previous operation.

- **Default** (`persistent: false`). Each run and subagent gets its own session in each working folder. Waiting or pausing keeps it alive. Finishing, cancelling or interrupting the run releases it.
- **Project** (`persistent: true`). Runs, chats and subagents share server state by canonical workspace path and server name. A reviewed copy, its original folder and each fork have distinct sessions, even when the server has an explicit `cwd` setting. Use this option only if it makes sense for these chats to share state. The idle timer starts after an operation finishes and runs even while a chat is waiting. Dropping a fork releases its sessions.

Idle sessions use no command slots and can expire while a request waits for one. Helix rereads the configuration after that wait. A changed configuration retires the server's old sessions in this workspace, including when switching between the two lifetimes. Helix checks the tool list before each operation. A changed tool set or input/output schema restarts a persistent session within the same timeout, before calling the tool.

Cancellation and timeouts interrupt the individual request. Helix sends `notifications/cancelled` to stdio servers. It allows 500 ms for a persistent process to finish that request or answer a `tools/list` probe. It discards broken or unresponsive connections. Discarding a working copy closes its sessions before replacing the files. Removing trust closes sessions in the original folder. Enabling Protected Mode or stopping the service closes all sessions, including idle project servers. The next request starts a fresh connection as needed. Helix never replays a tool call automatically.

Local servers use memory and temporary disk space. On APFS, Helix releases complete blocks of temporary stderr after copying them into the operation's log. A volume without hole punching keeps those blocks until the session closes. When a local session ends, Helix also stops any helpers still in the server's process group.

The client supports [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) and [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) with JSON or SSE responses. Helix probes `server/discover` for the 2026-07-28 protocol. When a server rejects discovery, including HTTP 4xx or 5xx, Helix tries the [legacy handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports). After 150 ms with a silent stdio server it sends `initialize` while still accepting a late discovery reply. If the server closes the pipe during negotiation, Helix starts it once more with `initialize` first. Both attempts share the configured time budget and process slot.

Tool failures report the server's JSON-RPC message and code. The client supports paginated tool lists and cancellation. It checks JSON schemas offline and returns text and structured results. It does not implement the obsolete separate HTTP+SSE endpoint, MCP OAuth discovery, subscriptions, binary media or server requests for model, root or UI access.

## Verification

Run `cargo test --locked -p helix-extensions` on macOS. Tests use temporary projects, [a sample skill](tests/fixtures/check-report/SKILL.md), a [stdio fixture](tests/fixtures/report-mcp) and loopback HTTP servers. They cover skill overrides, linked configurations and commands, environment overrides, project writes, per-call diagnostics, version checks, reply IDs and streamed results. [Project session tests](tests/persistent.rs) compare process IDs across runs and working folders and verify configuration and schema changes, cancellation, idle expiry and shutdown.
