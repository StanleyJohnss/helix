# Security work log

These are historical findings. See the [runtime guide](runtime.md) for current access and the [security policy](../SECURITY.md) to report a problem.

## Account and task state

The first review added OAuth `state` checks and reserved part of each task’s budget for its parent agent. The service later began [collecting project instructions](runtime.md#instructions-and-temporary-files) on the owner’s behalf. Instructions in files remain subordinate to the user’s request.

The service introduced a common policy check for tool calls, including Code Mode callbacks and subagents. It recorded the class, layer and decision in the audit table without copying tool arguments. A later review added explicit classification for each operation so that an unknown operation would fail.

## Working copies

The service used APFS `clonefile` to create a working copy and a baseline for each linked project. **Trust Project** let tasks work in the original folder. Turning trust off stopped tasks that used the original. Commands can still access other files on the Mac. See [working copies and changes](../macos/UI/README.md#working-copies-and-changes).

A review of the **Changes** panel led to several fixes.

- Calculate each file’s hash, diff and status from one read. A file could change between separate reads.
- Leave files unselected by default. Clear the selection when the hash changes and skip files that the owner could not review.
- Open files with `O_NOFOLLOW` and check for conflicts with edits in the original.
- Hold a project lock while creating, refreshing, applying or resetting a copy. Refresh individual files to preserve the copy’s Git metadata and build caches.

At the time of that review, a copy with local edits could fall behind the original. Comparing large projects held the database lock, and project MCP configurations tied to the original path could miss the copy. See the [current MCP configuration guide](../crates/extensions/README.md).

## Signing and recovery

The build moved update signing keys outside the checkout to `~/Library/Application Support/org.helix.signing/<channel>/`. It refused to overwrite a key or choose between two existing keys. The working copy excluded `.helix-local`. See [local updates](../crates/updater/README.md#local-channel).

The service added cleanup after cancellation and recovery after a crash. A review found that a child could exit and leave another process behind before the signal arrived. The worker began stopping descendants as it found them and reporting incomplete cleanup.

## Attachments and interactive replies

A linked attachment could point to a file outside the working folder. The review added checks for the resolved target and for a link replacing a file between validation and reading. The file picker also stopped accepting Finder aliases.

A separate review found that HTML replies could initiate network activity through WebRTC and link hints when opened. The [interactive reply renderer](../macos/Artifacts/README.md) added request blocking and disabled WebRTC. The test reports when it cannot observe DNS traffic. Exported HTML runs under the external browser’s own settings.
