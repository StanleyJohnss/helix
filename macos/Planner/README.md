# Scheduled Tasks

Open **Scheduled Tasks** with ⌘2. Create a project and connect a ChatGPT profile with access to Astra before scheduling work.

**Service running** means Helix can work in your current Mac session after you quit the interface. **Start at macOS login** controls automatic startup after signing in to your Mac. If startup is off or unconfirmed, open Helix after each Mac login. **Wake this Mac** controls the separate, optional wake helper. Use **Manage…** to check [Background settings](../System/README.md).

## Set up a task

1. Choose **New task**. Enter a title and instructions, check the project and ChatGPT profile, and set the date, time and zone. A new task defaults to one run tomorrow at 09:00 in the current zone. The zone stays fixed when you travel. Repeat options include daily, weekdays and weekly on the start date’s weekday.
2. Choose **Local continuation** or **Persistent**. Local continuation is the default. Each run uses the selected ChatGPT plan. Native Persistent has to be available on that profile.
3. Under **Tools**, grant only the access this task needs. New tasks start with no tools. For web research, provide a separate public topic or answer the question in chat when the run starts. Gmail is tied to the displayed mailbox. Reading mail does not authorize sending.
4. **Wake Mac for this task** is off by default. Turning it on saves a request. **Manage…** leads to [Background settings](../System/README.md) for login startup and the optional wake helper. If Helix cannot confirm a wake, the task can run when the Mac is available.
5. Choose **Schedule**. The service combines missed occurrences into one run. Open the task to see the next deadline, any blocked run and its reason, and history. **View chat** opens the run’s conversation, including outstanding questions.

## Change a task

**Edit…** preserves the project and ChatGPT profile. To change either, cancel the task and create another. Pausing or editing an active recurring task invalidates the old run. Work already sent to external services may still finish. **Resume** skips recurring dates missed while paused. A paused one-time task whose date has passed runs at the next opportunity. Cancellation preserves previous chats.

## Local checks

- Run `macos/Planner/Tests/verify.sh` to verify that an edit preserves the original scope and requested wall time and rejects a switched mailbox.
- Build with `scripts/build.sh --fixture`, then run `python3 -B macos/Planner/Tests/briefing.py`. A private temporary copy drives the hidden interface through its command harness, quits it and seeds three missed daily deadlines in the stopped test database. The service starts one briefing without a window. A restart restores the question, two exact lines of real shell output and the selected state of all four interactive views. The test checks the answer and the single recorded result, verifies that Gmail only searched, and cancels the simulated wake.

The briefing check substitutes ChatGPT, Gmail, web search and power events. It changes neither the Mac clock nor service registration. The latest due minute is 17 minutes before the test minute. Measured delay includes seconds spent starting the service. The [calendar checks](../../crates/calendar/README.md) use a fixed clock for exact timing, daylight saving transitions and revision changes.
