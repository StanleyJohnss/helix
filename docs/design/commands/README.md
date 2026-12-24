# Slash commands, saved prompts and Now

## Saved prompts

One Markdown file per prompt: `~/.helix/prompts/<name>.md` for all projects,
`<project>/.helix/prompts/<name>.md` for one. A project prompt with the same
name as a user prompt wins inside that project.

```markdown
---
description: Review a pull request
---
Review {{pr}} with attention to {{focus}}.
```

- The name is the file name: 1 to 64 characters, letters, digits, `-` and `_`,
  starting with a letter or digit.
- The header is optional. Only `description` is read; saving keeps the other
  lines.
- Arguments are the distinct `{{name}}` placeholders in the body, in order of
  first use. There is no separate list to keep in step with the text.
- A file is at most 64 KiB.

The service reads and writes the files. Nothing is added to the database or to
model context; a prompt reaches the model only as the message the user sends.

| Command | Input | Result |
| --- | --- | --- |
| `prompt.list` | `project?` (ID), `all?` | `{prompts, skills, issues}` |
| `prompt.save` | `name`, `body`, `description?`, `project?`, `previous?`, `version?` | the saved prompt |
| `prompt.delete` | `name`, `project?`, `version?` | `{}` |

A prompt is `{name, description, body, arguments:[name], project, version}`;
`project` is `null` for a user prompt. `prompt.list` returns user prompts plus
those of `project`, or of every project with `all:true`. Skills come from the
existing extension catalog for that project (`{name, description, source}`).
`version` is a digest of the file. Saving over or deleting a changed file fails.
`previous` renames. Saving a new name never overwrites another prompt.

## Slash list

`/` at the start of the message or of a line opens a list attached to the top of
the composer, never a floating window. The query is the text between `/` and the
caret. A space or a second `/` closes the list, so paths and prose stay prose.

| Key | Effect |
| --- | --- |
| ↑ ↓ | move |
| Return or Tab | choose |
| Esc | close and leave the text |

While an input method has marked text the list neither consumes keys nor changes.

Entries, in order: commands, saved prompts, skills.

- Commands: New Chat, Compact Context, Model and Effort, Save Draft as Prompt,
  Manage Prompts, Settings, Now. An entry that cannot run is not shown.
- A prompt without arguments replaces the `/query`. With arguments, the composer
  shows one field per argument; Return in the last field inserts the filled text.
  Nothing is sent without the user pressing Send.
- A skill replaces the `/query` with `Use the <name> skill. `.

**Save Draft as Prompt** takes the rest of the draft as the body and asks for a
name in the same place.

Prompts are searched and edited in **Settings → Prompts**. Quick Open lists them
once a query is typed.

## Now

One page for all chats, replacing the Questions page: that page was a list of
pending questions that only led to their chat, which is the first section here.
Keeping both would give two places to look for the same waiting work. ⌘3 moves
to Now.

Sections, each hidden when empty:

1. **Needs you**: open questions and approvals. Choosing one opens the chat at it.
2. **Working**: running, queued and paused tasks with the step they are on and
   their agent count. Stop, or Resume.
3. **Sleeping**: waiting tasks with what they wait for, the wake time and note.
   Wake, Stop.
4. **Commands**: background commands still running. Stop.
5. **Next**: upcoming schedules.
6. **Finished**: recent root tasks with the first lines of the result. The ones
   that ended since the last visit are marked new.

It is a ledger of strands: one row per thing, hairlines between sections, the
same state glyphs and hues as the rest of Helix. No cards, totals or charts.

| Command | Input | Result |
| --- | --- | --- |
| `overview` | `cursor?` | `{cursor, unchanged?, runs, commands, finished}` |

- `runs`: live root runs: `{id, thread, title, project, status, stage?, account,
  revision, started, wait_for?, wake_at?, wait_id?, wait_note?, agents, doing?}`.
  `doing` is one line from the latest visible message or tool call of the task
  and its agents.
- `commands`: running background commands: `{id, run, thread, title, command,
  started, controllable}`.
- `finished`: the latest 30 ended root runs: `{id, thread, title, project,
  status, ended, result}` with `result` at most 280 characters.

Questions, approvals and schedules already arrive in `snapshot`. An unchanged
cursor costs one comparison. The queries start from the status index or stop at
a fixed limit, and read events only for the rows returned. The interface asks
only while the page is open. The time of the last visit is a small file in the
interface's data folder.
