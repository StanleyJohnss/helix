# Hooks

Hooks run your own commands around Helix's work, for example to format files after an edit, to refuse some commands, or to play a sound when a task ends. They are off until you create `~/.helix/hooks.json`. Projects cannot add hooks.

```json
{
  "before_tool": [{"command": "~/bin/check-command", "tools": ["workspace"], "timeout": 10}],
  "after_tool": [{"command": "~/bin/format-changes", "tools": ["workspace"]}],
  "run_finished": [{"command": "afplay /System/Library/Sounds/Glass.aiff"}],
  "needs_you": [{"command": "~/bin/notify-phone"}]
}
```

| Event | When it runs |
| --- | --- |
| `before_tool` | Before a tool call. Exit status 2 blocks the call, and Astra gets the text from stderr as the reason |
| `after_tool` | After the result of a call that was not blocked is saved. Text on stdout is added to the result that Astra reads, as `hook` |
| `run_finished` | When a task completes, fails or is stopped |
| `needs_you` | When the lead agent asks a question. Questions from subagents still appear in the chat |

`command` runs in `/bin/sh` in the folder of the task, with the same environment as Bash and your normal access to the Mac. `tools` limits a tool hook to tools with these names, such as `workspace`, `document`, `gmail`, `screen` or `extensions`. Bash, file edits and Code Mode are all `workspace`; look at `args.op` to tell them apart. `timeout` is in seconds, from 1 to 600, and 30 if you leave it out. Changes to the file apply at once.

Each hook gets one JSON object on stdin:

- Always: `event`, `run`, `thread`, `cwd`, and `parent` for a subagent.
- Tool events: `operation`, `tool` and `args`. `after_tool` also has `result`, without images.
- `run_finished`: `status` and `error`.
- `needs_you`: `title`, and the ID of the `question`.

A refusal in a script can look like this:

```sh
#!/bin/sh
if grep -q 'git push'; then
  echo "Ask me before you push." >&2
  exit 2
fi
```

## What to expect

- Any other failure of a hook, a timeout included, appears in the chat and never blocks the call. A broken `hooks.json` turns the hooks off and is reported once per task, at its next tool call.
- Hooks for the same event run one after another, except for `run_finished` and `needs_you`. Stopping the task or sending a new message to it ends a tool hook and what it started, and skips the ones that would follow.
- Subagents and tool calls inside Code Mode run tool hooks too. `bash()` and `patch()` in a script run only `before_tool`, and `after_tool` follows once for the whole script. For a command in the background, `after_tool` runs when it starts and gets the job ID. Native video reads get no text from `after_tool`.
- `run_finished` and `needs_you` run in the service, so they also work with the window closed. They skip subagents and anything older than the last change to the file.
- Each hook runs at most once per event. If Helix stops in the middle, the outcome is shown as unknown. Updates wait for `run_finished` and `needs_you` hooks. A hook never causes a tool call to repeat.
- Helix keeps up to 16 KB of stdout and shows up to 1 KB of stderr.
- Protected Mode turns hooks off, stops the ones that run, and skips what happens meanwhile.
