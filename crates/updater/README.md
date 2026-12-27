# Helix updates

The service prepares a signed replacement in the background. The interface requests installation when the user chooses **Update & Restart**. Compilation never runs inside the app. A busy run can reach its next safe boundary before the service exits.

## Local channel

```sh
scripts/build.sh --release
# After making changes, stage the next build without replacing the running app.
scripts/build.sh --release --update
```

The default source is `Updates/latest.json` next to the running application, typically `dist/Updates/latest.json`. A [user installation](../../desktop/README.md#install-one-copy-for-your-user) at `~/Applications/Helix.app` uses `~/Applications/.helix-update-feed.noindex/latest.json`. The service selects this fixed directory only when the signed app declares support for it and runs at that exact location. The build writes a versioned ZIP before atomically replacing the manifest. Run from a writable, stable location. The updater never asks for administrator access. It needs space for the compressed download, a prepared app and the copy retained for recovery.

The service checks at startup and listens for changes to the local feed through macOS file system events. It checks again hourly in case an event was missed. If macOS cannot start the event stream, Helix checks every seven seconds. A manual check always reads the feed. Download and verification progress goes straight to the service as it changes.

Fixture bundles are local only and use their own channel. For a custom HTTPS server, set `HELIX_UPDATE_FEED` to a direct manifest URL on every build. The updater resolves the signed archive filename beside that manifest. It rejects credentials in URLs and follows redirects only for the built-in GitHub Releases channel.

The build stores the private signing seed outside the checkout, at `~/Library/Application Support/org.helix.signing/update/channel.key`, with mode 0600 under private directories. The test channel uses `org.helix.signing/update-fixture`. Each macOS user has one key per channel. Back up the `org.helix.signing/update` folder privately, along with the build counter in `.helix-local/update/last-build`. Other build records also stay in `.helix-local`, which belongs outside Git. New builds need the original key. Loss of the key requires a manual installation of a newly trusted build. Only a public key is embedded in Helix.

## GitHub Releases

Run `scripts/build.sh --github` in a clean checkout of the approved source on each supported Mac architecture. This builds an optimized distribution archive with **Developer ID Application** signing. Set `HELIX_SIGN_IDENTITY` to select a specific identity if needed. Leave `HELIX_UPDATE_FEED` unset. The command only prepares files. It leaves your installed copy and its update channel alone.

Back up `~/Library/Application Support/org.helix.signing/update-github/` and `.helix-local/update-github/last-build` privately. Keep the same update key and Apple team for future builds of each architecture. Changing them requires a new installation, and macOS may ask for permissions again.

1. In `dist/GitHub/`, find `latest-aarch64.json` for Apple silicon or `latest-x86_64.json` for Intel. Use the exact `Helix-<build>-<arch>.zip` named in its `release.file` field. The same ZIP works for first installs and updates.
2. Complete the [distribution checks](../../CONTRIBUTING.md#before-the-first-public-release), including notarization. Verify the extracted app with `codesign --verify --deep --strict Helix.app`. Repacking the archive invalidates the signed digest.
3. After release approval, sign and verify the tag as described in [AGENTS.md](../../AGENTS.md#release-signing). Use `gh release create --verify-tag` with the verified tag, matching source and both assets for each supported architecture. Keep their filenames intact. A source-only release marked **Latest** would hide the update files.

The service checks [the latest release](https://github.com/StanleyJohnss/helix/releases/latest) about hourly and on request. It uses [GitHub’s direct asset links](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases) and follows HTTPS redirects to the tagged release and GitHub’s asset storage. The files must be public because the service sends no GitHub credentials. Install the first distribution build manually in a writable folder. Personal Apple Development builds continue to check their local channel.

## Activation and recovery

- The service checks the Ed25519 signature, SHA-256 digest, app identity, native architecture, minimum macOS version and strictly increasing build. A second digest binds the prepared tree to the signed manifest. Only regular files are accepted. The current ZIP and expanded tree limits are each 320 MiB, with at most 2,048 files.
- A queued restart waits for active jobs and other service work to finish. The service notifies the interface when it can try again. If the interface quits while waiting, the service cancels the queued restart after 16 seconds without a connection or snapshot and resumes dispatch.
- The helper verifies the prepared bundle again before accepting the handoff. macOS checks the nested signatures. Every update must keep the same Ed25519 channel and signing type (ad hoc, Apple Development or Developer ID Application). Both Apple [signing requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) also require the original team. Apple Development builds are for local use only and must omit the debugger entitlement `com.apple.security.get-task-allow`. Switching signing types requires a separate installation even if the team stays the same.
- The helper waits for both old process locks to clear. It atomically exchanges the application with its prepared sibling using `RENAME_SWAP`. It launches the new service and UI directly. A successful connection produces a health receipt bound to those two child processes.
- The replacement service keeps SQLite migration and interrupted-work recovery in one uncommitted transaction while the new interface reads its first snapshot. If the interface fails before acknowledgment, closing the service rolls back this transaction. Solving a later compatibility problem still requires a matching data backup. Keep the previous data directory before a manual downgrade.
- If startup fails, the helper can stop only its own replacement processes. It reacquires both locks, swaps the old bundle back and reopens it even if saving the rollback record fails. Helix reports a restored app only when it has that record. A recorded failure holds the build for explicit retry. A refused local archive also waits for a retry or a change to the feed. If a lock remains occupied, close the other app copy before retrying. The helper never opens, deletes or restores the service database.
- `last-update.json` under the app data directory records the previous app path. The prepared app and the backup use `.helix-update-*.noindex/Helix.app.noindex`. Only the live side of the swap has an `.app` suffix. The signed ZIP still contains `Helix.app`. For manual recovery, restore the recorded bundle with the name `Helix.app` and its matching data backup. Earlier backups keep their original paths. Avoid launching them alongside the current app. Once a replacement is healthy and data has been backed up, review the backup path and remove unwanted app copies or old channel ZIPs manually. For a manual downgrade or schema change follow the [backup and recovery guide](../../desktop/README.md).

## Isolated verification

```sh
cargo test --locked -p helix-updater
scripts/build.sh --fixture
scripts/build.sh --fixture --update
/usr/bin/python3 -B scripts/update_smoke.py
/usr/bin/python3 -B scripts/update_smoke.py --busy
/usr/bin/python3 -B scripts/update_smoke.py --draft --busy
/usr/bin/python3 -B crates/updater/tests/rollback.py
```

The smoke test uses private copies of the actual fixture bundles and verifies an editor draft after relaunch. The rollback test uses a separate temporary key and application directory. It alters the ZIP, tries a downgrade, and then signs a candidate whose interface exits immediately. It checks the restored build and original test project. These checks require no signing identity, registration, administrator access, publishing or device settings. Live HTTPS distribution, a Developer ID team and notarization require separate validation.

On 19 December 2026 two earlier optimized test builds on this Apple silicon Mac reached the new window's service acknowledgment 691 and 710 ms after the install action. The native editor then showed the same draft in checks at 1.22 and 1.25 seconds. The deferred case, including the test gate on an active command, took 837 and 843 ms. That command finished once. In a separate cancellation check, a queued task and an already running command both completed without a swap. Recovery from the deliberately broken window took 1.02 and 1.17 seconds. These local timings exclude compiling, transferring and unpacking the already prepared replacement. An actual deferred restart also depends on how long live work needs to finish.

The same two fixture scenarios were repeated from the previous checkout at [`89cefcf39`](https://github.com/StanleyJohnss/helix/commit/89cefcf395b8dc7dfffb42af6bf31ff9f9e5139c) with a temporary signing channel and a fresh database. The package containing standalone chats and pins upgraded schema v3 to v4. The idle window acknowledged in 614 ms and restored the draft by the editor check at 1,147 ms. With a running command the corresponding checks took 796 and 1,322 ms. The real command completed once. No owner data was involved. For a manual downgrade after activation, use a matching pre-update copy of the data as described in [recovery](../../desktop/README.md#manual-replacement-and-rollback).
