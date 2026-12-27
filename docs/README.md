# Helix documentation

[Build Helix](../README.md#build-from-source) and [try the sample project](#try-the-example), or start with the [Mac user guide](../macos/UI/README.md).

## Using Helix

| I want to… | Start here |
| --- | --- |
| Sign in, choose a model or check plan limits | [ChatGPT](../crates/provider/README.md) · [Settings](../macos/Settings/README.md) |
| Find a file, open a shell or preview a local site | [Workspace](../macos/Workspace/README.md) · [Terminal](../macos/Workspace/README.md#use-a-terminal) · [DevTools](../macos/Browser/README.md#inspect-a-web-page) |
| Work with a folder and review edits | [Project folders](../macos/UI/README.md#choosing-a-project) · [Changes and rewind](../macos/UI/README.md#working-copies-and-changes) |
| Review a diff, commit and open a pull request | [Code review](../macos/UI/README.md#review-changes) · [Git panel](git.md) |
| Edit working notes or inspect usage by agent | [Memory and usage](../macos/UI/README.md#sidebar-and-activity) · [Agent types](../macos/UI/README.md#agent-types) |
| Reuse a prompt or connect tools | [Saved prompts](design/commands/README.md) · [Skills and MCP](../crates/extensions/README.md) |
| Run your own commands around tools and tasks | [Hooks](hooks.md) |
| Follow a command or find an earlier result | [Bash and Code Mode](../crates/worker/README.md) · [Memory and sources](../crates/memory/README.md) |
| Read pages, work with mail or control a Mac | [Browser and Mac](../macos/Browser/README.md) · [Gmail](../crates/gmail/README.md) |
| Explore large datasets or run read-only SQL | [Data Studio](design/workspace/DESIGN.md#data-studio) |
| Follow a task on a phone | [Mobile Remote](../macos/Settings/README.md#mobile-remote) |
| Create or export a visualization | [Interactive replies](../macos/Artifacts/README.md) |
| Inspect a 3D model or check a part before printing | [Gearbox tutorial](#try-the-gearbox) · [Workspace](design/workspace/DESIGN.md#3d-models) · [Sample models](../crates/cad/examples/models) |
| Schedule work or react to new mail and files | [Scheduled tasks](../macos/Planner/README.md) · [Triggers](../macos/Planner/README.md#start-on-new-mail-or-a-folder-change) · [Login and wake](../macos/System/README.md) |
| Start tasks from another app | [Quick Entry](../macos/UI/README.md#window-and-data-controls) · [The helix command](../desktop/README.md#the-helix-command) · [Shortcuts](../desktop/README.md#shortcuts-actions) |
| Install, update or recover the app | [Desktop guide](../desktop/README.md) · [Update verification](../crates/updater/README.md) |

## Try the example

To reproduce the [startup chart](images/helix.svg), open **New Chat** and attach [orbit.csv](../examples/orbit.csv) from the cloned repository.

> Plot median startup time by build. Mark the cache fix and the 1.5 second target. Which build first met the target, and did every later build stay under it?

Check the result against the file. Build **124** dropped from **1.80 s to 1.20 s**, and all five later builds stayed below the target. You can [export the chart](../macos/Artifacts/README.md) from the chat.

## Try the gearbox

Open a copy of [gearbox.hcad](../crates/cad/examples/models/gearbox.hcad) in Helix with ⌘O. In **Parameters**, move **Crank angle** and watch the output wheel. Releasing a slider saves the change. Open **Build It** to inspect the parts, clearances and print warnings.

[![Six views of the two-stage gearbox rendered by Helix, including a cross section and an exploded view of the crank, compound gear and output wheel.](images/gearbox.png)](images/gearbox.png)

> How far does the output wheel turn for one full turn of the crank? Show the calculation and point out which part might need support when printed.

Each stage has a 14-tooth pinion and a 36-tooth wheel. The output turns **360° × (14/36)² ≈ 54.4°** in the same direction as the crank. Helix flags the underside of the crank arm. Try [another model](../crates/cad/examples/models) or [export the model](design/workspace/DESIGN.md#3d-models) as STL, 3MF, STEP or GLB.

## Gallery

### Open documents beside the chat

Word, Excel, PowerPoint and PDF files open next to the conversation. Helix keeps [earlier versions](design/workspace/DESIGN.md), so you can compare two of them or restore an old one.

[![A chat about December invoices beside the open Excel sheet, with the new invoice in the last row and the totals below.](images/documents.png)](images/documents.png)

### Play with an answer

Ask a “what if” question and Astra can reply with a [chart, simulation or small web app](../macos/Artifacts/README.md) that works inside the chat.

[![A break-even planner in a chat reply, with sliders for price and customers per month above a bar chart of cash over twelve months.](images/interactive.png)](images/interactive.png)

### Choose a look

Choose from twelve [themes](design/themes/README.md) in **View → Theme** or press ⇧⌘K and type a theme name. In **Settings → Appearance**, pair a light theme with a dark one and Helix switches when your Mac does. You can also arrange the sidebar sections and panel tabs.

[![The same Orbit chat in all twelve Helix themes, from Instrument to Bauhaus.](images/themes.png)](images/themes.png)

The screenshots show sample data.

## Performance and licensing

The [load report](load.md#idle-memory-of-an-installed-app) covers idle memory and CPU. The [token audit](token-audit.md) measures request sizes with a simulated provider.

Helix uses [GPL-3.0-only](../LICENSE). Third-party components retain their own licenses. The app includes the [Inter font license](../assets/macos/Fonts/Inter-OFL.txt) and the licenses of ripgrep, the Rust standard library and linked crates in `Contents/Resources`. See the [notice collector](../scripts/notices.py).

## Design and implementation

The [Rust service](../src/main.rs) owns runs, recovery, schedules and side effects. The [AppKit and SwiftUI client](../macos/UI/) connects through a [local protocol](ipc.md). The service can continue after you quit the interface.

The design documents below describe intended behavior. For what has been tested, see the [verification log](progress.md), [context benchmark](context-benchmark.md) and [local context report](context-report.md).

| Area | Design documents |
| --- | --- |
| Goals and scope | [Product](product.md) · [Acceptance criteria](acceptance.md) · [Original implementation brief](launch.md) |
| Runs, cancellation and recovery | [Runtime](runtime.md) · [Scheduling](schedules.md) |
| Models and tools | [ChatGPT integration](openai.md) · [Integrations](integrations.md) |
| Desktop | [Conversation design](experience.md) · [Instrument](design/instrument/CONCEPT.md) · [Window host experiment](gpui.md) |
| Security history | [Work log](SECURITY_LOG.md) · [Report a security issue](../SECURITY.md) |

The [evaluation tasks](../scripts/eval/README.md) measure the quality and cost of whole tasks.

For development setup, checks and pull requests, see [Contributing](../CONTRIBUTING.md).
