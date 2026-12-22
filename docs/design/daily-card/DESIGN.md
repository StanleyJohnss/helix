# Daily card

A pad bound by the coil, on the empty chat. The binding stays, the paper changes
with the kind of card. `index.html` holds the three directions that were compared.

| Kind | Paper | Example |
|---|---|---|
| Fact | Plain page, pencil sketch | The moth in the logbook |
| Number | Graph paper, large figure | 304 matchboxes |
| Tip | One line in the logo's colors | Say what done looks like |
| Phrase | Ruled page, monospaced, **Copy phrase** | A question to paste into a chat |

Built: bundled cards, one per day by local date. The arrow turns the page, × hides
the pad and **View → Daily Card** brings it back. No network and no model requests.
Sources are in `macos/UI/DailyCards.swift` and open only on a click.

The two parts below are proposals. Neither is built.

## Proposal 1: a tip about your own work

**Switch.** Settings → ChatGPT, “Daily tip from your chats”, off by default. The text
beside it lists what is sent. Turning it off deletes the stored tip.

**When it runs.** On the first empty chat of a new day, if the switch is on and
ChatGPT is connected. Never in the background, so a day without Helix costs nothing.
The bundled card shows at once. The tip becomes the next page and never replaces
a page being read.

**Cost.** One request a day to Astra at low effort, charged to the same plan. Input is
capped at 6,000 characters, roughly 1,500 tokens in English and more in Russian.
Output is about 60 tokens plus the reasoning that low effort uses. ChatGPT does not
report the price of one request as a share of the plan, so Helix can show the tokens
but not a percentage. A failure is not retried until the next day.

**What is sent.** Up to 8 chats from the last 7 days that belong to the connected
account. For each: its title and the first 300 characters of your latest message.
Not sent: replies, command output, files, attachments, folder paths, project names,
working memory, mail. Chats with Gmail connected and scheduled runs are left out.
Messages that look like they hold a key or a password are dropped. The filter can
miss one, so the switch text says that message excerpts are sent.

**Caching.** One owner-only file, `daily-tip.json`, in the Helix folder: the date, the
account, the tip, the chat IDs used and the token counts. No database migration.
The usage ledger ties each request to a run, so these tokens get their own line
in Usage and Activity. The date is written before the request, so a crash cannot
cause a second one that day. Deleting a chat used for the tip deletes the tip.

**Prompt injection.** Messages can contain pasted text from anyone.

- The request has no tools, no history and no memory. It follows the path of
  `src/titles.rs`, which already does this for chat titles.
- Excerpts go in the user message as JSON strings. The instructions say to treat
  them as data.
- The reply must be a title of up to 40 characters and a text of up to 130. Control
  characters, links, code marks and extra lines reject it, and the bundled card stays.
- It renders with `Text(verbatim:)`. The page has no button except “Why this tip?”,
  which lists the chats used. The tip never enters a chat or another request.
- What remains: a hostile paste could still bend the wording of one sentence.
  It cannot act or send anything anywhere.

**Size.** One Rust module beside `titles.rs`, one IPC command, a switch, a fifth paper
and fixture tests. Real requests need your approval before testing.

## Proposal 2: news

**Source.** Four options:

| Option | Cost to you | Privacy | Risk |
|---|---|---|---|
| **A. A signed file you both edit (recommended)** | Someone writes 1 or 2 items a week | The host sees an IP address once a day | Low, the text is yours |
| B. News only inside app updates | Same writing, stale between releases | Nothing new | Lowest |
| C. RSS from publishers | None | Each publisher sees the address | Remote text by strangers, uneven quality |
| D. Astra searches the web | Plan usage every day | The query goes through ChatGPT | Injection and wrong claims |

**How A works.** A static `news.json` next to the app updates, signed with the update
key. The service asks for it at most once a day, only while the switch “AI news” is
on. Off by default. The request carries no account, identifier or cookie, and
everyone gets the same file. Nothing is requested when the switch is off.

**Handling the file.** HTTPS only, no redirects to another host, 64 KB limit, signature
checked before parsing. Fixed fields: title, text, source name, link, date, expiry.
The same length and character checks as the tip, plain text only, no images. A link
must be HTTPS, shows its host and opens in your browser on a click. Items expire
after 7 days. A bad file is ignored and the bundled cards stay.

**Order in the pad.** At most one news page a day, after the page of the day, on
newsprint with its date.

## Decisions needed

1. Build the tailored tip with this data, or titles only? Titles only sends less and
   gives vaguer tips.
2. News: A, B, or none? A needs someone who writes it.
