# Helix and your ChatGPT plan

We tested Helix with a personal ChatGPT subscription on December 20, 2026. Available features depend on the account, model and workspace policy.

For a local client for personal use, Helix uses [Sign in with ChatGPT with permission to use your plan](https://developers.openai.com/siwc/token-sharing-open-source). The Rust backend connects directly over HTTPS. You don’t need a running Codex process, an API key or a copy of another app’s profile. Signing in gives Helix no access to your ChatGPT conversations or Gmail. Review the terms again before offering a paid or remote product.

## Implementation and verification

The [plan adapter guide](../crates/provider/README.md) covers sign-in, availability checks and revocation. The model formulates searches in the context of the conversation. Helix requires no preset topic and doesn’t automatically invoke Ask before a search. For `research`, Helix sends a separate request with the model’s query and the user’s general instructions. It omits a second copy of the chat and attachments. The result includes sources and goes into the archive.

On each request, the adapter tells the model its name, its actual catalog identifier, the name Helix and how it’s connected. The lead agent, subagents, scheduled tasks, public search and title generation each get distinct roles. The [service](../src/inference.rs) takes Protected Mode and the agent’s role into account when preparing the [tool list](../src/tools.rs). Editing working notes leaves instructions intact. Reminders about the request budget and context usage follow the history.

The model gets a short description and the main fields for each tool. Helix describes the shared `status` field once. The `help` tool supplies detailed examples. For instance, `{"name":"workspace","topic":"code"}` explains how to invoke Code Mode, read output and manage background jobs. For `screen`, the topics are `browser`, `personal` and `mac`. An omitted or unknown topic returns the full help for that tool. Help responses enter the history like other results.

To name a new chat, Helix can send the selected model a separate request with no tools and `low` effort if the catalog offers that level. The request includes up to 1,024 characters of the first message and preserves numbers, paths, filenames, versions and error codes. It omits attachments, history and global and project instructions. The request counts against your plan and Helix tracks it separately. The single-line title has the same 120-character limit as a manual rename. Helix keeps the local title on error, overload, account switch or restart. Manual edits take precedence.

The [usage indicator](../macos/Settings/README.md) reads percentages and reset times from response metadata for the selected session. The [direct connection guide](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) lists no separate balance query. Even a [successful response](https://github.com/openai/codex/issues/54219) can omit this information. If readings are missing, opening **Usage** requests an immediate check. Another check within 10 seconds reuses the last successful response. You can connect the [ChatGPT Usage page](https://chatgpt.com/settings/usage) during setup or in **Settings → ChatGPT → Plan and usage**. Check the account and workspace yourself. Only when the service has no fresh readings does the interface show percentages from the page, labeled **Web**. These readings have no effect on request execution.

After 15 minutes, Helix shows an older reading with a timestamp only until its stated reset time. If the reset time is unknown, the reading disappears after 15 minutes. Signing out or restarting the service clears readings. Helix tracks tokens separately for every attempt, including retries and failures with known usage.

## Sign-in and sessions

Helix displays the [profile name](https://developers.openai.com/siwc/website) from the verified ID token’s `name` field. If the name is missing or looks like an email address, the default label is **ChatGPT**. In **Settings → ChatGPT**, you can set a name for this account on this Mac. For previously connected accounts, the service can recover the name from the ID token saved at sign-in on the next successful catalog refresh. Renaming an account preserves its links to chats and tasks.

1. Before the first sign-in, generate and save a stable `ext_agent_host_id` for the installation. Helix uses `urn:uuid:<UUIDv4>`. Keep it across restarts, sign-outs and profile switches. Each host needs its own ID.
2. [Start OAuth](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) in the system browser. First, listen on a free port bound only to `127.0.0.1`. Generate fresh `state`, OIDC `nonce` and PKCE S256 values for every attempt. Use the same `http://127.0.0.1:<port>/auth/callback` for authorization and exchange. The port can change between attempts.
3. Send `response_type=code`, `resource=https://api.openai.com/v1`, the security parameters, redirect URI, host ID and scopes `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct` to `https://auth.openai.com/api/accounts/authorize`. For a new registration, specify `client_id=dynamic_agent_client` and `agent_name_hint=Helix`. Subsequently use the assigned `client_id` without the name hint.
4. Check `state` even if authorization fails. On first sign-in, read the assigned `client_id` from the browser callback. Reject a mismatch on later sign-ins. Exchange the code via `POST https://auth.openai.com/api/accounts/oauth/token` with the assigned ID, `code_verifier`, original redirect URI and resource. Omit the client secret. Use a standard OIDC library to verify the signature against JWKS, issuer, audience, expiration, `nonce` and the match between `sub` and the selected account. Check that the exchange grants `chatgpt.tokens.use.direct`. If access is denied, stop before invoking the model.
5. Store secrets in [macOS Keychain](https://developer.apple.com/documentation/security/keychain-services), separated by verified `sub` and assigned `client_id`. Keep them out of logs, the archive, diagnostic URLs and the Bash environment. [Refresh the session](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) in one request shared by all agents and replace the token set atomically. On sign-out, stop requests, attempt revocation, clear the tokens and report any unconfirmed revocation.

## Personal subscription test

Two requests through the Helix adapter used Astra with `effort: "high"`, `summary: "auto"`, native `web_search` and a local function namespace. Both streams returned a completed search, a message with a citation and cache statistics. In both cases, `response.completed.output` was empty. The adapter saves completed `response.output_item.done` events by `output_index` and reconstructs the response from them when the final array is empty. The second request verified recovery of both items. Function execution still requires successful response completion.

Neither stream contained `response.reasoning_summary_text.delta`, `summary_text` parts or plan limit percentages. This observation covers only those two requests. For other responses, Helix displays only [public summaries](https://developers.openai.com/api/docs/guides/reasoning#reasoning-summaries) and limits reported by the server. We tested streaming summaries, stopping and recovery with synthetic events.

## Checking the connection

Open the [limits and credits page](https://chatgpt.com/settings/usage) from **Usage**, left of **Context**, or from Settings. At launch, the service requests the model catalog for the selected account and reads available limit metadata. It repeats this about once a minute while the main window is visible, while work is active or pending, and during the minute before a scheduled task or chat timer. Token counts and cache share update as usage arrives for individual requests. This check leaves pauses and the model list unchanged. See the [interface guidelines](https://developers.openai.com/siwc/ui-ux-guidelines). The app checks capabilities on real user requests. The interface sends no test generations.

- **Catalog.** Call [GET /v1/models](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) on `https://api.openai.com` with the same OAuth bearer token. Keep entries with `visibility=list` in catalog order. Display `display_name` and send `slug`. GPT-6.3 Astra is the default. If the selected model is missing, ask the user to choose a replacement. Subagents and scheduled tasks created from the chat inherit the selection.
- **Response.** After confirming the model identifier in the catalog, send `POST /v1/responses` with a minimal request like this one.

```json
{"model":"gpt-6.3-astra","input":[{"role":"user","content":"Reply with OK."}],"stream":true,"store":false}
```

Success requires a `response.completed` event and the expected text. Distinguish a dropped connection, `response.failed` and `response.incomplete` even after HTTP 200. Follow the [recovery rules](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery). On `subscription_sharing_usage_limit_exceeded`, stop new calls for that session and show settings. On `subscription_sharing_usage_unavailable`, limit retries and increase the delay between them. Never switch automatically to a paid API.

The service lifts a pause after the confirmed reset time or a successful **Check again**. If the reset time is unknown, check the catalog manually. Rechecking lets the next task retry search, summaries and Persistent. Temporary 5xx errors leave these features enabled. Helix also accepts named model limits, relative reset times from headers and backward system clock adjustments of up to five seconds.

Before streaming starts, Helix allows up to two retries for transient HTTP 429 responses unrelated to quota exhaustion and for HTTP 500, 502, 503 and 504. On HTTP 401 it can try refreshing the session once, even before the stated expiration. The client never automatically resends a request once usage arrives, streaming starts or the transport fails. If an intermediary returns an empty 5xx after the request has run, the client may miss usage for the first attempt.

If the server explicitly rejects the prompt cache key, optional summaries or built-in search before starting work, the adapter removes the rejected option and retries the main request with the same model, mode and Helix functions. If the server rejects only the `web_search_call.action.sources` list, search and citations remain available. Helix remembers the rejection for that profile and model. It never retries a separate research request without search. Helix stops retrying as soon as streaming starts, output arrives or usage is recorded.

The main request puts the `helix` namespace and available `web_search` first. The Persistent clock follows when enabled. Client video reads come last. A stable [prompt cache key](https://developers.openai.com/api/docs/guides/prompt-caching#cache-location) separates each chat and subagent history for a given registration. The field adds no chat text, paths or raw identifiers. A new key can separate cache accounting even when two agents have identical prompts. GPT-6.3 Astra handles routing automatically. Acceptance of the field alone says nothing about cache hits on the plan route.

## Continuation and capabilities

Local continuation supports [Astra effort levels](https://developers.openai.com/api/docs/models/gpt-6.3-astra) `low`, `medium`, `high`, `xhigh` and `max`, subject to catalog restrictions. With no explicit selection, Helix keeps the profile setting. Native Persistent requires a separate request. If rejected, continuing in another mode requires an explicit choice.

[HTTP limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) require passing history in `input` without `previous_response_id`. Use `instructions` or the `developer` role. Append [all output items in order](https://developers.openai.com/api/docs/guides/reasoning), including `phase`, timing and encrypted reasoning. Match results by `call_id`. After a failure, check the command’s outcome before retrying. Keep a version history of working memory edits. [Replacing the prefix](https://developers.openai.com/api/docs/guides/keep-prefix-unchanged) can deprive the model of later reasoning. Helix implements background work, Gmail, Mac control and subagents locally.

| Capability | Verification criteria |
|---|---|
| [Search](https://developers.openai.com/api/docs/guides/tools-web-search) | A request with `web_search` returned a `web_search_call`, an answer and a clickable `url_citation`. Access to the Deep Research plugin remains unverified. |
| [Persistent](https://developers.openai.com/api/docs/guides/persistent-reasoning) | Test `reasoning.experimental.persistent.deadline="24h"`, server-side `clock` and `include=["reasoning.encrypted_content"]` without `effort` or `background`. Receive `reasoning_deadline` and return the result of a safe local call with the same settings. Keep the deadline if no new timestamp arrives. Waiting counts toward the 24 hours. |
| [Usage and caching](https://developers.openai.com/api/docs/guides/prompt-caching) | Sum `usage.input_tokens`, `usage.output_tokens` and `usage.input_tokens_details.cached_tokens` separately. Total input already includes cached input. Divide total cached input by all known input to calculate cache share. Flag missing metrics separately. Never promise indefinite caching or infer the remaining plan allowance from tokens. |

Under the [plan restrictions](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations), search depends on the model and workspace policy. Availability of `clock` is unspecified. Two other clients reported results in 2026. [Pi on October 6](https://github.com/IgorWarzocha/howaboua-agent-stuff/issues/484) received a sourced answer from `web_search` through a subscription. [In dsh on December 12](https://github.com/ckanner/dsh-plugin-chatgpt#readme), the server rejected `clock` despite the catalog entry.

Track `Verified`, `Unavailable` and `Not tested` separately for each profile and model. If Persistent is unavailable, offer clearly labeled local continuation. Scheduling and waking the Mac remain separate Helix features.

## Research with sources

The main request supports native `web_search` with `include: ["web_search_call.action.sources"]`. For complex research, the selected model decides when to refine the query, open a source, check a date, verify a quote or resolve a discrepancy. For longer tasks, save intermediate links and continue through the local service. This requires no separate ChatGPT app.

- Show actual search, page opening and in-page search actions in the activity log when the provider returns them. Store source URLs, labels and text positions separately. Show a [clickable citation](https://developers.openai.com/api/docs/guides/tools-web-search) alongside the finding. When assembling a stream, check citation positions in Cyrillic text and after Markdown formatting.
- Keep the query focused on the task. Keep private conversations and credentials out of it. Say when search is unavailable on the plan. If the task permits opening known pages, identify their origin. Distinguish reading a page from using a search service.
- Associate available usage counts with the request and its child calls. To measure repeated requests, compare the same history immediately, after a pause and after reconnecting. Measure cache share and latency separately. Send no warm-up requests.
