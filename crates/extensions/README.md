# Skills and MCP tools

Helix discovers skills and MCP servers for the current workspace. Opening a catalog reads metadata. Looking up a server's tools, checking a schema or calling a tool can run project code with your Mac account's file and network access. Use projects and servers you trust.

## Configure a server

Helix reads these files in order. If names overlap, the last file wins. A project can set `"disabled": true` to hide a server.

1. `~/Library/Application Support/org.helix.desktop/extensions/mcp.json`
2. `.mcp.json` in the working directory
3. `.helix/mcp.json` in the working directory

For example, a project can use a local Node process and an HTTP server.

```json
{
  "mcpServers": {
    "reports": {
      "command": "node",
      "args": ["scripts/reports.mjs"],
      "env": { "REPORT_FORMAT": "markdown" }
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
- **Variables** in command, arguments, directory, environment values, URL and headers use `${NAME}` or `${NAME:-fallback}`. The catalog omits these fields. Keep credentials out of project files, arguments and tool results.
- **Optional fields** include `description`, `projects` (a list of workspace paths) and `timeout_secs` (a positive number of seconds for the whole operation). Omit the timeout to let the caller cancel long tasks. Legacy `sha256` and `tools` settings are ignored. All tools the server advertises are available, including tools that change files or send requests.

## Add a skill

Place an [Agent Skills](https://agentskills.io/specification) document in one of these locations. Match the skill name to the folder name.

- For the current project, use `.helix/skills/check-report/SKILL.md` in its working directory.
- For all projects, use `~/Library/Application Support/org.helix.desktop/extensions/skills/check-report/SKILL.md`.

A project folder overrides a user skill with the same name, including its resources. The catalog identifies the source. If you change which copy is active, reload the catalog before requesting a file.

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
| `catalog` | None | Names, descriptions, versions, sources and configuration issues |
| `skill` | `name`, catalog `version`, optional relative `path` | Requested document and its checksum |
| `tools` | `server` | Server identity, available tools and tool versions |
| `schema` | `server`, `tool` | One tool's schema and version |
| `call` | `server`, `tool`, optional `version` and `arguments` object | Text, structured output, success flag and count of omitted media or links |

With a version from `tools` or `schema`, a call checks for changes to the configuration, server identity and tool definition. If the tool takes no arguments, omit `arguments` or use `null` or `{}`.

## Session lifetime

The first request to a server in a run starts its process or negotiates HTTP. The run reuses that connection for tool lists, schemas and calls, including calls from Code Mode. Calls to one server run in order. Different servers and subagents have independent sessions. Helix checks configuration and tool definitions on each operation. A changed configuration replaces the session. Each operation gets a fresh timeout. For stdio, the result includes stderr written since the previous operation's snapshot.

Waiting and pausing keep sessions alive without occupying command slots. Local processes and their temporary diagnostic files still use Mac resources. Finishing, cancelling or interrupting the run releases its sessions. A service restart starts new sessions on demand. A cancelled or broken connection is discarded. Helix never replays a tool call automatically.

The client supports [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) and [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) with JSON or SSE responses. Helix probes `server/discover` for the 2026-07-28 protocol. When a server rejects discovery, including HTTP 4xx or 5xx, Helix tries the [legacy handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports). After 150 ms with a silent stdio server it sends `initialize` while still accepting a late discovery reply. If the server closes the pipe during negotiation, Helix starts it once more with `initialize` first. Both attempts share the configured time budget and process slot.

Tool failures report the server's JSON-RPC message and code. The client supports paginated tool lists and cancellation. It checks JSON schemas offline and returns text and structured results. It does not implement the obsolete separate HTTP+SSE endpoint, MCP OAuth discovery, subscriptions, binary media or server requests for model, root or UI access.

## Verification

Run `cargo test --locked -p helix-extensions` on macOS. Tests use temporary projects, [a sample skill](tests/fixtures/check-report/SKILL.md), a [stdio fixture](tests/fixtures/report-mcp) and loopback HTTP servers. They cover skill overrides, linked configurations and commands, environment overrides, project writes, session reuse and cleanup, per-call diagnostics, version checks, cancellation, reply IDs and streamed results.
