# Implementation brief for GPT-6.3 Astra in Persistent mode

Implement Helix in this repository. Start writing and testing code in this session. We’ve already explored ideas and chosen the product. The goal is a working standalone app for my Mac with all the features below. Verify Persistent mode in the current development session independently of its availability to the new client.

Read the root [AGENTS.md](../AGENTS.md), [README.md](../README.md), [product decisions](product.md) and [acceptance criteria](acceptance.md). Consult the other documents as needed. Don’t build Helix on top of Codex code, profiles or processes. The original icons are ready in `assets/macos/`.

## Deliverables

- A buildable Helix.app with an English interface inspired by Codex. Write the core and backend in Rust. Try GPUI in Rust first. Keep Helix’s visual identity in the Dock and menu bar. The service must keep working after the interface quits while the user remains logged in.
- [Official ChatGPT sign-in](openai.md), GPT-6.3 Astra, streaming chat, research with web search and citations, usage and cache accounting, native Persistent when available and clearly labeled local continuation. Never substitute a separate paid API for the subscription.
- A [runtime](runtime.md) with Bash, Code Mode, images, MCP, Skills, subagents and background processes. The agent can keep working, sleep and wake on events without idle model requests. Support cancellation, recovery and project isolation.
- Astra manages its own working context, notes and retrieval of exact originals. Store the cold archive of results in app data. Authorized chats and subagents in the same project can search it with `rg`. Make memory edits reversible. Prioritize sustained quality on long tasks over token savings. Keep these decisions with Astra.
- [Chat and Ask](experience.md) with nonblocking questions, suggested options and free-form answers. When work finishes, collapse activity with icons and timings above the final answer. Support interactive charts, diagrams, simulations and mockups in replies, with zoom, state persistence and export.
- [Integrations](integrations.md) including Gmail with the capabilities of the current Codex client, a built-in browser with its own persistent profile, connection to a specific personal tab on request and Mac app control. Within the task, avoid asking permission again for each click.
- [Scheduled Tasks](schedules.md) with support for physically waking the Mac and a clear indication of availability. If several scheduled times pass, run once at the first opportunity and show how late the run is.

## How to work

Check Git status and create a task branch from the latest `main` following the repository rules. Preserve other people’s changes. Start by recording a short module map and the first scenario you can verify. Move straight into implementation. Keep a brief list of working features and remaining risks in the repository and update it after significant progress.

Test unknown constraints first and build a working path from input to result. Then integrate the remaining features into the same app. Delegate independent parts in parallel when useful. Reply to me in Russian. Ask for genuinely missing information as you go and continue all independent work. Make routine engineering decisions yourself. Keep going beyond a plan, a skeleton, a CLI or the first successful request.

Distinguish implementing a feature from acting on my behalf. Gmail support gives you no authority to send mail. Ask before changing my Mac’s settings to test scheduling. Use isolated test data. Get the relevant authorization before sending real messages, publishing, deploying, installing a privileged service or changing system permissions. Never ask me for secrets in chat. If sign-in or a system dialog is needed, provide a clear path through the interface and keep working on other parts.

When a provider, device or signing identity is unavailable, finish the adapter and verify it with test data. State exactly where verification stopped. Never simulate success in the normal interface. Fix the bugs you find and run end-to-end scenarios. After context compaction, check the code, Git and the work log before resuming from where you left off.

Finish with a runnable build or explain precisely what prevented one. Include build and launch commands, sign-in steps, test results, unavailable features and instructions for disabling services and rolling back without losing data. Report Git changes and decisions you made independently. Leave the repository ready for the next iteration.
