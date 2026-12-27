# Scheduled Tasks

Open **Scheduled Tasks** with ⌘2. Connect a ChatGPT profile with plan access. A project is optional.

You can quit the interface and leave tasks running in your current Mac session. Check the service and **Start at macOS login** in [Settings → Background](../System/README.md). If startup is off or unconfirmed, open Helix after each Mac login.

If macOS needs your approval, choose **Open Login Items…** and allow Helix. Choose **Not Now** to keep your settings. Helix remembers your choice for that request. You can finish setup later in **Settings → Background**.

## Set up a task

1. Choose **Add**. Enter a title and instructions, choose a project or **Task folder**, check the ChatGPT profile, and set the date, time and zone. A new task defaults to one run tomorrow at 09:00 in the current zone. The zone stays fixed when you travel. In the time zone picker, click a row or use the arrow keys and Return. Return also chooses a single search result. Escape keeps the previous zone. Repeat options include daily, weekdays and weekly on the start date’s weekday.
2. Choose **Local continuation** or **Persistent**. Local continuation is the default. Tasks created here use GPT-6.3 Astra on your selected ChatGPT plan. To enable Persistent for new tasks, complete a Persistent turn with that model and profile. Existing tasks keep their mode if the profile reports **Not tested**.
3. New and existing tasks use the same tools as a project chat. Put search instructions and any limits on the work in the prompt. Helix adds a previously saved search topic to the instructions if it was missing. When Gmail is connected, new tasks keep that mailbox. If it disconnects, other work can still run.
4. **Wake Mac for this task** is off by default. If an active task requests a wake and the helper needs setup, choose **Open Background Settings…** and turn on **Wake this Mac**. If you skip setup, the task stays scheduled and can run when the Mac is available. Check **Mac wake** in the task details for confirmation.
5. Choose **Schedule**. The service combines missed occurrences into one run. Each run gets its own chat. **Task folder** gives one schedule a working folder shared by its runs. Follow-up messages in those chats use the same folder. Deleting a run’s chat leaves the files in place.

To schedule a task with another model, choose it in the chat composer and ask Helix to schedule the work. Give it the time and the instructions for each run. The schedule keeps that chat’s model and effort. A missing model or unsupported effort blocks the run until available again. Open **Scheduled Tasks** to review or edit it.

### Start on new mail or a folder change

Under **Start**, choose **New mail** or **Folder change** instead of **At a time**.

- **New mail** takes a [Gmail search](https://support.google.com/mail/answer/7190), such as `from:billing has:attachment`, and uses the Gmail account bound to the task. Helix checks about once a minute while the service runs. This uses no ChatGPT plan until a message matches.
- **Folder change** watches a folder and its subfolders for added, changed, renamed and removed files. Helix compares sizes and modification times. Replacing a file while keeping both unchanged does not start a run. A later rename still counts as one change. A run starts a few seconds after the changes stop. macOS may ask you to allow access to folders such as Documents.
- Mail and files that are already there do not start a run. The task shows **Watching** once Helix has recorded the starting point.
- Each run gets your instructions and a list of up to 50 new messages (ID, sender and subject) or changed paths. Helix marks the list as external data.
- Anything that arrives during a run waits for one follow-up run. **Runs per day, at most** is 20 unless you change it. Later arrivals wait until the next day.
- Save the task's output in another folder. Helix cannot tell its own changes from yours, so a task that writes to the watched folder starts itself again until it reaches the daily limit.
- Pausing forgets what was waiting. After **Resume**, only new arrivals count. **Run Now** also takes whatever is waiting and does not count toward the limit.
- Triggers do not wake the Mac. New mail and changes from that time are found when it is awake. If Gmail is signed out or another account is connected, the task waits for its own account.

In chat, ask Helix to run a task when mail arrives or a folder changes.

## Review tasks and results

Search titles, instructions and project names. The filter menu can show just active, paused or past tasks and sort them by next run or task name. Select a row to see the instructions, next deadline, time zone, accounts and any reason the task is waiting. In a wide window you can switch tasks without closing the details. Use **All tasks** or press Escape to return to the list in a narrow window.

Choose **Run Now** in the task details or the row’s context menu to start work in a new chat. This uses your ChatGPT plan and keeps future dates and Mac wake requests. A paused task stays paused. A finished task stays in **Past tasks**. If a run is already due, the button starts that run once, including any missed dates. While a run is active, use **Open current run**.

**Run history** shows the result preview and start time. **Manual run** identifies extra runs started with **Run Now**. Expand **Timing and usage** to check the planned and actual times, combined deadlines and reported token counts. Totals include the run’s subagents and exclude later turns in the same chat. Cached tokens count toward input. **View chat** opens the complete conversation, including outstanding questions.

## Change a task

**Edit** preserves the project, ChatGPT profile and any assigned Gmail address. To change one of them, open **… → Cancel task…**, then create another task. Pausing or editing an active recurring task invalidates the old run. Work already sent to external services may still finish. **Resume** skips recurring dates missed while paused. A paused one-time task whose date has passed runs at the next opportunity. Cancellation preserves previous chats.

Under **Past tasks**, choose **Delete task…** in the details or the row’s context menu. Confirm to permanently remove the schedule and its run history. The chats and files remain available, including the original task folder for follow-up messages. You can delete a finished or cancelled task once its last run has stopped. Cancelled tasks cannot run again.

## Local checks

- Run `macos/Planner/Tests/verify.sh` to check the task folder default, account bindings, original revision, wall time and Persistent availability for new and existing tasks.
- Build with `scripts/build.sh --fixture`, then run `python3 -B macos/Planner/Tests/briefing.py`. A private temporary copy drives the hidden interface through its command harness, quits it and seeds three missed daily deadlines in the stopped test database. The service starts one briefing without a window. A restart restores the question, two exact lines of real shell output and the selected state of all four interactive views. The test checks the answer and the single recorded result, verifies that Gmail only searched, and cancels the simulated wake.

The briefing check substitutes ChatGPT, Gmail, web search and power events. It changes neither the Mac clock nor service registration. The latest due minute is 17 minutes before the test minute. Measured delay includes seconds spent starting the service. The [calendar checks](../../crates/calendar/README.md) use a fixed clock for exact timing, daylight saving transitions and revision changes.
