# Working on Helix

Start with the [source build](README.md#build-from-source) on a Mac. Each developer uses their own ChatGPT sign-in and local update key, stored in `~/Library/Application Support/org.helix.signing/`. Keep that key, `.helix-local/`, account data and raw logs out of Git, issues and pull requests.

Please follow the [code of conduct](CODE_OF_CONDUCT.md) in project discussions and reviews.

## License

Submit code you have the right to share under the [GNU General Public License, version 3 only](LICENSE) (`GPL-3.0-only`). Identify any third-party material in your pull request and include its license and required notices.

The project owner has approved distributing the Helix icon, logo, illustrations and sample screenshots with the source code. See [third-party notices](docs/README.md#performance-and-licensing) for bundled components.

## Report a problem

Search [existing issues](https://github.com/StanleyJohnss/helix/issues) first. For a new report, [choose a template](https://github.com/StanleyJohnss/helix/issues/new/choose) and use sample data. Follow the [security policy](SECURITY.md) for sensitive reports.

## Make a change

1. Check [open issues](https://github.com/StanleyJohnss/helix/issues) and [pull requests](https://github.com/StanleyJohnss/helix/pulls) for related work. Start a branch from the latest `main` unless the task targets a specific PR or commit. [Verify the base](#verify-the-base) before editing.
2. To keep your email private, copy your own `noreply` address from [GitHub email settings](https://github.com/settings/emails). Set it for this clone with `git config --local user.email "YOUR_NOREPLY_ADDRESS"` before committing.
3. Keep each change focused. Update the relevant guide and run the checks that exercise the change. For a regression, reproduce the failure before applying the fix when practical.
4. Review `git status` and `git diff`, stage files by name and inspect `git diff --cached`. Push the branch and open a pull request against `main`. Without write access, [push to a fork](#work-from-a-fork). Write code, comments, commits and pull requests in English.

## Work from a fork

Keep `origin` pointed at `StanleyJohnss/helix`, because the base check requires it, and add your fork as a second remote. Run these inside the clone.

```sh
gh repo fork --remote --remote-name fork
git push -u fork BRANCH
gh pr create --repo StanleyJohnss/helix --base main
```

## Verify the base

Run `git status --short --branch` and `git worktree list` before making changes. For a new task on main, fetch with `git fetch origin main` and create the task branch from `origin/main`. Run `scripts/check-base.sh` in the task worktree. It prints the checkout, branch and commits and checks that the current history includes the GitHub tip.

For a task based on a pull request, get the full commit with `gh pr view NUMBER --repo StanleyJohnss/helix --json headRefOid --jq .headRefOid`. Fetch it with `git fetch origin refs/pull/NUMBER/head` and verify that `git rev-parse FETCH_HEAD` matches the agreed SHA. Give each concurrent session a separate `git worktree add -b BRANCH PATH SHA`. In each worktree run `scripts/check-base.sh NUMBER SHA`. The check reports a changed PR head, a different repository or a missing ancestor without rewriting local work. If the PR moves, coordinate the next shared commit before porting further changes.

## Check for conflicts

Before handoff, rerun the base check and compare the committed task branch with the latest `main`. Repeat on the integration branch after combining parallel changes. A clean PR can still conflict once local commits are included.

```sh
git fetch origin main &&
main=$(git rev-parse FETCH_HEAD) &&
git rev-parse HEAD "$main" &&
git merge-tree --write-tree --name-only HEAD "$main"
```

The preview uses the fetched commit even if another worktree updates `origin/main`. It leaves the index and working tree alone. Exit status 0 means Git can combine the commits automatically. Status 1 lists conflicts. Resolve them on the task or integration branch and rerun the affected checks. Share both commit IDs with the other sessions and keep the agreed base until everyone coordinates a move.

## Check your work

Besides the [build requirements](README.md#build-from-source), the checks use

- [GitHub CLI](https://cli.github.com), signed in, for `scripts/check-base.sh` and the pull request commands
- rustup with the `rustfmt` and `clippy` components
- ripgrep for the memory and service tests. Install it with `brew install ripgrep` or [use the copy that the build compiles](docs/progress.md#reproduce)
- Node.js for the Chrome extension check
- an unlocked desktop session for the checks that open windows

Run [the same checks as CI](.github/workflows/ci.yml) on a Mac with [scripts/check.sh](scripts/check.sh). The default runs `--rust` and `--native`. Use `--full` to include all three additional checks.

- `--deny` needs cargo-deny 0.22.3. It checks advisories, licenses, sources and duplicate versions against [the workspace policy](deny.toml). Unmaintained crates and duplicates produce warnings.
- `--smoke` runs 200 seeds per fuzz target by default. Set `HELIX_FUZZ_SEEDS` to change the count.
- `--fixture` builds a separate release fixture, reports elapsed time and binary sizes, compiles the Workspace checks and runs isolated service scenarios. Size and time budgets produce warnings. Cargo timings are under `target/fixture/cargo-timings/`.

The native checks and `python3 -B scripts/mutations.py` use headless WebKit. Both require a working TCP connection and WebRTC peer on the control page. The log identifies cases where UDP or DNS traffic could not be observed. Run `macos/Artifacts/Tests/verify.sh` separately to require a working UDP control.

Choose the checks that match your change.

- For Rust changes, start with `cargo fmt --all -- --check` and run the relevant tests from the [verification log](docs/progress.md#reproduce).
- When you change a parser of mail, documents, service messages or replies, run `scripts/fuzz.sh`. It is seeded: a failure names the case to replay.
- For the desktop app, use `scripts/build.sh --fixture --release` and the matching [isolated checks](desktop/README.md#isolated-checks). Use sample accounts and disposable data for tests that could change mail, files, credentials or schedules.
- For documentation, check the rendered page, links and commands. Describe what you actually verified and where you used fixtures.

A normal build from an installed checkout can stage an update for that Mac. Keep test builds separate. Publishing a release or deploying changes requires the owner’s explicit approval.

## Before the first public release

- **Source.** If the owner decides to make the repository public, review all branches, commit author and committer addresses, pull requests and issue attachments for private data. Check distribution rights for new artwork and review third-party notices. Keep the [Inter font license](assets/macos/Fonts/Inter-OFL.txt) with the fonts.
- **Mac app.** Build from a clean clone. For each downloadable build, provide the matching complete source and build scripts alongside the binary. Check that the bundle includes `Contents/Resources/LICENSE`. Verify [signing](desktop/README.md#signing-and-background-work), notarization, installation, [updates and rollback](crates/updater/README.md#isolated-verification) on the intended distribution channel. Record the hardware and account checks in the [verification log](docs/progress.md).
- **GitHub.** Update the README with the verified download and supported macOS versions. When the repository is public, enable private vulnerability reporting, check the [reporting instructions](SECURITY.md) and use [this 1280 × 640 image](docs/images/social-preview.png) for the [GitHub social preview](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/customizing-your-repositorys-social-media-preview).
