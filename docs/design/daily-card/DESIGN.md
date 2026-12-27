# Daily card

A pad bound by the coil, on the empty chat. The binding stays, the paper changes
with the kind of card. `index.html` holds the three directions that were compared.

| Kind | Paper | Example |
|---|---|---|
| Fact | Plain page, pencil sketch | The moth in the logbook |
| Number | Graph paper, large figure | 304 matchboxes |
| Tip | One line in the logo's colors | Say what done looks like |
| Phrase | Ruled page, monospaced, **Copy phrase** | A question to paste into a chat |

New installations start with the card hidden. When enabled, the deck shows a random
page at launch and in each new chat. No page repeats until you’ve seen them all.
The arrow turns the page, × hides the pad and **View → Daily Card** brings it back.
Bundled cards use no network or model requests.
Sources are in `macos/UI/DailyCards.swift` and open only on a click.

The tip below is built. The news part is a proposal.

## A tip about your own work

Built in `src/tips.rs`. It has only run against the test fixture so far.

**Switch.** Settings → Appearance, “Daily tip from your chats”, off by default. The text
beside it lists what is sent. Turning it off deletes the stored tip.

**When it runs.** On the first empty chat of a new day, if the card is visible, the switch is on and
ChatGPT is connected. Never in the background, so a day without Helix costs nothing.
The bundled card shows at once. The tip becomes the next page, marked by a dot on the
arrow, and never replaces a page being read. A tip that is already there when an empty
chat opens goes on top. Switching the account or turning the switch off removes it from
the pad at once.

**Cost.** One request a day to Astra at low effort, charged to the same plan. Input is
at most about 4,500 characters, roughly 1,100 tokens in English and more in Russian.
Output is about 60 tokens plus the reasoning that low effort uses. ChatGPT does not
report the price of one request as a share of the plan, so Helix can show the tokens
but not a percentage. A failure is not retried until the next day. ChatGPT can refuse a
request before any work starts, for example when it is busy or the sign-in needs renewal.
As with every Helix request, up to three such refusals are followed by another attempt.

**What is sent.** Up to 8 chats from the last 7 days that belong to the connected
account. For each: its title and the first 300 characters of your latest message.
Not sent: replies, command output, files, attachments, folder paths, project names,
working memory, mail. A chat is left out if Gmail was used in it, if a schedule ran in
it, or if its title or latest message looks like it holds a key, a password or a card
number. Every
chat inherits a connected mailbox, so the connection alone does not exclude it. The filter can
miss one, so the switch text says that message excerpts are sent.

**Caching.** One owner-only file, `daily-tip.json`, in the Helix folder: the date, the
account, the tip, the chat IDs used and the token counts. No database migration.
The usage ledger ties each request to a run, so these tokens get their own line
in Activity → Usage. The date is written before the request, so a crash cannot
cause a second one that day, and neither can a flight west. Deleting a chat used for the tip deletes the tip.

**Prompt injection.** Messages can contain pasted text from anyone.

- The request has no tools, no history and no memory. It follows the path of
  `src/titles.rs`, which already does this for chat titles.
- Excerpts go in the user message as JSON strings. The instructions say to treat
  them as data.
- The reply must be a title of up to 36 characters and a text of up to 118. Control
  characters, links, code marks and extra lines reject it, and the bundled card stays.
- It renders with `Text(verbatim:)`. The page has no button except “Why this tip?”,
  which lists the chats used. The tip never enters a chat or another request.
- What remains: a hostile paste could still bend the wording of one sentence.
  It cannot act or send anything anywhere.

**Checks.** `cargo test -p helix tips` covers the switch, the data sent, one request a
day, deletion and the reply rules. `check-daily.sh` covers the order of pages.

## Proposal: news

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

## Decision needed

News: A, B, or none? A needs someone who writes it.
