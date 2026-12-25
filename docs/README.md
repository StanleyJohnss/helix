# Helix documentation

[Build Helix](../README.md#build-from-source) and [try the sample project](../README.md#try-the-example), or start with the [Mac user guide](../macos/UI/README.md).

## Using Helix

| I want to… | Start here |
| --- | --- |
| Sign in, choose a model or check plan limits | [ChatGPT](../crates/provider/README.md) · [Settings](../macos/Settings/README.md) |
| Work with a folder and review edits | [Project folders](../macos/UI/README.md#choosing-a-project) · [Changes and rewind](../macos/UI/README.md#working-copies-and-changes) |
| Commit, push and open a pull request | [Git panel](git.md) |
| Reuse a prompt or connect tools | [Saved prompts](design/commands/README.md) · [Skills and MCP](../crates/extensions/README.md) |
| Run your own commands around tools and tasks | [Hooks](hooks.md) |
| Follow a command or find an earlier result | [Bash and Code Mode](../crates/worker/README.md) · [Memory and sources](../crates/memory/README.md) |
| Read pages, work with mail or control a Mac | [Browser and Mac](../macos/Browser/README.md) · [Gmail](../crates/gmail/README.md) |
| Create or export a visualization | [Interactive replies](../macos/Artifacts/README.md) |
| Schedule work and manage background access | [Scheduled tasks](../macos/Planner/README.md) · [Login and wake](../macos/System/README.md) |
| Start tasks and read answers in Terminal | [The helix command](../desktop/README.md#the-helix-command) |
| Install, update or recover the app | [Desktop guide](../desktop/README.md) · [Update verification](../crates/updater/README.md) |

## Design and implementation

The [Rust service](../src/main.rs) owns runs, recovery, schedules and side effects. The [AppKit and SwiftUI client](../macos/UI/) connects through a [local protocol](ipc.md). The service can continue after you quit the interface.

The design documents below describe intended behavior. For what has been tested, see the [verification log](progress.md), [load measurements](load.md), [context benchmark](context-benchmark.md) and [token and tool audit](token-audit.md).

| Area | Design documents |
| --- | --- |
| Goals and scope | [Product](product.md) · [Acceptance criteria](acceptance.md) · [Original implementation brief](launch.md) |
| Runs, cancellation and recovery | [Runtime](runtime.md) · [Scheduling](schedules.md) |
| Models and tools | [ChatGPT integration](openai.md) · [Integrations](integrations.md) |
| Desktop | [Conversation design](experience.md) · [Instrument](design/instrument/CONCEPT.md) · [Window host experiment](gpui.md) |
| Security history | [Work log](SECURITY_LOG.md) · [Earlier plan](SECURITY_PLAN.md) |

The [evaluation tasks](../scripts/eval/README.md) measure the quality and cost of whole tasks.

For development setup, checks and pull requests, see [Contributing](../CONTRIBUTING.md).
