<p align="center">
  <img src="docs/images/helix-icon.png" width="80" height="80" alt="">
</p>
<h1 align="center">Helix</h1>
<p align="center">A native Mac app for running AI agents on your ChatGPT plan.</p>
<p align="center">
  <a href="#build-from-source">Build</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="docs/README.md#gallery">Gallery</a> ·
  <a href="https://github.com/StanleyJohnss/helix/releases/latest">Releases</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

[![Helix charts startup times for a sample project. Build 124 brings the median below the 1.5 second target.](docs/images/helix.svg)](docs/README.md#try-the-example)

## Build from source

Helix 0.3.11 ships as source code. You’ll need macOS 14.4+, Xcode 26+ with command line tools, Rust 1.98+ and access to crates.io. Tested on Apple silicon.

```sh
git clone https://github.com/StanleyJohnss/helix.git
cd helix
scripts/build.sh --release
open dist/Helix.app
```

Choose **Continue with ChatGPT**. New chats use GPT-6.3 Astra by default. [Model access and usage](crates/provider/README.md) depend on your plan. No API key required.

For regular use, [set up Apple Development signing](desktop/README.md#signing-and-background-work) to avoid repeated permission prompts. [Build updates](desktop/README.md#one-click-updates) from the checkout you installed from.

## What you can do

- **Steer a running task.** Send a correction mid-run, edit [working memory](macos/UI/README.md#sidebar-and-activity) or reopen the command that produced a result.
- **Work in parallel.** Give each chat a [Git worktree](docs/git.md), ask another agent to review the diff and stage individual lines.
- **Leave a task running.** Quit the interface and check progress [from your phone](macos/Settings/README.md#mobile-remote). The Rust service keeps working while your Mac is awake and you’re signed in.
- **Automate a routine.** [Watch a folder](macos/Planner/README.md#start-on-new-mail-or-a-folder-change) for new reports, then use the [browser or a Mac app](macos/Browser/README.md) to process them.
- **Explore the result.** Query a [Parquet file](docs/design/workspace/DESIGN.md#data-studio), adjust a [live chart](macos/Artifacts/README.md) or turn the crank on a [3D gearbox](docs/README.md#try-the-gearbox).

> [!IMPORTANT]
> Open trusted projects only. Shell commands and MCP servers can access files outside the working copy and use your network. Helix stores history locally and can send file contents and tool output to the model.

[Mac guide](macos/UI/README.md) · [Command line](desktop/README.md#the-helix-command) · [Local checks](CONTRIBUTING.md#check-your-work) · [Report a bug](https://github.com/StanleyJohnss/helix/issues/new/choose) · [Security](SECURITY.md) · [GPL-3.0-only](LICENSE)
