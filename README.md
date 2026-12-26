<p align="center">
  <img src="docs/images/helix-icon.png" width="88" height="88" alt="">
</p>

<h1 align="center">Helix</h1>

<p align="center">
  <strong>The native agent harness for your Mac.</strong><br>
  A Rust engine gives GPT-6.3 Astra tools, memory and time to finish. It runs on your ChatGPT plan, without an API key.
</p>

<p align="center">
  <a href="#build-from-source">Build on macOS</a> ·
  <a href="https://github.com/StanleyJohnss/helix/releases/latest">Latest release</a> ·
  <a href="#what-you-can-do">What&nbsp;it&nbsp;does</a> ·
  <a href="#try-the-gearbox">Try&nbsp;the&nbsp;gearbox</a> ·
  <a href="docs/README.md">Guides</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

[![Helix charts the fictional Orbit project's startup times. The median falls from 1.80 s to 1.20 s in build 124 and stays below the 1.5 s target.](docs/images/helix.svg)](docs/images/helix.svg)

## Is Astra still solving the right problem on step 200?

You ask Astra to investigate [slow startup times](#try-the-example). Halfway through, you discover the benchmark was wrong. Send the corrected file while the task runs, check which numbers Astra kept in its notes, and open the command that produced the original result.

Helix is [designed for that change of course](docs/product.md).

- **The model manages its working memory.** Astra can set aside a long log and retrieve just the lines it needs later. Helix keeps your instructions, answers and [original records](crates/memory/README.md) separately. Open **View → Working Memory** to correct the notes or read an earlier version.
- **Tasks keep running when you quit the interface.** A Rust service runs in your macOS login session. When you return, expand **Worked for…** to inspect commands and follow each agent’s work. Press ⌘3 to find a chat waiting for you.
- **You choose what lands in your project.** By default, Helix edits a working copy of each linked folder. [Review the diff](macos/UI/README.md#working-copies-and-changes), apply selected files or [rewind the chat](macos/UI/README.md#rewind-a-chat) to try another approach.

Astra can use [Bash and Code Mode](crates/worker/README.md), search the web, work in a [browser or Mac app](macos/Browser/README.md) and delegate parts of a task to other agents. Computer Use reads the controls of an app directly, so it doesn’t need a screenshot for every step.

## Light on your Mac, careful with tokens

The engine is written in Rust and the interface in SwiftUI and AppKit. There is no Electron.

| Measured | Result |
| --- | --- |
| Engine, idle | **7 MB** of memory and 0% CPU |
| Engine, interface and wake helper, idle | **94 MB** of memory |
| Instructions and tool definitions in a short request | **About 9 KB**. Astra looks up the rest when it needs it |
| MCP reply with a 200-row table | **58% smaller**, from 23.4 to 9.7 KB, because repeated data is sent once |
| Next request in an ordinary chat | Starts with the whole previous request, so the provider can reuse its cache |

Idle memory comes from [an installed Helix 0.2.0](docs/load.md#idle-memory-of-an-installed-app). The request sizes come from the [token audit](docs/token-audit.md), which used a test model.

## What you can do

| When you have… | Try this |
| --- | --- |
| A change in your repository | Run [`git diff \| helix "review this change"`](desktop/README.md#the-helix-command), or use [`/review`](macos/UI/README.md#review-changes) for a second opinion from an agent that hasn’t read the chat. Send a failing PR check back to Astra from the [Git panel](docs/git.md). |
| Two tasks in the same Git project | Give each chat its own [branch and worktree](docs/git.md#give-a-chat-its-own-branch). Review individual lines before staging them. |
| A large dataset | Open CSV, Parquet or SQLite in [Data Studio](docs/design/workspace/DESIGN.md#data-studio) to filter rows or run a read-only SQL query. |
| A task away from your keyboard | [Dictate a message](macos/UI/README.md#dictating-a-message) on your Mac or pair your phone with [Mobile Remote](macos/Settings/README.md#mobile-remote). Remote access starts off. |
| A folder of incoming reports | [Watch the folder](macos/Planner/README.md#start-on-new-mail-or-a-folder-change) for changes, or start when a Gmail search finds new mail. Write results to a separate folder so the task won’t trigger itself. |
| A question in another app | Set a [Quick Entry shortcut](macos/UI/README.md#window-and-data-controls) or pass files from [Apple Shortcuts](desktop/README.md#shortcuts-actions). Find an exact message later with ⇧⌘K and export the conversation as Markdown or JSON. |
| A workflow you repeat | Give subagents [named roles](macos/UI/README.md#agent-types), run your own [hooks](docs/hooks.md) and [sign in to MCP servers](crates/extensions/README.md#sign-in-to-a-remote-server). Press ⇧⌘U to see usage by task and agent. |

### Open documents beside the chat

Word, Excel, PowerPoint and PDF files open next to the conversation. Helix keeps [earlier versions](docs/design/workspace/DESIGN.md), so you can compare two of them or restore an old one.

[![A chat about December invoices beside the open Excel sheet, with the new invoice in the last row and the totals below.](docs/images/documents.png)](docs/images/documents.png)

### Play with an answer

Ask a “what if” question and Astra can reply with a [chart, simulation or small web app](macos/Artifacts/README.md) that works inside the chat.

[![A break-even planner in a chat reply, with sliders for price and customers per month above a bar chart of cash over twelve months.](docs/images/interactive.png)](docs/images/interactive.png)

### Choose a look

Choose from twelve [themes](docs/design/themes/README.md) in **View → Theme** or press ⇧⌘K and type a theme name. In **Settings → Appearance**, pair a light theme with a dark one and Helix switches when your Mac does. You can also arrange the sidebar sections and panel tabs.

[![The same Orbit chat in all twelve Helix themes, from Instrument to Bauhaus.](docs/images/themes.png)](docs/images/themes.png)

The screenshots show sample data.

## Try the gearbox

Open a copy of [gearbox.hcad](crates/cad/examples/models/gearbox.hcad) in Helix with ⌘O. In **Parameters**, move **Crank angle** and watch the output wheel. Releasing a slider saves the change. Open **Build It** to inspect the parts, clearances and print warnings.

[![Six views of the two-stage gearbox rendered by Helix, including a cross section and an exploded view of the crank, compound gear and output wheel.](docs/images/gearbox.png)](docs/images/gearbox.png)

> How far does the output wheel turn for one full turn of the crank? Show the calculation and point out which part might need support when printed.

Each stage has a 14-tooth pinion and a 36-tooth wheel. The output turns **360° × (14/36)² ≈ 54.4°** in the same direction as the crank. Helix flags the underside of the crank arm. Try [another model](crates/cad/examples/models) or [export the model](docs/design/workspace/DESIGN.md#3d-models) as STL, 3MF, STEP or GLB.

## Build from source

Helix 0.2.1 ships as source code. The app targets **macOS 14.4 or later** and has been tested on Apple silicon. You’ll need **Xcode 26+** with its command line tools, **Rust 1.98+** with Cargo and access to crates.io for the first build.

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

To reproduce the chart above, open **New Chat** and attach [orbit.csv](examples/orbit.csv) from the cloned repository.

> Plot median startup time by build. Mark the cache fix and the 1.5 second target. Which build first met the target, and did every later build stay under it?

Check the result against the file. Build **124** dropped from **1.80 s to 1.20 s**, and all five later builds stayed below the target. You can [export the chart](macos/Artifacts/README.md) from the chat.

## Explore the project

Start with the [Mac user guide](macos/UI/README.md) or the [documentation index](docs/README.md). The [verification log](docs/progress.md) distinguishes live ChatGPT checks from simulations. Gmail delivery and waking a sleeping Mac still need live verification.

Found a bug? [Open an issue](https://github.com/StanleyJohnss/helix/issues/new/choose) with a small example. For sensitive reports, follow the [security policy](SECURITY.md).

## License

Helix source code is licensed under the [GNU General Public License, version 3 only](LICENSE) (`GPL-3.0-only`).

Third-party components retain their own licenses. The app includes the [Inter font license](assets/macos/Fonts/Inter-OFL.txt) and the licenses of ripgrep, the Rust standard library and all linked crates alongside the GPL in `Contents/Resources`. The build collects them with [`scripts/notices.py`](scripts/notices.py).
