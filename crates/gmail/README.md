# Gmail for Helix

## Connect a mailbox on this Mac

1. Create a separate project in [Google Cloud](https://console.cloud.google.com/). Enable the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com). In Google Auth Platform, configure the consent screen and audience. For an external app in testing, add the intended mailbox as a test user.
2. Create an OAuth client of type **Desktop app**. In **Settings → Gmail**, paste the client ID and the secret if your client requires one, or use **Import JSON…** with the downloaded desktop client file. A symlink works. Keep the file outside the repository and all agent workspaces. Never paste credentials into a chat. Helix saves imported details in Keychain immediately and entered details after a successful sign-in.
3. Review **Access**. New connections default to **Manage mail**. Optionally enter an email address to require that account. Click **Connect Gmail** and select the intended account in Google's browser window. The [Google Desktop flow](https://developers.google.com/identity/protocols/oauth2/native-app) uses PKCE and an ephemeral IPv4 loopback callback. Check the displayed address when returning to Helix. The connector needs offline access for background work.
4. For a first check, ask Helix to list the subjects of two messages with a harmless label. Use a dedicated test mailbox for drafts or delivery tests. A request to prepare a message should end with a draft.

| Access | Requested Google scopes | What Helix can do |
| --- | --- | --- |
| Read only | `gmail.readonly` | Read mail, drafts, attachments, labels and sender aliases. |
| Drafts and sending | `gmail.readonly` and `gmail.compose` | Also create and update drafts **and send mail**. |
| Manage mail | `gmail.modify` | Also manage labels, archive messages and move mail to Trash. |

Google may require additional review or organization approval for [restricted scopes](https://developers.google.com/workspace/gmail/api/auth/scopes). A partial grant does not establish the selected connection. The connector never requests permanent deletion.

To change access, choose a new level and click **Update access**. Google asks for consent for the same mailbox. Until authorization succeeds, chats and schedules keep the current access. Helix checks the returned scopes, address and offline grant before replacing the session. It lets a write in progress finish, drops old local tokens and clears cached attachments. **Sign in again** renews the same level.

Only one Google account is active at a time. Disconnect before changing the account or desktop client. Disconnect cancels active operations, removes local tokens and requests [Google revocation](https://developers.google.com/identity/protocols/oauth2/native-app#tokenrevoke). Revocation can invalidate every grant for the same Google project, including a replacement session. Helix therefore requests it on disconnect only. Changing the level limits Helix’s actions but may leave older grants at Google. Check [Google Account connections](https://myaccount.google.com/connections) if needed. The saved client stays in macOS Keychain until you remove it. The original JSON file remains in its original location.

## Personal builds

Set `HELIX_GOOGLE_CLIENT_ID` when running `scripts/build.sh` to prefill a public desktop client ID on this Mac. The build stores it in `HelixGoogleClientID` in the signed app’s `Info.plist`. Anyone with the app or a staged update can read it. Omit the variable when distributing builds. Fixtures ignore it. Never include a secret or token in build settings. Enter a required secret once in Settings. You can override the bundled ID by entering a different ID or importing JSON. An existing Keychain client takes priority on subsequent launches and updates.

## Service interface

Create one `Gmail::new(root)` per user service. Its Keychain item uses the service name **Helix Gmail** and a digest of the data root. A test data root has a separate item. Settings alone calls `command(name, args)`.

| Command | Arguments |
| --- | --- |
| `status` | `{}` returns `configured`, `connected`, `account` and `access`. This reads local state. |
| `config` | Supply an absolute `path` to a Google Desktop JSON file or a `client_id` and optional `client_secret` while disconnected. |
| `login` | Supply `access` (`readonly`, `compose` or `modify`). On first sign-in, an expected `account` and the client fields from `config` are optional if a client is saved. While connected, pass the current `account` and omit client fields to renew or change access. |
| `logout` | `{"account":"owner@example.invalid"}` while connected. Use `{"forget":true}` to remove a disconnected client. |

The service calls `execute_with_intent(account, operation_id, args, cancel, begin_write)`. The connector checks the connected mailbox, granted Google scopes, address list, draft version and request body first. Immediately before the first write, the service checks the current task revision and records the operation once. A failed check stops dispatch. An existing chat or schedule keeps its mailbox binding after sign-out. Astra follows the owner's instructions and clarifies ambiguous recipients or actions. Incoming mail supplies information, never permission.

For a mutation, `write_outcome(&result)` distinguishes validation and read failures before dispatch (`NotStarted`), an explicit client error (`Rejected`), an acknowledged request (`Confirmed`), mixed known results (`Partial`) and a possible change without confirmation (`Unknown`). An uncertain delivery requires reconciliation. Further changes to drafts or labels can use the latest mailbox state.

Each object below illustrates an individual call's `args`. IDs and addresses are fictional. Obtain IDs from prior results in the same account.

### Read and organize

```json
[
  {"action":"search","kind":"threads","q":"in:inbox newer_than:7d","max_results":10},
  {"action":"thread","id":"t17","headers_only":true},
  {"action":"message","ids":["m17","m18"],"limit":4000},
  {"action":"attachment","id":"m17","attachment_id":"a23","offset":0,"limit":8192},
  {"action":"label_create","name":"Review","color":{"backgroundColor":"#ffffff","textColor":"#000000"}},
  {"action":"modify","ids":["m17","m18"],"add":["Label_1"],"remove":["UNREAD"]},
  {"action":"archive","ids":["m17"]},
  {"action":"trash","ids":["m18"]}
]
```

Use `page_token` with the returned `nextPageToken` to continue a search. Gmail [query dates](https://developers.google.com/workspace/gmail/api/guides/filtering) can use Unix seconds to avoid timezone ambiguity. For changes, pass up to 1,000 message or thread IDs. Optional fields set to `null` behave like omitted fields.

A `message` or `thread` read accepts up to 50 IDs. Helix fetches up to eight items at once and returns them in the requested order. If one read fails, its entry in `items` holds the ID and an error. A single `id` still returns the item or fails directly. Cancellation and disconnect stop the whole read, including pending retries.

After HTTP 429, Helix retries only the affected read up to twice, waiting at least one second and then two. A longer `Retry-After` takes precedence. If it exceeds the client's 45-second request timeout, Helix reports the error without retrying early. Writes never use these retries. The client [requests gzip compression](https://developers.google.com/workspace/gmail/api/guides/performance#compression_using_gzip). The 48 MiB response limit applies after decompression and to the combined read results.

For multiple messages, label changes and archive use [messages.batchModify](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/batchModify). A successful response has no per-message receipts. `batch_accepted` identifies that selection.

For threads and Trash, Helix sends [HTTP batches](https://developers.google.com/workspace/gmail/api/guides/batch) of up to 50 items to `https://gmail.googleapis.com/batch/gmail/v1`. Each part counts against Gmail's quota. Helix matches replies by `Content-ID` even when they arrive out of order. Missing or duplicate identifiers leave the affected operations unconfirmed. Results distinguish completed, rejected, uncertain and unattempted items.

On rejection, Astra gets the HTTP status, Google's reason code and a brief message when available. Helix retains setup links from Google and omits request URLs, authorization headers and credential-bearing query strings. If a partial result has uncertain items, `outcome_error` describes why and `outcome_unknown` holds their IDs. Check the current state before retrying.

Use `next_offset` to continue an attachment read. Gmail returns the [attachment body](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages.attachments/get) in one request. Helix keeps up to four recently paged attachments in memory for the connected session, up to 16 MiB each. Sign-out discards the cache. Helix never executes an attachment or loads remote HTML. Body offsets count characters. Attachment offsets count bytes.

### New mail for schedules

`new_mail(account, query, cursor, now, cancel)` finds messages that arrived since `cursor` and match a Gmail search. It reads only. The first call records the mailbox's current [history](https://developers.google.com/workspace/gmail/api/guides/sync) position and reports nothing. The [schedule triggers](../calendar/README.md#triggers) call it about once a minute per trigger.

| Step | When | [Quota units](https://developers.google.com/workspace/gmail/api/reference/quota) |
| --- | --- | --- |
| `history.list` | Every check | 2 |
| `messages.list` with the search | After any new message, and in checks during the next 5 minutes if it did not match | 5 per page, up to 2 pages |
| `messages.get`, sender and subject only | For each of the first 50 matches in a check | 20 |
| `getProfile` | On the first check and after an expired position | 1 |

An idle mailbox uses about 2,900 units a day per trigger. Google allows 6,000 units per minute for each user. No check makes a model request.

- Drafts and mail sent from the account do not count, unless it also lands in the inbox.
- Search can lag behind history, so an unmatched new message is searched again for 5 minutes. A message that starts to match later, for example after you add a label, does not start a run.
- If Google has dropped the history position, usually after a week or more, the check goes through the newest 200 matches received since 10 minutes before the last check. It skips messages it reported before. Mail beyond that is not reported.
- The search reads the newest 1,000 matches. A new message with more than that many newer matches above it is missed, for example one imported with an old date or one from a large backlog.

### Draft and send

```json
[
  {"action":"draft_create","to":["reviewer@example.invalid"],"subject":"Meeting notes","body":"Here are the notes.","attachments":[{"message_id":"m17","attachment_id":"a23"}]},
  {"action":"draft","id":"d12"},
  {"action":"draft_update","id":"d12","version":"v1","to":["reviewer@example.invalid"],"subject":"Meeting notes","body":"The amended notes are attached."},
  {"action":"draft_send","id":"d12","version":"v2","to":["reviewer@example.invalid"]},
  {"action":"send","to":["owner@example.invalid"],"subject":"Test","body":"Delivery check."},
  {"action":"reply","id":"m17","to":["reviewer@example.invalid"],"body":"Thank you."},
  {"action":"forward","id":"m17","to":["reviewer@example.invalid"],"body":"Please review the original attachments."}
]
```

Send, reply, forward and `draft_send` run without a separate confirmation step, and drafts are written to Google. To **prepare** a reply or forward, use `draft_create` with `reply_to_id` or `forward_id`. Each address can include a display name, for example `Example Person <recipient@example.invalid>`. Supply `from` to select a verified alias. Draft and alias checks compare addresses without regard to case. [Replies](https://developers.google.com/workspace/gmail/api/guides/threads) preserve the thread, subject and reference headers. Identifiers that are not valid in the original are left out.

The [Gmail draft](https://developers.google.com/workspace/gmail/api/guides/drafts) version is its underlying message ID. Review the current version immediately before editing or sending. Editing replaces the body with plain text and keeps existing attachments unless `replace_attachments` is true. Include every existing recipient list or supply an explicit empty list to clear it.

Draft sending verifies the sender, recipients and version, then supplies the reviewed MIME body with a fresh envelope. If a Gmail web draft omits `From`, Helix uses the connected account or the verified alias specified in `from`. An existing sender must match. Gmail offers no atomic version check against edits in another client. Avoid concurrent edits to that draft. Outgoing files are limited to 100 totaling 16 MiB. Large or malformed source files stop forwarding.

### Recover an uncertain send

The connector derives a stable RFC Message-ID from the account and the original operation ID, disables automatic HTTP retries and checks Sent, the supplied thread and draft when asked to reconcile.

```json
{"action":"reconcile","operation_id":"original-send-operation","thread_id":"t17","draft_id":"d12"}
```

Only an exact Message-ID match in Sent confirms acceptance. A missing draft or delayed search leaves the outcome unknown. Never replay the send on this basis. Reconciliation is read-only. The coordinator owns the durable operation ledger across restarts.

## Verification

`cargo test -p helix-gmail -j 2` uses in-memory Gmail responses, captures the actual HTTP requests before transport and parses MIME messages. It exercises client-file symlinks, adverse OAuth callbacks, partial grants, identity binding, error links, private reads, out-of-order results, throttling and cancellation, attachment retrieval, draft changes, missing and conflicting draft senders, reply and forward, uncertain delivery and reordered batch replies for archive and Trash. Live Google OAuth, Keychain access, Gmail policy and real delivery require a configured test account and remain unverified.
