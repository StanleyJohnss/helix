<p align="center">
  <img src="docs/images/helix-icon.png" width="96" height="96" alt="">
</p>

<h1 align="center">Helix</h1>

<p align="center">
  A native Mac app for long-running tasks with your ChatGPT plan.
</p>

<p align="center">
  <a href="#build-from-source">Build from source</a> ·
  <a href="macos/UI/README.md">User guide</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="README.ru.md" lang="ru">По-русски</a>
</p>

[![Illustration of Helix comparing cold starts across twelve builds of the fictional Orbit project.](docs/images/helix.svg)](docs/images/helix.svg)

## What you can do

- **Trace a result back to its source.** Ask Helix to run a benchmark, plot the results in the chat and show where performance changed. Expand **Worked for…** to inspect the commands and their output.
- **Leave a task running.** Choose **Quit Interface** while a comparison runs. The service keeps working in your macOS session. Set up a [recurring task](macos/Planner/README.md) to repeat the check each morning.
- **Revisit a decision.** Search earlier chats in the same project, open the original results and review the [history of the model’s notes](crates/memory/README.md).

## Build from source

Helix is in development. There’s no public installer yet. Use a Mac with Xcode and its command line tools, current stable Rust with Cargo, and access to crates.io. The build targets macOS 14.4. We’ve tested it on Apple silicon.

```sh
git clone https://github.com/StanleyJohnss/helix.git
cd helix
scripts/build.sh --release
open dist/Helix.app
```

Choose **Continue with ChatGPT** and finish signing in through your browser. Helix uses your ChatGPT plan or credits. You don’t need an API key. Helix starts with GPT-6.3 Astra. Choose a model and effort level from the options your account provides.

> [!IMPORTANT]
> Open projects you trust. Helix follows project instructions from `AGENTS.md` or, by default, `CLAUDE.md` when no agent rules are present. [Manage instructions](macos/Settings/README.md) in Settings. Shell commands and project MCP servers run with your Mac account’s file and network access. Helix stores history locally and can send tool output to the model.

The update signing key for your macOS account is in `~/Library/Application Support/org.helix.signing/update/`. For an existing installation, back it up and keep the original checkout’s `.helix-local/update/` directory, which holds the installation record and build counter. See [updates and rollback](desktop/README.md#one-click-updates).

## Inside Helix

The [Rust service](src/main.rs) owns tasks, schedules and recovery. The [AppKit and SwiftUI interface](macos/UI/) connects to it from a separate process. You can inspect [background commands](crates/worker/README.md), browse [sources](macos/Browser/README.md) and export [interactive results](macos/Artifacts/README.md) from a conversation.

The [verification log](docs/progress.md) separates live checks from simulations. Tests with a real ChatGPT account covered the model catalog, replies and web search with citations. Gmail delivery and waking a sleeping Mac still need live verification.
