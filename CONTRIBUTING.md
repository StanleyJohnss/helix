# Working on Helix

Start with the [source build](README.md#build-from-source) on a Mac. Each developer uses their own ChatGPT sign-in and local update key, stored in `~/Library/Application Support/org.helix.signing/`. Keep that key, `.helix-local/`, account data and raw logs out of Git, issues and pull requests.

## Make a change

1. Check [open issues](https://github.com/StanleyJohnss/helix/issues) and [pull requests](https://github.com/StanleyJohnss/helix/pulls) for related work. Start a branch from the latest `main`.
2. To keep your email private, copy your own `noreply` address from [GitHub email settings](https://github.com/settings/emails). Set it for this clone with `git config --local user.email "YOUR_NOREPLY_ADDRESS"` before committing.
3. Keep each change focused. Update the relevant guide and run the checks that exercise the change. For a regression, reproduce the failure before applying the fix when practical.
4. Review `git status` and `git diff`, stage files by name and inspect `git diff --cached`. Push the branch and open a pull request against `main`. Write code, comments, commits and pull requests in English.

## Check your work

- For Rust changes, start with `cargo fmt --all -- --check` and run the relevant tests from the [verification log](docs/progress.md#reproduce).
- For the desktop app, use `scripts/build.sh --fixture --release` and the matching [isolated checks](desktop/README.md#isolated-checks). Use sample accounts and disposable data for tests that could change mail, files, credentials or schedules.
- For documentation, check the rendered page, links and commands. Describe what you actually verified and where you used fixtures.

A normal build from an installed checkout can stage an update for that Mac. Keep test builds separate. Publishing a release or deploying changes requires the owner’s explicit approval.

## Before the first public release

- **Source.** If the owner decides to make the repository public, review every branch and its history for private data. Decide on licensing for the code and original artwork. Keep the [Inter font license](assets/macos/Fonts/Inter-OFL.txt) with the fonts.
- **Mac app.** Build from a clean clone. Verify [signing](desktop/README.md#signing-and-background-work), notarization, installation, [updates and rollback](crates/updater/README.md#isolated-verification) on the intended distribution channel. Record the hardware and account checks in the [verification log](docs/progress.md).
- **GitHub.** Update the README with the verified download and supported macOS versions. If the repository is public, use [this 1280 × 640 image](docs/images/social-preview.png) for the [GitHub social preview](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/customizing-your-repositorys-social-media-preview).
