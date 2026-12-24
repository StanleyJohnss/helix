# Product goals

The most important question for Helix is whether the agent is still solving the right problem hundreds of steps into a task. By then, the user may have refined the goal, evidence may have ruled out early hypotheses, and the Mac may have gone to sleep. When results are comparable, favor the approach that takes less time and uses less of the ChatGPT plan.

## First build

The [verification log](progress.md) tracks what works and what remains unverified. In the [GPUI experiment](gpui.md), the native input field and web page were missing from the window’s accessibility tree. Helix therefore uses AppKit and SwiftUI linked directly to Rust. When a new local build is ready, the service [checks the update](../crates/updater/README.md) in the background. The owner chooses when to restart.

## Decisions for the first implementation

| Area | Scope |
|---|---|
| App | A standalone Mac app with its own request loop, projects and chats. The English interface follows familiar Codex interactions. Replies follow the user’s language. |
| Model | Use the current ChatGPT account’s catalog. Default to GPT-6.3 Astra. Support native Persistent when available and clearly label local continuation. |
| Actions | Bash, Code Mode, image tools, skills, MCP, tools loaded on demand and parallel subagents. Commands can run in the background. |
| Working memory | The selected model writes notes, chooses what goes into context, retrieves originals and can undo its edits. Authorized chats and subagents can read the project’s cold archive. |
| Research | Use OpenAI web search, consult multiple sources, investigate contradictions, cite claims where they appear and preserve the evidence. |
| Conversation | Shared instructions, appearance settings, streaming replies, progress updates, Ask with choices and free text, user intervention, status icons, elapsed time and a collapsible activity log. |
| Visualizations | Self-contained HTML, CSS, JavaScript and SVG pages alongside native charts, diagrams, simulations and mockups embedded in replies. Support expansion, state restoration and export. |
| Integrations | Gmail is the only built-in connector. Helix also has its own browser with a persistent profile, can connect to a personal tab the user selects and can control macOS apps. |
| Autonomy | Enable available tools by default. Carry out the assignment without asking for approval at each step. Pause only actions that need more information or authorization. |
| Timing | The service keeps working in the macOS login session after the interface quits. Waiting for an event, scheduling a task and waking the Mac are separate operations. Combine missed runs. |
| Identity | Helix has its own name, Dock icon and menu bar icon. It runs independently of the old client and leaves that client’s resources intact. |

## Out of scope

- Dependencies on the Codex app, an older fork, a private protocol, another app’s profile or its updates.
- A large mandatory prompt that prescribes stages for every request, repeated reminders, a compulsory plan or a full inventory of tool schemas. Keep relevant project instructions.
- Separate `read`, `write`, `edit`, `grep` and `glob` tools that duplicate shell commands and small scripts.
- Automatic memory rewrites by a second model, mandatory pruning by age or a requirement to include all previous output in every request.
- Polling the model to report progress, refresh a label, wait for a process or keep a cache warm.
- A vector memory service, routing between models and a catalog of additional mail and office connectors. Revisit these if a concrete need arises.

## Initial proposals

These were the starting points for the first build. When testing changes a decision, record why and what the change costs.

- **Window.** Start with [GPUI](https://docs.rs/gpui/latest/gpui/) in Rust. Test native WebKit integration, text input, selection, VoiceOver and a long conversation immediately. GPUI may introduce breaking changes before 1.0. A small AppKit bridge is acceptable. Keep the backend in Rust. See the [window host decision](gpui.md) for the outcome.
- **Execution.** Use Tokio, SQLite and files. Network, disk and process workloads need different limits. Measure the whole process tree. Choosing a language alone guarantees no savings.
- **Edits.** Keep targeted patching available on demand. Compare an ordinary edit with editing and verifying in a single call. An agent can use a script it writes for the task. Installing it permanently is a separate decision.
- **User data.** Store data locally. Chats in the same project can share records they have permission to read. Before introducing automatic cleanup, define retention rules, show disk usage and offer explicit deletion. Never silently delete evidence.

## Research behind the design

In [Freehand, Tables 7 and 9](https://arxiv.org/html/2612.02442v2#A5.T7), GPT-6 Astra chose to edit its history more often on long tasks. [Table 9](https://arxiv.org/html/2612.02442v2#A6.T9) reports edits on 0.2% of AutomationBench tasks and 64.3% of TB-Science tasks. The conditions differed. On two datasets, replacing model-managed context with automatic compaction changed usage while quality remained similar. The system-level results across 11 configurations cannot isolate the contribution of memory.

In [CTXAgent, Table 4](https://arxiv.org/pdf/2610.34425v1#page=23), GPT-6 Astra received the same memory score with and without self-management. It passed 71 of 80 SciCode steps with self-management and 76 without. Each condition had only three sessions. On another model, [Self-Context](https://arxiv.org/html/2612.01681v1#S5.SS3) found that reversible folding and editable conclusions together outperformed either component alone on average.

Our hypothesis is that letting Astra control and reverse context edits helps it preserve the intent of a task and reconsider conclusions when needed. Test that hypothesis on GPT-6.3 independently of token usage. Neither reported OCM results nor caching claims for the official client set performance targets for Helix.
