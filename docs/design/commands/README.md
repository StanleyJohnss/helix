# Slash commands and saved prompts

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

- Commands: New Chat, Compact Context, Model and Effort, Review Changes, Save
  Draft as Prompt, Manage Prompts, Settings. An entry that cannot run is not
  shown. **Review Changes** needs a project and gives way to a saved prompt
  named `review`.
- A prompt without arguments replaces the `/query`. With arguments, the composer
  shows one field per argument; Return in the last field inserts the filled text.
  Nothing is sent without the user pressing Send.
- A skill replaces the `/query` with `Use the <name> skill. `.

**Save Draft as Prompt** takes the rest of the draft as the body and asks for a
name in the same place.

**Review Changes** asks what to review in the same place: uncommitted changes, the
branch against its base, or one commit, with an optional note on what to look at.
**Start Review** sends the request. When the composer already holds something the
button is **Insert**, and nothing is sent. The request is an ordinary message
(`macos/UI/Review.swift`): Astra starts one new agent with it and answers in the
chat. **Review…** in the Changes panel opens the same step and always uses the
built-in request.

Prompts are searched and edited in **Settings → Prompts**. Quick Open lists them
once a query is typed.
