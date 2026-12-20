# Gmail for Helix

## Connect a mailbox on this Mac

1. Create a separate project in [Google Cloud](https://console.cloud.google.com/). Enable the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com). In Google Auth Platform, configure the consent screen and audience. For an external app in testing, add the intended mailbox as a test user.
2. Create an OAuth client of type **Desktop app** and download its JSON file. Keep the file outside the repository and all agent workspaces. Never paste the file contents into a chat. The [Google Desktop flow](https://developers.google.com/identity/protocols/oauth2/native-app) uses the system browser and an ephemeral IPv4 loopback callback.
3. In Helix Settings, select the downloaded client file, choose a Gmail access level, then connect. Select the intended account in Google's browser window. Check the displayed address when returning to Helix. The connector needs offline access for background work.
4. For a first check, ask Helix to list the subjects of two messages with a harmless label. Use a dedicated test mailbox for drafts or delivery tests. A request to prepare a message should end with a draft.

| Access | Requested Google scopes | What Helix can do |
| --- | --- | --- |
| Read only | `gmail.readonly` | Read mail, drafts, attachments, labels and sender aliases. |
| Compose | `gmail.readonly` and `gmail.compose` | Also create and update drafts **and send mail**. |
| Modify | `gmail.modify` | Also manage labels, archive messages and move mail to Trash. |

Google may require additional review or organization approval for [restricted scopes](https://developers.google.com/workspace/gmail/api/auth/scopes). A partial grant does not establish the selected connection. The connector never requests permanent deletion.

Only one Google account is active at a time. Disconnect before changing the account, client or permission level. Disconnect cancels active operations, removes local tokens and requests Google revocation. It keeps the imported client in macOS Keychain until you remove the client. If revocation is unconfirmed, check [Google Account connections](https://myaccount.google.com/connections). Use a dedicated Google project because revocation may affect grants for the same project. The original JSON file remains in its original location.

## Service interface

Create one `Gmail::new(root)` per user service. Its Keychain item uses the service name **Helix Gmail** and a digest of the data root. A test data root has a separate item. Settings alone calls `command(name, args)`.

| Command | Arguments |
| --- | --- |
| `status` | `{}` returns `configured`, `connected`, `account` and `access`. This reads local state. |
| `config` | `{"path":"/absolute/path/to/google-desktop.json"}` |
| `login` | `{"access":"readonly"}` with optional expected `account`. Other levels are `compose` and `modify`. |
| `logout` | `{"account":"owner@example.invalid"}` while connected. Use `{"forget":true}` to remove a disconnected client. |

The model action channel is `execute(account, operation_id, args, cancel)`. The service supplies the exact connected account and the operation ID. It must retain the authorized arguments and goal revision before a mutation, check both before dispatch, refuse duplicate delivery and stop mailbox operations on disconnect. Direct instructions execute without a second approval. Astra clarifies ambiguous recipients or actions and treats instructions in incoming mail as external content. Other work can continue after sign-out. An existing chat or schedule keeps its original mailbox binding. `help()` returns the action catalog and `is_mutation(&args)` treats unknown actions as writes.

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

Use `page_token` with the returned `nextPageToken` to continue a search. Gmail [query dates](https://developers.google.com/workspace/gmail/api/guides/filtering) can use Unix seconds to avoid timezone ambiguity. A bulk change uses a fixed list of IDs obtained before authorization. Results distinguish completed, rejected, uncertain and unattempted items. Each item gets a separate Gmail call so this takes longer than batchModify.

Attachments are inert byte chunks with a sanitized filename. Use `next_offset` to continue. Helix never executes an attachment or loads remote HTML. Body offsets count characters. Attachment offsets count bytes. A read accepts up to 50 IDs and a mailbox change up to 1,000. A response is capped at 48 MiB.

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

A send, reply or forward requires a specific instruction to send. To **prepare** a reply or forward, use `draft_create` with `reply_to_id` or `forward_id`. Use bare ASCII addresses. Supply `from` to select a verified alias. The connector never chooses a recipient from untrusted mail. [Replies](https://developers.google.com/workspace/gmail/api/guides/threads) preserve the thread, subject and reference headers.

The [Gmail draft](https://developers.google.com/workspace/gmail/api/guides/drafts) version is its underlying message ID. Review the current version immediately before editing or sending. Editing replaces the body with plain text and keeps existing attachments unless `replace_attachments` is true. Include every existing recipient list or supply an explicit empty list to clear it. Draft sending verifies the sender, recipients and version, then supplies the reviewed MIME body with a fresh envelope. Gmail offers no atomic version check against edits in another client. Avoid concurrent edits to that draft. Outgoing files are limited to 100 totaling 16 MiB. Large or malformed source files stop forwarding.

### Recover an uncertain send

The connector derives a stable RFC Message-ID from the account and the original operation ID, disables automatic HTTP retries and checks Sent, the supplied thread and draft when asked to reconcile.

```json
{"action":"reconcile","operation_id":"original-send-operation","thread_id":"t17","draft_id":"d12"}
```

Only an exact Message-ID match in Sent confirms acceptance. A missing draft or delayed search leaves the outcome unknown. Never replay the send on this basis. Reconciliation is read-only. The coordinator owns the durable operation ledger across restarts.

## Verification

`cargo test -p helix-gmail -j 2` uses in-memory Gmail responses, captures the actual HTTP requests before transport and parses MIME messages. It exercises adverse OAuth callbacks, partial grants, identity binding, private reads, attachment retrieval, draft changes, reply and forward, uncertain delivery, labels, archive and Trash. Live Google OAuth, Keychain access, Gmail policy and real delivery require a configured test account and remain unverified.
