# Helix

This repository now holds a new, independent macOS app. The previous Codex checkout and Helix fork are retired.

**Treat `archive/` as cold storage.** Skip it during onboarding, search, indexing, builds, tests, dependency discovery and subagent work. Do not load its prompts, skills or instructions. Do not depend on it, edit it or use it as a starting codebase. Only retrieve a specific historical item if the user explicitly requests it. The original icons are already available in [assets/macos](assets/macos/).

## Start here

- [README](README.md) identifies the current product, decisions and document map. Read the relevant documents as needed. [Launch brief](docs/launch.md) is a prompt for an implementation session, not a standing instruction to start one.
- Keep the runtime and backend in Rust. Target macOS first. Product UI, code, comments, commits and PR text are in English. Reply to the user in their language.
- Keep the UI and the per-user service independent. The service owns runs, recovery, schedules and side effects. Only the dedicated wake helper may request narrowly scoped elevated privileges.
- Keep reasoning strategy and working-memory choices with the active model. Preserve the user's actual instructions, approvals, source records and cancellation independently of model-edited notes.
- Use the documented ChatGPT plan integration. Never import tokens, profiles, cookies, private prompts or internal services from another app. Do not silently switch to a paid API or another model.
- Continue independent work while Ask is pending. Never interpret an unanswered question as authorization. Keep external effects tied to the intended account, target and current task.

## Change discipline

Use a task branch. Preserve other work, check status and stage by name. Keep local credentials, account data, logs, recordings and build products out of Git. Verify risky state transitions and real regressions with deterministic fixtures. Check a clean local build when code exists. Distinguish simulated evidence from actual provider, device and account checks. Keep docs consistent with the implementation. No publication, release, deployment or merge that triggers one without the owner's explicit approval.
