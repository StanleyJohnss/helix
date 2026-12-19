# Local skills and MCP tools

Enable **Extensions** for a task to let Helix read installed skills and run approved, read-only tools for that project. Helix checks the local configuration again on every operation. Removing an entry blocks subsequent calls. Stop the active run to cancel an in-flight call.

The configuration directory is `~/Library/Application Support/org.helix.desktop/extensions`. Only the owner should edit it. Keep this directory, its contents and MCP programs outside any project. Use real files and directories owned by your account, without links or group or public write access. Helix never discovers servers from a working tree, downloads extensions or imports another application's settings.

## Add a skill

Place a reviewed [Agent Skills](https://agentskills.io/specification) document at `skills/check-report/SKILL.md` under the configuration directory. The folder and name must match.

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

Use the project's full canonical path from `pwd -P`. Omit `helix-project` to share the skill across projects. Granting a skill gives the model the text it requests. Tools named by the skill still need the relevant run permissions. A skill can refer to UTF-8 resources under `references/`, `assets/` and `scripts/`. Helix returns these as text only. It never runs a referenced script automatically. Each file is limited to 256 KiB. Changes to `SKILL.md` invalidate the version in the catalog.

## Authorize an MCP server

Use a standalone local executable that works without network access, credentials, helper processes or writes. Keep it in a trusted directory outside all workspaces. After reviewing the installation, compute its checksum with `shasum -a 256 /path/to/report-mcp`. Copy the first column into `mcp.json` under the configuration directory. This example uses the [local fixture](tests/fixtures/report-mcp), which returns one synthetic answer.

```json
{
  "mcpServers": {
    "reports": {
      "description": "Check the report period",
      "command": "/Users/me/Tools/report-mcp",
      "sha256": "replace with the 64 hexadecimal characters",
      "args": [],
      "projects": ["/Users/me/Projects/Reports"],
      "tools": ["report"],
      "timeout_secs": 30
    }
  }
}
```

`command` and `projects` use absolute, canonical paths. Each project is an exact match. A child work area is a different project path. Only the named tools are visible and callable. Keep secrets out of configuration, arguments, skill files and tool outputs. Refresh the checksum only after reviewing an update. The checksum check assumes that the local installation remains trusted between verification and launch.

## How requests work

| Operation | Fields | Returned data |
|---|---|---|
| `catalog` | None | Names, descriptions, versions, scopes and configuration issues. No process starts. |
| `skill` | `name`, catalog `version`, optional relative `path` | Requested UTF-8 document and its checksum |
| `tools` | `server` | Server identity, available tool summaries and tool versions |
| `schema` | `server`, `tool` | One tool's schema and current version |
| `call` | `server`, `tool`, tool `version`, `arguments` object | Text, structured output, success flag and count of omitted media or links |

Use a tool version from `tools` or `schema`. It covers the approved configuration, reported server identity and tool definition. The service provides the working folder separately. The caller cannot select an executable, launch arguments, folder or environment. MCP discovery is run inside the same read-only worker sandbox as invocation. A fresh process per operation adds startup cost and prevents sharing state between tasks.

The stdio client probes [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) and falls back to the [legacy handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) for older servers. It supports paginated listing, calls, IDs, timeouts and [cancellation](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/cancellation). It declines server callbacks requiring model, credential, root or UI access. HTTP servers, server-initiated workflows, binary results and dynamic installations are unsupported. Input and structured output schemas are checked offline with bounded depth, size and linear-time regexes. Remote references are rejected. Limits include 64 configured servers, 64 tools per server, 16 listing pages, 1 MiB per frame, 4 MiB received per operation, 256 KiB per result and a 1–120 second timeout. The default is 30 seconds. No failed call is automatically replayed.

## Verify without installing anything

On macOS, run `cargo test -p helix-extensions -j 2` at the repository root. The tests create temporary projects, a [sample skill](tests/fixtures/check-report/SKILL.md) and the local stdio fixture. They exercise project isolation, changed versions, denied writes and service reads, an unavailable executable, mismatched response IDs and cancellation. The fixture's output is synthetic. It needs no account or third-party server.
