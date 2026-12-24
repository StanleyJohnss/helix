# Rewind and single-file discard

Rewind records live under `rewinds/` in the service data directory. No database migration is required.

## Rewind

From a message that started a turn. The runs from that message on move, with their memory blocks and revisions, to a new chat named `<title> (before rewind)`. Nothing is deleted, so the abandoned branch stays readable and `rewind.undo` moves it back.

File restore is optional. The target is the first snapshot Helix took for the moved runs, before their first command or edit. The preview lists every path that differs from the current folder, including edits made by you since. The chat moves and a record is written before any file changes, so an interrupted restore can be undone. Snapshots of turns older than 30 days expire, and the preview says when that limits the restore. A safety snapshot is saved first; undo merges it back three-way and leaves later edits in place as conflicts.

Refused while work is active in the chat, and for file restore, in the same folder. Sent mail, web and browser actions, scheduled tasks and files outside the folder are listed as not undone.

## Discarding one file

The Changes panel sends `project.discard` with the file's reviewed digest. A file that changed since the review is skipped with a reason.
