# Helix.app

Use a Mac with Rust, Cargo, Xcode and its command line tools. Packaging uses Xcode's `/usr/bin/python3` and the standard library. The build targets macOS 14.4 on the build host's architecture. The minimum target is a compiler setting. Test older macOS versions separately.

From the repository root, build and launch the local app with

```sh
scripts/build.sh --release
open dist/Helix.app
```

Omit `--release` for a development build. After signature and UI load checks, the build replaces an inactive bundle in `dist/Helix.app` atomically. If that copy of Helix or its service is running, the script stages changed builds for the in-app updater instead. Rebuilding leaves application data and login credentials in place.

The script compiles the Rust service, worker and desktop launcher with the workspace lockfile. It builds pinned ripgrep 15.2.0 without PCRE2 under the Cargo target directory. This keeps project search independent of Homebrew and the installed apps. The first build needs access to crates.io. No global Cargo binary is installed. The Rust launcher links the Swift interface directly and calls it on the macOS main thread. Use the complete bundle to preserve the helpers, application identity and original icons.

## One-click updates

To prepare an update without replacing even an inactive app, run

```sh
scripts/build.sh --release --update
```

This writes a signed `dist/Updates/latest.json` and a versioned ZIP beside it. The app looks for `Updates` alongside its own bundle. If you move the app, keep the matching feed in the same parent directory. The service verifies and unpacks the update in the background. Choose **Update & Restart** once ready, or **Update When Ready** during active work. **Helix → Check for Updates…** requests a fresh check. No compiler runs during installation.

The first build creates the local Ed25519 signing key at `.helix-local/update/channel.key` with mode 0600 in a mode 0700 directory. Keep a private backup of the directory, including the monotonic build counter. Git ignores it. Only the public key goes in the bundle. A missing or changed key requires a manual install to trust a new channel. Existing builds from before update support also need a one-time manual replacement.

For an existing HTTPS feed, set `HELIX_UPDATE_FEED` to the absolute URL of its `latest.json` for the initial build and every replacement. Use HTTPS without a username, password, query or fragment. The app will check this URL instead of the sibling directory. Building and staging are always local. Neither command uploads files.

Cargo and the Swift driver reuse unchanged objects. Helper bundles are cached by source, toolchain and signing identity. An unchanged build keeps its build number, and repeating `--update` reuses an intact pending archive. New builds reserve increasing Unix-second numbers, even across clock changes. Old ZIPs stay under `Updates`. Keep the one referenced by the current manifest.

On the development Mac (arm64, macOS 27.0.1), three warm `scripts/build.sh --fixture` runs took 0.69–0.71 seconds unchanged and 2.48–2.58 seconds after editing one menu label. With the fixture service running, one such edit staged in 3.28 seconds. After an explicit check, the service prepared the archive in 0.44 seconds. These measurements exclude restart and any remote download.

## Signing and background work

Local builds use ad hoc signatures with the hardened runtime. After a rebuild macOS may ask to confirm access to the service's Keychain entries. To sign the entire bundle with your team, set `HELIX_SIGN_IDENTITY` to your installed Developer ID Application identity and rebuild. Signing does not notarize, distribute or install anything. It does not enable launch at login or schedule a system wake. See the [system helper notes](../macos/System/README.md) before enabling either. Ad hoc builds disable privileged wake requests.

Verify the bundle without starting it with

```sh
codesign --verify --deep --strict --verbose=2 dist/Helix.app
dist/Helix.app/Contents/MacOS/Helix --check-interface
dist/Helix.app/Contents/MacOS/rg --version
```

## Manual replacement and rollback

1. Before manually replacing the app, pause active schedules. In **Settings → Background**, if enabled, turn off **Wake this Mac** first, then **Start at macOS login**. The wake helper is shared by all users on this Mac. Coordinate its removal with other users first. Choose **Stop Helix Service**, then **Quit Interface**.
2. Keep the previous app outside `dist`. Make a private backup of all of `~/Library/Application Support/org.helix.desktop`, including the SQLite files, managed projects and original outputs. Back up external project folders separately.
3. To roll back, stop the newer service and keep its complete data directory as a separate backup. If the older app cannot read the newer schema, restore the matching pre-update copy. Never overwrite the newer data with a partial database backup. Before resuming, check any pending external actions and missed schedule periods.

To uninstall, disable the services as above and remove the application bundle. Keep the data directory for future use. Disconnect accounts in Settings first if you also want to remove the app's saved login credentials.

## Isolated checks

`scripts/build.sh --fixture` writes a separate ad hoc `dist/Fixture/Helix.app` with bundle ID `org.helix.desktop.fixture`. Add `--update` to stage a local test archive under `dist/Fixture/Updates`. This channel uses its own `.helix-local/update-fixture/channel.key` and ignores the HTTPS feed. The fixture uses a temporary data directory, test provider and test power adapter. It requires an explicit environment and cannot check a real ChatGPT account or the Mac's ability to wake.

```sh
test_home=$(mktemp -d)
HELIX_HOME="$test_home" HELIX_FIXTURE=1 dist/Fixture/Helix.app/Contents/MacOS/Helix
```

Before quitting the test interface, use **Stop Helix Service**. Closing a window leaves the service running. Remove only the temporary directory you created for that test. Production data lives separately under `~/Library/Application Support/org.helix.desktop`.
