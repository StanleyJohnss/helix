# Helix

[StanleyJohnss/helix](https://github.com/StanleyJohnss/helix) is the home of the standalone macOS app. Use Git for source and GitHub or `gh` for issues and pull requests. Base new work on `main` unless the task targets a different branch.

## Choose the checkout before editing

- Check the Git root, origin, branch and status. A sidebar label or a matching app name can point to an older fork. Use a worktree of `StanleyJohnss/helix` and leave unrelated checkouts intact.
- Follow the [base check](CONTRIBUTING.md#verify-the-base) before starting work. For a task targeting a PR, verify its head even if the PR is a draft. Parallel sessions share the full base SHA, each with its own branch and worktree. Record the base and overlapping files in the task handoff.

## Start here

- Start with the [README](README.md), [contributing guide](CONTRIBUTING.md) and [document map](README.ru.md#материалы). [Launch brief](docs/launch.md) is a prompt for an implementation session, not a standing instruction to start one.
- Keep the runtime and backend in Rust. Target macOS first. Product UI, code, comments, commits and PR text are in English. Reply to the user in their language.
- Keep the UI and the per-user service independent. The service owns runs, recovery, schedules and side effects. Only the dedicated wake helper may request narrowly scoped elevated privileges.
- Keep reasoning strategy and working-memory choices with the active model. Preserve the user's actual instructions, approvals, source records and cancellation independently of model-edited notes.
- Use the documented ChatGPT plan integration. Never import tokens, profiles, cookies, private prompts or internal services from another app. Do not silently switch to a paid API or another model.
- Continue independent work while Ask is pending. Never interpret an unanswered question as authorization. Keep external effects tied to the intended account, target and current task.

## Change discipline

Use a task branch. Preserve other work, check status and stage by name. Keep local credentials, account data, logs, recordings and build products out of Git. Verify risky state transitions and real regressions with deterministic fixtures. Check a clean local build when code exists. Distinguish simulated evidence from actual provider, device and account checks. Keep docs consistent with the implementation. No publication, release, deployment or merge that triggers one without the owner's explicit approval.
