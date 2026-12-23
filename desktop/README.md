# Helix.app

Use a Mac with Rust, Cargo, Xcode and its command line tools. Packaging uses Xcode's `/usr/bin/python3` and the standard library. The build targets macOS 14.4 on the build host's architecture. The minimum target is a compiler setting. Test older macOS versions separately.

Before opting into installation, build and launch the local app from the repository root with

```sh
scripts/build.sh --release
open dist/Helix.app
```

Omit `--release` for a development build. After signature and UI load checks, the build replaces an inactive bundle in `dist/Helix.app` atomically. If that copy of Helix or its service is running, the script stages changed builds for the in-app updater instead. Rebuilding leaves application data and login credentials in place.

The script compiles the Rust service, worker and desktop launcher with the workspace lockfile. It builds pinned ripgrep 15.2.0 without PCRE2 under the Cargo target directory. This keeps project search independent of Homebrew and the installed apps. The first build needs access to crates.io. No global Cargo binary is installed. The Rust launcher links the Swift interface directly and calls it on the macOS main thread. Use the complete bundle to preserve the helpers, application identity and original icons.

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

## One-click updates

To prepare an update without replacing even an inactive app, run

```sh
scripts/build.sh --release --update
```

This writes a signed `latest.json` and a versioned ZIP beside it. A checkout build uses `dist/Updates`. A user installation uses the hidden channel described above. The service verifies and unpacks the update in the background. Choose **Update & Restart** once ready, or **Update When Ready** during active work. **Helix → Check for Updates…** requests a fresh check. No compiler runs during installation.

The first build creates the local Ed25519 signing key at `~/Library/Application Support/org.helix.signing/update/channel.key` with mode 0600 in mode 0700 directories. Each macOS user has one key, shared by that user’s checkouts and kept outside them. Keep a private backup of this folder and of the monotonic build counter, `.helix-local/update/last-build`. A build moves a key left in `.helix-local/update/` to the new folder. It stops without changing either file if both places hold a key. Only the public key goes in the bundle. A missing or changed key requires a manual install to trust a new channel. Existing builds from before update support also need a one-time manual replacement.

For an existing HTTPS feed, set `HELIX_UPDATE_FEED` to the absolute URL of its `latest.json` for the initial build and every replacement. Use HTTPS without a username, password, query or fragment. The app will check this URL instead of the sibling directory. Building and staging are always local. Neither command uploads files.

Cargo and the Swift driver reuse unchanged objects. Helper bundles are cached by source, toolchain and signing identity. An unchanged build keeps its build number, and repeating `--update` reuses an intact pending archive. New builds reserve increasing Unix-second numbers, even across clock changes. Old ZIPs stay in the channel directory. Keep the one referenced by the current manifest.

On the development Mac (arm64, macOS 27.0.1), three warm `scripts/build.sh --fixture` runs took 0.69–0.71 seconds unchanged and 2.48–2.58 seconds after editing one menu label. With the fixture service running, one such edit staged in 3.28 seconds. After an explicit check, the service prepared the archive in 0.44 seconds. These measurements exclude restart and any remote download.

## Signing and background work

Local builds use ad hoc signatures with the hardened runtime. After a rebuild macOS may ask to confirm access to the service's Keychain entries. To sign the entire bundle with your team, set `HELIX_SIGN_IDENTITY` to your installed Developer ID Application identity and rebuild. Signing does not notarize, distribute or install anything. It does not enable launch at login or schedule a system wake. See the [system helper notes](../macos/System/README.md) before enabling either. A personal ad hoc build can install its own wake helper from Background settings with administrator approval. A fixture build has no local installer.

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

To uninstall, disable the services as above. For a user installation, run `scripts/install.sh --undo` before removing the application bundle from `dist` so future builds no longer target the installed path. Keep the data directory for future use. Disconnect accounts in Settings first if you also want to remove the app's saved login credentials.

## Isolated checks

After a release build, `/usr/bin/python3 -B scripts/test_install.py` packages the release binaries with a fresh signing key and a temporary home. It checks rejected moves, the app signature, key mismatches, update discovery by the service and undo. It never launches the interface or installs an update.

`scripts/build.sh --fixture` writes a separate ad hoc app under `dist/.fixture.noindex/Helix Fixture.app`. The first build renames the previous inactive test bundle in that directory so the filename distinguishes it from the installed app in System Settings. **Helix Fixture** has bundle ID `org.helix.desktop.fixture`, runs without a Dock icon and stays in a hidden directory excluded from Spotlight. Use the command below for an interactive test session. The build leaves existing copies in other locations untouched.

Add `--update` to stage a local test archive under `dist/.fixture.noindex/Updates`. This channel uses its own `~/Library/Application Support/org.helix.signing/update-fixture/channel.key` and ignores the HTTPS feed. The fixture uses a temporary data directory, test provider and test power adapter. It cannot check a real ChatGPT account or the Mac's ability to wake.

```sh
test_home=$(mktemp -d)
HELIX_HOME="$test_home" HELIX_FIXTURE=1 "dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/Helix"
```

Before quitting the test interface, use **Stop Helix Service**. Closing a window leaves the service running. Remove only the temporary directory you created for that test. Production data lives separately under `~/Library/Application Support/org.helix.desktop`.
