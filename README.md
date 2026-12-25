<p align="center">
  <img src="docs/images/helix-icon.png" width="88" height="88" alt="">
</p>

<h1 align="center">Helix</h1>

<p align="center">
  Run long tasks on your Mac with your ChatGPT plan.<br>
  Close the interface and come back to the results, sources and file changes.
</p>

<p align="center">
  <a href="#build-from-source">Build from source</a> ·
  <a href="#try-the-example">Try the example</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

[![Helix charts the fictional Orbit project's startup times. The median falls from 1.80 s to 1.20 s in build 124 and stays below the 1.5 s target.](docs/images/helix.svg)](docs/images/helix.svg)

## How it works

- **Leave work running.** Start a comparison, choose **Quit Interface** and reopen Helix later. A Rust service keeps working in your macOS session. [Schedule a check](macos/Planner/README.md) to repeat it each morning.
- **See where an answer came from.** Open a document or web page beside the chat. Expand **Worked for…** to inspect commands and output. Press ⌘3 to jump to a chat waiting for your input.
- **Review changes before applying them.** Helix uses working copies of linked folders by default. [Review a diff](macos/UI/README.md#working-copies-and-changes), apply selected files or rewind a conversation to try a different approach.

## Build from source

Helix is in development. There’s no public installer yet. The app targets macOS 14.4 and has been tested on Apple silicon. Building needs Xcode 26 or later with its command line tools and Rust 1.98 or later with Cargo. The first build needs access to crates.io.

```sh
git clone https://github.com/StanleyJohnss/helix.git
cd helix
scripts/build.sh --release
open dist/Helix.app
```

Choose **Continue with ChatGPT** and sign in through your browser. Helix uses your [ChatGPT plan or credits](crates/provider/README.md) without an API key. New chats default to GPT-6.3 Astra. Choose another model if your account doesn’t offer it.

> [!IMPORTANT]
> Only open projects you trust. Shell commands and configured MCP servers can use your Mac account’s files and network, including paths outside a working copy. Helix stores history locally and can send file contents and tool output to the model. Review [project instructions](macos/Settings/README.md) before starting a task.

For frequent local builds, [set up Apple Development signing](desktop/README.md#signing-and-background-work) to keep a stable identity for Mac permissions and Keychain. The default ad hoc signature changes with the build.

For an existing installation, use the original checkout to build updates. Back up the signing key and build counter before moving it. See [installation, updates and rollback](desktop/README.md).

## Try the example

Open **New Chat** and attach [orbit.csv](examples/orbit.csv) from the cloned repository. It contains the fictional benchmark data in the illustration. Ask Helix to do the following.

> Plot median startup time by build. Mark the cache fix and the 1.5 second target. Which build first met the target, and did every later build stay under it?

Check the result against the file. Build **124** dropped from **1.80 s to 1.20 s**, and all five later builds stayed below the target. You can [export the chart](macos/Artifacts/README.md) from the chat.

## Explore the project

Start with the [Mac user guide](macos/UI/README.md) or the [documentation index](docs/README.md). The [verification log](docs/progress.md) distinguishes live ChatGPT checks from simulations. Gmail delivery and waking a sleeping Mac still need live verification.

Found a bug? [Open an issue](https://github.com/StanleyJohnss/helix/issues/new/choose) with a small example. For sensitive reports, follow the [security policy](SECURITY.md).

## License

Helix source code is licensed under the [GNU General Public License, version 3 only](LICENSE) (`GPL-3.0-only`).

Third-party components retain their own licenses. The app includes the [Inter font license](assets/macos/Fonts/Inter-OFL.txt) and the licenses of ripgrep, the Rust standard library and all linked crates alongside the GPL in `Contents/Resources`. The build collects them with [`scripts/notices.py`](scripts/notices.py).
