# Helix

Do all Helix work exclusively through Git in [StanleyJohnss/helix](https://github.com/StanleyJohnss/helix). Use a task branch in a checkout whose `origin` points to this repository. Exchange changes between sessions by commit SHA. Use `gh` for GitHub issues and pull requests.

## Choose the checkout before editing

- Check the Git root, origin, branch and status. A sidebar label or a matching app name can point to an older fork. Leave other repositories and loose copies untouched. Start from the latest `origin/main` unless the task specifies another base.
- Follow the [base check](CONTRIBUTING.md#verify-the-base) before starting work. For a task targeting a PR, verify its head even if the PR is a draft. Parallel sessions share the full base SHA, each with its own branch and worktree. Record the base and overlapping files in the task handoff.
- Before handoff, [check the committed result against current main](CONTRIBUTING.md#check-for-conflicts), including the combined branch for parallel work. GitHub checks only the commits already on the PR.

## Start here

- Start with the [README](README.md), [contributing guide](CONTRIBUTING.md) and [document map](docs/README.md). [Launch brief](docs/launch.md) is a prompt for an implementation session, not a standing instruction to start one.
- Keep the runtime and backend in Rust. Target macOS first. Product UI, code, comments, commits and PR text are in English. Reply to the user in their language.
- Keep the UI and the per-user service independent. The service owns runs, recovery, schedules and side effects. Only the dedicated wake helper may request narrowly scoped elevated privileges.
- Keep reasoning strategy and working-memory choices with the active model. Preserve the user's actual instructions, approvals, source records and cancellation independently of model-edited notes.
- Use the documented ChatGPT plan integration. Never import tokens, profiles, cookies, private prompts or internal services from another app. Do not silently switch to a paid API or another model.
- Continue independent work while Ask is pending. Never interpret an unanswered question as authorization. Keep external effects tied to the intended account, target and current task.

## Autonomy & trust model

Helix is a single-user personal harness on the owner's Mac built specifically for GPT-6.3 Astra. Do not design it as an adversarial multi-tenant sandbox or cripple tools under the pretext of defense in depth.

- Run Bash, Code Mode and configured MCP servers with the user's normal macOS environment (`PATH`, Homebrew, Xcode/CommandLineTools, Rust/Node/Python, real `$HOME`, proxy/VPN settings), full network access, `.git` access and normal resource limits. Keep cancellation and recovery. Do not wrap them in `sandbox-exec`, `env_clear()`, restrictive `rlimit`s, tool allowlists, symlink/hardlink bans or SHA-256 binary pinning. Never describe the project directory as an OS security boundary.
- Keep tools enabled by default for Astra and its subagents, and preserve access across restarts, updates, follow-ups, steers and project switches (an explicit user instruction to restrict a task still applies). Do not add per-chat, per-turn, per-origin or per-app toggles/approvals for Workspace, Web Search, Browser, Mac control, Extensions or Subagents; rely on native macOS permissions (Accessibility, Screen Recording) instead of duplicating them in the app.
- Do not replace normal capabilities with crippled substitutes: let Astra form its own web search queries with conversation context (no forced "public topic" Ask gate), use ordinary background Bash/network instead of a redirect-free download gate, allow cross-origin navigation and link clicks in the browser, allow screenshots of real pages and windows (no `<iframe>` or 320-element blockers), and let subagents work directly in the same project with full capabilities instead of 32-file isolated copies.
- Keep task content intact: do not run broad heuristic regex redaction (e.g. `token=`, `password:`, `secret=`) over source code, shell output, attachments, `AGENTS.md` or model messages. Keep Helix's own OAuth/Keychain secrets out of logs and tool environments at the source instead, and keep the app bundle, update channel and service database intact.
- Execute direct user instructions immediately. Ask for confirmation only when a genuinely irreversible external action is ambiguous or was not explicitly requested (such as unprompted email sending/deletion, or installing privileged root helpers).

## Change discipline

Use a task branch. Preserve other work, check status and stage by name. Keep local credentials, account data, logs, recordings and build products out of Git. Verify risky state transitions and real regressions with deterministic fixtures. Check a clean local build when code exists. Distinguish simulated evidence from actual provider, device and account checks. Keep docs consistent with the implementation. No publication, release, deployment or merge that triggers one without the owner's explicit approval.

## Release signing

If a required signing identity is unavailable or verification fails, stop before publication or installation and tell the owner. Never use ad hoc signing for a release build.

- **GitHub releases.** For a source-only release, create an annotated tag on the approved commit with `git tag -a`. A Git signature is optional for source-only releases. For a release that includes binaries, use `git tag -s` and verify the signer with `git verify-tag`. In both cases, check that the tag resolves to the approved commit, push the tag and verify the remote tag object and commit against the local ones. Publish with `gh release create --verify-tag` so GitHub cannot create a lightweight tag.
- **Mac releases.** For personal builds, use Apple Development and preserve the installed signing identity and update channel. For direct distribution, use Developer ID Application and follow the [distribution checks](CONTRIBUTING.md#before-the-first-public-release). Check the signer and run `codesign --verify --deep --strict` on the finished app.
- **App updates.** Use the [signed update channel](crates/updater/README.md#local-channel). Let the updater verify the Ed25519 manifest and the app signature before installation. After restart, verify the installed version, build and signature.
