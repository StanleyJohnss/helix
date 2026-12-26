# Helix.app

Use a Mac with Rust 1.98 or later, Cargo, Xcode 26 or later and its command line tools. Packaging uses Xcode's `/usr/bin/python3` and the standard library. The build targets macOS 14.4 on the build host's architecture. The minimum target is a compiler setting. Test older macOS versions separately.

Before opting into installation, build and launch the local app from the repository root with

```sh
scripts/build.sh --release
open dist/Helix.app
```

Omit `--release` for a development build. After signature and UI load checks, the build replaces an inactive bundle in `dist/Helix.app` atomically. If that copy of Helix or its service is running, the script stages changed builds for the in-app updater instead. Rebuilding leaves application data and login credentials in place.

The script compiles the Rust service, worker, command-line client and desktop launcher with the workspace lockfile. It builds pinned ripgrep 15.2.0 without PCRE2 under the Cargo target directory. This keeps project search independent of Homebrew and the installed apps. The first build needs access to crates.io. No global Cargo binary is installed. The Rust launcher links the Swift interface directly and calls it on the macOS main thread. Use the complete bundle to preserve the helpers, application identity and original icons.

Release builds cache optimized Rust code for the service and desktop launcher. This speeds up rebuilds after Rust and Swift edits at the cost of extra disk space under the Cargo target directory. The first build with the new profile recompiles the interface. Set `CARGO_INCREMENTAL=0` for a build without the Rust incremental cache.

`cargo test --workspace` exercises the Rust client without compiling the interface. Use `scripts/build.sh` to compile the app after adding Swift files. It tracks the source list and individual Swift files. Changing a test or viewer script leaves Swift objects alone. Packaging still picks up viewer changes.

## Keep symbols for a crash report

`scripts/build.sh --release` leaves function names in the five Cargo executables and strips the copies inside the app before signing. The next build can replace the originals. To keep a particular build's names, run this from the checkout just after building. For a fixture, use `${CARGO_TARGET_DIR:-target}/fixture/release` instead.

```sh
build="${CARGO_TARGET_DIR:-target}/release"
symbols=$(mktemp -d .helix-local/symbols.XXXXXX) &&
for name in Helix helix-cli helix-service helix-update helix-worker; do
    xcrun dsymutil -q "$build/$name" -o "$symbols/$name.dSYM" || break
    xcrun dwarfdump --uuid "$build/$name" "$symbols/$name.dSYM"
done
```

Keep the resulting directory private. Each pair of UUIDs must match the corresponding image in the crash report. To recover a function name, set `symbols` to that directory, `name` to the crashed program and use the image load address and instruction address from the report.

```sh
xcrun atos -o "$symbols/$name.dSYM/Contents/Resources/DWARF/$name" -l "$load_address" "$instruction_address"
```

These dSYMs contain function names. Optimized builds omit full source locations and local variables.

## Install one copy for your user

Use **Stop Helix Service** and **Quit Interface** before moving an existing build. Check **Settings → Background** first if you enabled system services. See the [system helper notes](../macos/System/README.md) before changing their paths. Keep `HELIX_UPDATE_FEED` unset for the local channel.

```sh
scripts/build.sh --release
scripts/install.sh --check
scripts/install.sh
open "$HOME/Applications/Helix.app"
```

The check verifies the stopped application, bundle ownership, code signature, signing key and destination. Installation moves it from `dist/Helix.app` to `~/Applications/Helix.app` on the same volume. It refuses to overwrite another app or follow a symlink. No second copy or alias is left in `dist`. It does not activate login items, request permissions, register browser extensions or move account data.

On a fresh install, the installer creates an empty `~/.helix/agents.md` and the `~/.helix/skills` and `~/.helix/scratch` folders for the current Mac user. Reinstalling preserves existing files. For an older profile with instructions in the database, the service migrates them on first launch if the file is missing. Launching directly from `dist` also initializes these paths.

The checkout records the choice in `.helix-local/update/installation.json`. Subsequent `scripts/build.sh` commands prepare optimized updates for the installed copy, even while the app is closed. The hidden channel is `~/Applications/.helix-update-feed.noindex`. Keep this directory, the installation record and the [private signing key](#one-click-updates). The script stops if the installed copy, key or channel no longer matches. Fixtures keep their separate paths.

When Helix is already installed, a fresh checkout without an installation record builds into `dist/.development.noindex/Helix.app`. A hidden relative link keeps `open dist/Helix.app` working. Rebuilding that checkout updates only its development copy. Use the checkout with the installation record for updates to the installed app. Use `--fixture` for an isolated profile.

To reverse the move, stop the service, quit the interface and run `scripts/install.sh --undo`. This returns the currently installed build to an unused `dist/Helix.app` path and restores checkout-local builds. It preserves application data, update files and the signing key. A rollback to an older version is a [separate operation](#manual-replacement-and-rollback).

## The helix command

**Settings → Background → Copy Install Command** copies a command that links `/usr/local/bin/helix` to the signed Rust client at `Contents/MacOS/helix-cli` inside the installed app. It needs an administrator password once. App updates keep the link working.

```sh
helix "find out why the tests fail"       # work in this folder, print the answer
git diff | helix "review this change"     # add piped text to the task
helix -b -f report.pdf "check the totals" # print the chat ID and return
helix -c 3f2a91c0 "now fix it"            # continue a chat
helix status                              # active chats
helix wait 3f2a91c0                       # wait for a task and print its answer
helix open 3f2a91c0                       # show the chat in the app
```

Existing links to `Helix` still work. The launcher forwards them to `helix-cli`. To skip loading the interface libraries at startup, run the install command again. The client talks to the same [service](../docs/ipc.md) as the window and starts the service when needed. Tasks appear in the app as ordinary chats with your usual model, tools and permissions. The first task in a folder adds a project at the root of its Git repository, or at the folder itself. Use `--no-folder` for a chat without a project.

As in the app, tasks edit a [working copy](../macos/UI/README.md#working-copies-and-changes) until you trust the project. The command says so when it starts. Apply the changes in the app.

- Ctrl-C or a closed terminal stops waiting. The task goes on.
- A message to a running chat reaches Astra at the next safe opportunity. Use `helix -c CHAT --after-turn "message"` to wait for the task to finish or its wait to end. In an idle chat, either command starts a task.
- `helix status CHAT` shows pending messages by delivery stage. Add `--json` to see each message’s ID, status and delivery mode in `followups`.
- Continuing a chat keeps its model, effort and speed unless you pass others.
- Started below the project folder, the command names the subfolder in the task. It refuses to start in another repository or worktree nested in a project, because the task would run in the outer one.
- Text on standard input must start arriving within three seconds when the task also has words. In a `while read` loop add `</dev/null`, or the first task takes the rest of the list.
- `helix wait` never starts a stopped service. It carries on through a restart or update of Helix for up to a minute.
- Exit code 0 means finished, 1 failed or stopped, 2 wrong usage and 3 that the task is paused or waits for your answer. Answer in the app: questions and approvals stay with a person.
- Put `--json` before or after the command. `helix --json status` lists active chats and `helix wait CHAT --json` prints the fields of `thread.result`. Use `helix --json -- status` to send the word “status” as a task.
- Terminal control characters are removed from printed answers.
- Inside a Helix task the command can read chats but not start tasks. Astra has the `agent` tool for that.

## Shortcuts actions

The app adds three actions to the Shortcuts app ([Shortcuts.swift](../macos/UI/Shortcuts.swift)):

- **Start Helix Chat** sends a message with optional files to a new chat, in a project or without one, and returns the chat at once. Content that an earlier step never saved goes to a temporary folder, which macOS clears after some days.
- **Get Helix Chat Reply** returns the last finished reply. It can wait for the task. It fails when the task failed or waits for you, so a shortcut never continues with half an answer.
- **Open Helix Chat** shows a chat in the window.

The actions run in the interface and use the default model. macOS starts the interface when it is closed. macOS can end an action that waits very long, and a restart of Helix for an update ends it too. The task itself goes on, and a later **Get Helix Chat Reply** returns its answer.

macOS reads the list of actions from `Contents/Resources/Metadata.appintents`. [build.rs](build.rs) creates it from the literals in the Swift source with `appintentsmetadataprocessor` from Xcode. Builds reuse the metadata while the source list, compiler-generated literals, target and Xcode toolchain stay the same. If that tool is missing or fails, the build prints a warning and makes an app without actions. After installing Xcode, change a Swift source or run `cargo clean -p helix-desktop` to try again. After the fixture build, `/usr/bin/python3 -B macos/UI/Tests/check-actions.py` runs the Shortcuts actions.

## One-click updates

To prepare an update without replacing even an inactive app, run

```sh
scripts/build.sh --release --update
```

This writes a signed `latest.json` and a versioned ZIP beside it. A checkout build uses `dist/Updates`. A user installation uses the hidden channel described above. The service verifies and unpacks the update in the background. Click the up arrow beside your name to restart and install. During active work, the restart waits for a safe pause. **Helix → Check for Updates…** requests a fresh check. No compiler runs during installation.

The first build creates the local Ed25519 signing key at `~/Library/Application Support/org.helix.signing/update/channel.key` with mode 0600 in mode 0700 directories. Each macOS user has one key, shared by that user’s checkouts and kept outside them. Keep a private backup of this folder and of the monotonic build counter, `.helix-local/update/last-build`. A build moves a key left in `.helix-local/update/` to the new folder. It stops without changing either file if both places hold a key. Only the public key goes in the bundle. A missing or changed key requires a manual install to trust a new channel. Existing builds from before update support also need a one-time manual replacement.

For public Mac builds, `scripts/build.sh --github` prepares [GitHub Releases assets](../crates/updater/README.md#github-releases) with a separate signing key. Users who install that ZIP receive verified updates directly from GitHub. Personal builds and fixtures keep their local channels.

For an existing HTTPS feed, set `HELIX_UPDATE_FEED` to the absolute URL of its `latest.json` for the initial build and every replacement. Use HTTPS without a username, password, query or fragment. The app will check this URL instead of the sibling directory. Building and staging are always local. Neither command uploads files.

Cargo and the Swift driver reuse unchanged objects. Helper bundles are cached by source, toolchain and signing identity. An unchanged build keeps its build number, and repeating `--update` reuses an intact pending archive. New builds reserve increasing Unix-second numbers, even across clock changes. Old ZIPs stay in the channel directory. Keep the one referenced by the current manifest.

On the development Mac (arm64, macOS 27.0.1), three warm `scripts/build.sh --fixture` runs took 0.69–0.71 seconds unchanged and 2.48–2.58 seconds after editing one menu label. With the fixture service running, one such edit staged in 3.28 seconds. After an explicit check, the service prepared the archive in 0.44 seconds. These measurements exclude restart and any remote download.

## Signing and background work

For a personal Mac, use an **Apple Development** certificate to keep a stable code identity across rebuilds. In Xcode, open **Settings → Apple Accounts**, sign in, select **Personal Team → Manage Certificates…** and create an Apple Development certificate. Check that `security find-identity -v -p codesigning` lists a valid identity. If the intermediate certificate is missing, see [Apple’s WWDR guide](https://developer.apple.com/help/account/certificates/wwdr-intermediate-certificates/).

For a **new checkout**, choose the identity on the first build. If you keep launching the checkout copy, set the same identity on every build. After installation, this checkout selects the installed certificate automatically.

```sh
HELIX_SIGN_IDENTITY="Apple Development" scripts/build.sh --release
scripts/install.sh --check
scripts/install.sh
```

For an **existing ad hoc installation** in `~/Applications`, use the original checkout. Finish active work and close the interface and service. The **Stop Helix Service** menu item also disables automatic startup and wake. Check those preferences after relaunch if you used it. Run the following once while Helix is stopped.

```sh
scripts/build.sh --migrate-signing
```

The migration rebuilds the app locally, checks the existing Ed25519 channel and atomically exchanges the app bundles. It keeps the old copy in `~/Applications/.helix-update-feed.noindex/Helix-adhoc.app.noindex`. It leaves the data directory, existing wake helper and login registration in place. If an interruption occurs after the swap, rerun the command to finish the installation records. Keep a private backup of your data before downgrading.

On the first launch with a different signature, macOS may ask you to authorize the service’s Keychain items and [Mac control](../macos/Browser/README.md#mac-controls) again. In Helix choose **Settings → Browser & Mac → Verify Access**. Check **Settings → Background** for login and wake status. A certificate cannot grant privacy permissions.

Use `scripts/build.sh` for subsequent updates. If the certificate expires, renew it in Xcode. To select among multiple valid identities, set `HELIX_SIGN_IDENTITY` to the specific certificate name or fingerprint. The updater requires the same team and signing type. A change to the certificate name can prompt macOS to request access again. A missing identity stops the build without falling back to ad hoc signing.

Without an explicit identity, a fresh checkout uses ad hoc signing with the hardened runtime. This can trigger new privacy and Keychain prompts on every rebuild. Apple Development is for personal local builds. Use a Developer ID Application identity for direct distribution. Signing does not notarize or publish a build. See the [background helper guide](../macos/System/README.md) for login and wake support. Fixtures always use ad hoc signing and cannot install a wake helper.

Verify an installed bundle without starting the interface or service with

```sh
app="$HOME/Applications/Helix.app"
codesign --verify --deep --strict --verbose=2 "$app"
"$app/Contents/MacOS/Helix" --check-interface
"$app/Contents/MacOS/rg" --version
```

## Manual replacement and rollback

1. Before manually replacing the app, pause active schedules. In **Settings → Background**, if enabled, turn off **Wake this Mac** first, then **Start at macOS login**. The wake helper is shared by all users on this Mac. Coordinate its removal with other users first. Choose **Stop Helix Service**, then **Quit Interface**.
2. Keep the previous app outside `dist`. Make a private backup of all of `~/Library/Application Support/org.helix.desktop`, including the SQLite files, managed projects and original outputs. Back up your instruction files and skills in `~/.helix` and external project folders separately. You can skip temporary files in `~/.helix/scratch`.
3. To roll back, stop the newer service and keep its complete data directory as a separate backup. If the older app cannot read the newer schema, restore the matching pre-update copy. Never overwrite the newer data with a partial database backup. Before resuming, check any pending external actions and missed schedule periods.

To uninstall, disable the services as above. For a user installation, run `scripts/install.sh --undo` before removing the application bundle from `dist` so future builds no longer target the installed path. Keep the data directory for future use. Disconnect accounts in Settings first if you also want to remove the app's saved login credentials. More folders stay in place. `~/.helix` holds your instructions, skills and saved prompts. `~/Library/Application Support/org.helix.signing` holds the local update keys: `update` for the app and `update-fixture` for test builds. `~/Applications/.helix-update-feed.noindex` holds the last staged update.

## Isolated checks

After `scripts/build.sh --release`, `/usr/bin/python3 -B scripts/test_install.py` packages the release binaries with a fresh signing key and a temporary home. It checks that the stripped programs match their local symbols, then tests rejected moves, the app signature, key mismatches, update discovery by the service and undo. It never launches the interface or installs an update. Add `--development` to exercise the signing migration, interrupted receipt recovery and automatic staging with a real Apple Development certificate and disposable app data.

`scripts/build.sh --fixture` writes a separate ad hoc app under `dist/.fixture.noindex/Helix Fixture.app`. The first build renames the previous inactive test bundle in that directory so the filename distinguishes it from the installed app in System Settings. **Helix Fixture** has bundle ID `org.helix.desktop.fixture`, runs without a Dock icon and stays in a hidden directory excluded from Spotlight. Use the command below for an interactive test session. The build leaves existing copies in other locations untouched.

Add `--update` to stage a local test archive under `dist/.fixture.noindex/Updates`. This channel uses its own `~/Library/Application Support/org.helix.signing/update-fixture/channel.key` and ignores the HTTPS feed. The fixture uses a temporary data directory, test provider and test power adapter. It cannot check a real ChatGPT account or the Mac's ability to wake.

```sh
test_home=$(mktemp -d)
HELIX_HOME="$test_home" HELIX_FIXTURE=1 "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/Helix"
```

Before quitting the test interface, use **Stop Helix Service**. Closing a window leaves the service running. Remove only the temporary directory you created for that test. Production data lives separately under `~/Library/Application Support/org.helix.desktop`.
