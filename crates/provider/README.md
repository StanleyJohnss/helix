# ChatGPT plan provider

Helix uses [Sign in with ChatGPT for open-source clients](https://developers.openai.com/siwc/token-sharing-open-source) and the public HTTPS Responses API. The Rust service is the only credential owner. The provider has no API key, alternative billing route, model fallback or dependency on another app's account.

## Connect and check

1. In Helix settings choose **Continue with ChatGPT**. Confirm the account, workspace and plan permission in your system browser. The callback is a one-time HTTP listener on IPv4 loopback. Return to Helix to check whether verification succeeded. If plan permission is missing, sign in to the saved account again to request it.
2. Check the account label and model catalog. Each registration has a unique label suffix, even for the same email. **Refresh catalog** requests the account's current list. A missing Astra entry blocks generation. The service checks the catalog again before the first request after restart and after 15 minutes on demand.
3. Each **Test** uses your ChatGPT plan or credits. Chat checks an exact short response. Web search requires an actual completed search and a cited public example. Persistent asks for a deadline, runs a local check that returns true and continues once with the same deadline. It omits background mode and effort. These tests never send your project, history or email.
4. **Manage usage** opens [ChatGPT usage settings](https://chatgpt.com/settings/usage). A usage limit pauses inference for that registration across restarts. Choose **Resume requests** after checking the limit. Helix cannot infer a reset time or remaining allowance from the token counters.
5. **Sign out** ends streams and attempts to revoke the renewable session before deleting the Keychain item. If revocation is unconfirmed, disconnect Helix in ChatGPT settings. If removal fails, unlock the login keychain and choose **Finish sign-out**. Signing out keeps chats, registration metadata and the installation ID for future sign-ins.

## Service contract

Create one `Provider::new(root)` per service. Clones share the state, refresh lock and cancellation token for each account. An exclusive file lease prevents another process from refreshing the same registration. The local `chatgpt/registrations.json` file contains the host ID, verified identity and registration mapping, catalog, capability status and aggregate counts. It uses owner-only permissions and atomic replacement. The **Helix ChatGPT** Keychain item is keyed by the installation ID, client ID and verified subject. Its access token, rotating refresh token, expiry, scopes and validated sign-in hint stay together. A rebuilt ad hoc binary may require a new Keychain approval.

`status()` is local. It returns the selected account ID in `account`, display label, saved accounts, connection and plan flags, `usage_limited`, `pending_removal`, `welcome`, model list, selected Astra slug in `model`, capability states, token usage and an optional `notice`. A stored connection records the last known session. Catalog and inference verify fresh access separately.

`command(name, args)` returns the current status or a user-facing error. Refresh status after a failure as the service may have disabled a credential or paused a registration.

| Command | Arguments and effect |
| --- | --- |
| `status` | Read the cached view without a network request. |
| `login` | Omit `account` to add an account. Supply its ID to repeat OAuth for a saved registration. |
| `cancel_login` | End the pending browser callback. |
| `select` | Choose a saved `account` for future work and refresh its catalog when connected. |
| `acknowledge` | Dismiss the first plan-usage confirmation. |
| `models` | Reload the visible catalog for `account` in server order. |
| `probe` | Supply `account` and a `kind` of `chat`, `web_search` or `persistent`. This consumes plan usage. |
| `resume` | Clear the local limit pause on `account` without making a generation request. |
| `logout` | Stop the selected registration's streams, revoke and delete credentials for `account`. |

`respond(account, request, events, cancel)` binds each request to a registration ID. Drain the bounded event receiver concurrently. Never expose raw events, encrypted reasoning, private identifiers or authorization URLs in diagnostics. Use the returned response only after a terminal `response.completed` event. Retain its ordered output items, including timing records, phases and encrypted reasoning, when appending tool results by call ID. Pass an input array and developer instructions. The adapter groups local functions in the `helix` namespace, includes encrypted reasoning, uses the same catalog slug for routing and model identification and sets `store=false` and `stream=true`. For native continuation send `reasoning.experimental.persistent.deadline="24h"` on each call. The adapter adds the hosted clock and rejects an expired input deadline. The service owns local continuation and public-topic isolation for web research.

For run-level usage, retain an `Attempts::default()` handle and call `respond_tracked(account, request, events, cancel, attempts.clone())`. Clones aggregate concurrent calls. Give unrelated runs separate handles. Read `attempts.snapshot()` even on failure or cancellation. Each dispatched Responses request, including an admission retry, increments `requests`. Catalog checks and local rejections are excluded. Terminal events settle reported `input_tokens`, `output_tokens` and `cached_tokens`, including billed usage from failed or incomplete responses. Each missing field has a separate counter. `missing_usage` counts attempts missing input or output. `incomplete` counts attempts missing any of the three fields once, including requests still in flight. Snapshots are cumulative and kept in memory. The service must persist each delta once and avoid adding the same terminal usage again.

Token totals include capability checks, child requests, admission retries and interrupted attempts. Missing fields are tracked separately. Cached tokens already count toward input. The displayed fraction is the sum of reported cached tokens divided by the sum of known input tokens. It is absent when no cache information or no positive input count exists. Explicit temporary refusals can retry twice with increasing delays before any output or usage. An interrupted stream is never silently replayed.

## Evidence and limits

- **Verified locally** with `cargo test -p helix-provider -j 2`. An in-memory vault and a private Unix-socket HTTP server simulate the external services. A real loopback callback, PKCE, a fixture-signed ID token, concurrent rotation, usage-limit recovery, cancellation, account isolation and a two-request Persistent check exercise the Rust adapter. The tests do not invoke the browser, Keychain or a live account.
- **Verified live, unauthenticated** on 19 December 2026. The production HTTP client validated [OpenAI discovery](https://auth.openai.com/.well-known/openid-configuration) and parsed the published JWKS. A request to the public models endpoint without credentials returned HTTP 401.
- **Blocked on user sign-in** for browser redirect, Keychain persistence, account catalog, real Astra output, native search and Persistent, usage and cache behavior. A synthetic response cannot establish these capabilities. To compare caching, repeat the same authorized operation with unchanged history immediately, after a pause and after restarting the service. Record elapsed time and usage deltas. Helix makes no warming requests.

Protocol references include [registration](https://developers.openai.com/siwc/token-sharing-open-source/sign-in), [sessions](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions), [inference](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference), [preview limits](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations), [recovery](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery) and [Persistent reasoning](https://developers.openai.com/api/docs/guides/persistent-reasoning).
