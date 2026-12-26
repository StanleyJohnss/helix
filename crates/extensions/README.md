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
- **Streamable HTTP** uses `url` and optional `headers`. An HTTP or HTTPS URL selects this transport automatically. On macOS, Helix follows the system's routing decision for local servers and honors explicit proxy settings. Use your server's own credentials or [sign in](#sign-in-to-a-remote-server). Helix supplies no ChatGPT or Gmail credentials to MCP.
- **Variables** are supported only in the user configuration. In a command, arguments, directory, environment values, URL and headers, use `${NAME}` or `${NAME:-fallback}`. The catalog omits these fields. Keep credentials out of project files, arguments and tool results.
- **Session lifetime** defaults to one run. Set `persistent` to `true` for a project server that benefits from a warm index, such as an LSP bridge. `idle_timeout_secs` sets the number of idle seconds before Helix closes a persistent session. Use a positive integer. The default is 1800 (30 minutes).
- **Optional fields** include `description`, `projects` (a list of workspace paths) and `timeout_secs` (a positive number of seconds for the whole operation). Omit the timeout to let the caller cancel long tasks. Legacy `sha256` and `tools` settings are ignored. All tools the server advertises are available, including tools that change files or send requests.

## Sign in to a remote server

Some HTTP servers ask for an OAuth sign-in. **Settings → Overview → MCP servers** lists the enabled HTTP servers from your user configuration. Choose **Sign In** and finish in your browser. Helix renews the sign-in by itself while the server allows it. When a server needs you to sign in, Astra gets a short error that says so. No model request is made.

Helix follows [MCP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization). It finds the authorization server from the `401` reply or the well-known addresses, requires PKCE with S256, sends the resource indicator, checks the issuer and receives the code on `127.0.0.1`. If the server registers apps by itself, there is nothing to configure. Otherwise create a client there and add `oauth`. All fields are optional.

```json
{
  "mcpServers": {
    "tracker": {
      "url": "https://tracker.example.org/mcp",
      "oauth": {
        "client_id": "your-client-id",
        "client_secret": "${TRACKER_SECRET}",
        "callback_port": 8123,
        "scope": "issues:read"
      }
    }
  }
}
```

Set `callback_port` if the server compares the whole redirect address. Register `http://127.0.0.1:8123/callback` there. Without it Helix picks a free port for each sign-in. `client_id` can also be the HTTPS address of a client metadata document that you host. `clientId`, `clientSecret` and `callbackPort` work too.

- **Where a token goes.** A sign-in belongs to one server name and its exact URL. If either changes, sign in again. A request that carries a token follows no redirects, so put the final address in the configuration.
- **Project servers.** Only your user configuration can have sign-ins. A server from `.mcp.json` or `.helix/mcp.json` never receives a token, even with the URL of a server you are signed in to. Move it to your user configuration to sign in.
- **Your own headers win.** With an `Authorization` header in `headers`, Helix sends that header and offers no sign-in.
- **Storage.** Tokens and registered clients are in one Keychain item, **Helix MCP**, per data directory. Sign out before you remove your last HTTP server from the file, because Settings reads the Keychain only when there is one to list. Tokens never appear in files, logs, the catalog, errors or tool results. If macOS asks for access when Helix first reads the item, a request waits about three seconds and then goes on without a sign-in. A tool result obtained that way says so.
- **Renewal.** One renewal runs at a time for each server, shortly before expiry or after a `401`. Calls that wait for it share its result, also when it fails. After a `401` the refused request is sent once more, because it did not run. A call that ended in any other way is never repeated. If the authorization server is down, Helix keeps the sign-in and reports the error. If it refuses the renewal, or the MCP server refuses the renewed token too, Settings offers **Sign In** again. If the Keychain does not take a renewed sign-in, Helix keeps it in memory, says so in Settings and tries again with later requests and when it stops. After you deny a Keychain prompt, it asks again only at the next renewal, sign-in or sign-out. When Helix stops, it waits up to seven seconds for a renewal to finish and reach the Keychain. After that it quits within about a second, even if a Keychain prompt is still open, and you may have to sign in again.
- **Sign-out and account change.** Helix removes the sign-in from this Mac, interrupts calls in progress, closes the server's sessions and asks the authorization server to revoke the sign-in if it offers that. When a new sign-in replaces an old one of the same configured client, Helix skips the revocation, since some servers would end both.

Limits:

- Sign-in needs HTTPS. Plain HTTP works only for a server on this Mac.
- The authorization server must publish its metadata, with PKCE support and an issuer that matches its address exactly. Helix does not guess the default addresses of protocol 2025-03-26.
- If a server names several authorization servers, Helix tries the first three.
- Helix has no hosted client metadata document of its own, so a server that accepts nothing else needs your `client_id`.
- If a server answers `401` without a `WWW-Authenticate: Bearer` header, Astra sees the plain HTTP error until you have signed in once. **Sign In** works for it either way.
- When a call needs more access, sign in again. Helix then asks for the extra scopes too, unless you set `oauth.scope`. In that case, add them there. Helix does not repeat the call.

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

Idle sessions use no command slots and can expire while a request waits for one. Helix rereads the configuration after that wait. A changed configuration retires the server's old sessions in this workspace, including when switching between the two lifetimes. Helix keeps the tool list of a session for later calls. With the 2026-07-28 protocol, change notices need a subscription, which Helix does not open, so the list is kept only for the shortest `ttlMs` of its pages, counted from their arrival. Without `ttlMs`, or with zero, Helix reads the list before each call. Legacy servers announce changes, and their list has no expiry. Helix also reads the list again:

- when `tools` or `schema` asks for it;
- after `notifications/tools/list_changed`, sent with a reply or, by a stdio server, while idle;
- in a new session, which follows a lost connection, a changed configuration, or a sign-in or sign-out;
- before refusing a call whose tool, version or arguments do not fit the saved list;
- after a call that failed, or whose result does not fit the saved output schema.

A list read while Keychain refused the saved sign-in is not kept. A change that the server announced replaces the list. A changed tool set or input/output schema that Helix finds without an announcement restarts a persistent session within the same timeout, before calling the tool. A notice that arrives while the list is being read causes another read before the next call, without a restart. A legacy HTTP server cannot announce a change between requests, because Helix opens no standing stream to it, so such a change shows at the next lookup or failed call.

Cancellation and timeouts interrupt the individual request. Helix sends `notifications/cancelled` to stdio servers. It allows 500 ms for a persistent process to finish that request or answer a `tools/list` probe. It discards broken or unresponsive connections. Discarding a working copy closes its sessions before replacing the files. Removing trust closes sessions in the original folder. Enabling Protected Mode or stopping the service closes all sessions, including idle project servers. The next request starts a fresh connection as needed. Helix never replays a tool call that a server may have run. When an HTTP server answers 404 to a saved session, a JSON-RPC error that carries the ID of the request is returned as its result. Any other 404 means that the session ended without running the request, so Helix starts a new session and sends the call once more.

Local servers use memory and temporary disk space. On APFS, Helix releases complete blocks of temporary stderr after copying them into the operation's log. A volume without hole punching keeps those blocks until the session closes. When a local session ends, Helix also stops any helpers still in the server's process group.

The client supports [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) and [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) with JSON or SSE responses. Helix probes `server/discover` for the 2026-07-28 protocol. When a server rejects discovery, including HTTP 4xx or 5xx, Helix tries the [legacy handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports). After 150 ms with a silent stdio server it sends `initialize` while still accepting a late discovery reply. If the server closes the pipe during negotiation, Helix starts it once more with `initialize` first. Both attempts share the configured time budget and process slot.

Helix accepts gzip for JSON responses and event streams. A server that compresses events should flush after each event. If it buffers them, set `"headers": {"Accept-Encoding": "identity"}` for that server.

Tool failures report the server's JSON-RPC message and code. The client supports paginated tool lists and cancellation. It checks JSON schemas offline and returns text and structured results. It does not implement the obsolete separate HTTP+SSE endpoint, subscriptions, binary media or server requests for model, root or UI access.

## Verification

Run `cargo test --locked -p helix-extensions` on macOS. Tests use temporary projects, [a sample skill](tests/fixtures/check-report/SKILL.md), a [stdio fixture](tests/fixtures/report-mcp) and loopback HTTP servers. They cover skill overrides, linked configurations and commands, environment overrides, project writes, per-call diagnostics, version checks, reply IDs and streamed results. [Project session tests](tests/persistent.rs) compare process IDs across runs and working folders and verify configuration and schema changes, cancellation, idle expiry and shutdown. [Sign-in tests](tests/oauth.rs) run against a [loopback server](tests/fixtures/oauth.rs) that is also its own authorization server. They keep sign-ins in memory and open no browser.
