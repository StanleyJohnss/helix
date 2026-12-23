# Setting up Helix

A new, empty profile opens **Set up Helix** once. Connect ChatGPT there or choose **Skip for now**. After connecting a plan, you can [sign in separately to show remaining limits](#usage-limits). Expand **Mac control**, **Chrome tabs**, **Startup and wake** or **Gmail** to configure them. Reopen setup in **Settings → Set Up Helix…**.

Your selected model and its subagents have tools by default in chats and scheduled tasks, including existing ones. A project sets the working directory. Commands run with your macOS account’s file and network access. The model can use conversation context to form web searches. Restarting, updating Helix or switching projects keeps the same tool access.

Settings open in the main window, in place of the chat. Click the gear at the bottom of the sidebar, choose **Settings** in the account menu beside it, or press ⌘,. **Back** or Esc returns to the chat. Unsaved instructions and a sign-in in progress stay until you quit the interface.

**Settings → Appearance** changes the look of all Helix windows. **Theme** picks one of Instrument (default), Gouache, Cyberpunk, Blueprint, Zine or Ledger. **Mode** follows macOS by default; choose **Light** or **Dark** to override it on this Mac. Cyberpunk is dark only and Zine is light only, so **Mode** is unavailable with them and your choice returns with the next theme. The chat preview reflects the same font and size as the View menu. New profiles use Inter at 14 points.

**Settings → Instructions** applies to all chats, scheduled tasks and subagents on this Mac, across projects and ChatGPT accounts. Enter a preference such as “Ask me before deleting files or emails” and choose **Save** or press ⌘S. Helix stores it locally and sends it to the model with subsequent requests. **Revert** discards unsaved changes. To remove saved instructions, clear the field and save.

**Settings → ChatGPT** manages accounts and sign-out. **Plan and usage** shows the limits ChatGPT last reported. The sidebar shows the profile name when ChatGPT supplies one. An older registration can recover its name on the next successful catalog refresh. When the name is missing, type a **Display name** and choose **Save**. Clear the field and choose **Reset** to remove it. This name stays on this Mac, is scoped to that registration and never decides which account to use. **Daily tip from your chats** is off by default. It sends chat titles and message excerpts to Astra once a day. The text beside the switch lists what is sent.

Open the model menu in a chat to choose a model available to your account. GPT-6.3 Astra is the default. Effort levels, Persistent and web search depend on the model. If Astra or one of its features is unavailable, **Check again** reloads the model catalog. When ChatGPT pauses requests, Helix shows its reported reset time if available. **Check again** can clear the pause after a successful catalog refresh. **Resume requests** lets you retry manually.

**Settings → [Browser & Mac](../Browser/README.md)** checks Accessibility and Screen Recording automatically when you return to Helix or focus Settings. After a visit to Screen Recording from Helix, an inconclusive result triggers a one-time check with ScreenCaptureKit. If you already enabled it elsewhere, choose **Verify Access**. The check can trigger a macOS permission prompt. It does not capture a window. Local rebuilds and moves can require renewed permissions. Helix can use signed-in sites in its own browser. To share a Chrome tab, select it with the extension.

**Settings → [Gmail](../../crates/gmail/README.md)** connects one mailbox. Enter your Google desktop client details or import JSON once. New connections default to **Manage mail**. To change access for the same account, choose a level and click **Update access**. Your current connection stays active until Google confirms the change. With the appropriate access, a clear request to send a message or move it to Trash takes effect without a second confirmation. Schedules linked to a disconnected mailbox can continue other work. They keep their original address even if you connect another one.

**Settings → [Background](../System/README.md)** shows whether the service is running in this session. **Start at macOS login** and **Wake this Mac** have separate switches. If macOS requires approval, the switch stays off. Choose **Open Login Items…** to allow Helix, or **Cancel Request…** to withdraw the request. In a personal ad hoc build, turning on **Wake this Mac** asks an administrator to install a local helper for your Mac account. Turning it off cancels your next wake and removes the helper. A Developer ID build uses the notarized app’s bundled helper.

**Stop Service…** in Background opens a confirmation before interrupting work. Settings still opens after the service stops. You can change appearance and review Mac permissions. Choose **Start Service** to edit instructions or manage accounts, startup and scheduled wake.

## Usage limits

The **Context** bar beside the model shows the last input reported for this chat as a share of the model’s context window. Click it for input tokens, the cached count and the cached share. The readings update as each model request reports its usage, even while the panel is open. Cached tokens are included in input. When the catalog omits Astra’s window, Helix labels its published size as a reference. If the reading or capacity is unknown, the bar stays empty.

**Compact context** rebuilds the next input locally. It keeps your instructions, working notes, selected excerpts and pointers to the originals. Your draft, pending questions and running tools stay in place. The token reading updates with the next reported request. **Working memory** opens the notes and version history.

After connecting ChatGPT in setup, select **Show limits from ChatGPT Usage** and click **Sign in…**. You can also do this later in **Settings → ChatGPT → Plan and usage** or use **Sign in to see limits…** in the Usage panel. This step is optional. Chat works without it, but ChatGPT can omit the percentages from its replies.

Sign in on the [ChatGPT Usage page](https://chatgpt.com/settings/usage) in the new window. If sign-in takes you to the home page, click **Open Usage**. Check that the account and workspace match the Helix account named in the title. Helix can’t verify the match. Choose **Use these limits** once you see the correct percentages. **Reconnect…** lets you switch the web account.

The interface keeps the sign-in in a separate WebKit store for each Helix account. Turning the checkbox off or signing out of that Helix account clears its Usage sign-in. Other browser data stays intact. If the site blocks embedded sign-in, changes its layout or uses unsupported labels, use **Manage usage** to check in your browser.

Open **Usage** to the left of **Context**. You can check the selected account even before you send the first message. Click either button to switch panels. Click the same button again, click outside the panel or press Esc to close it.

- **ChatGPT limits** shows the periods ChatGPT reports, including five-hour and weekly limits when available. The button shows the lowest remaining percentage. Hover for all periods or open the panel for reset times and countdowns.
- The service checks the selected ChatGPT account at startup and about once a minute while signed in, even with the window closed. It reads the model catalog without sending a prompt or resuming paused requests. When readings are missing, opening Usage also requests a check. Checks within ten seconds share the last successful result.
- If the selected plan has no current readings, Helix can show the percentages labeled **Web** from your connected Usage page. Helix reads English and Russian labels, including the difference between used and remaining. It checks the page about every five minutes while you’re active in a chat, and when you open Usage if the reading is over a minute old. Website readings never pause or resume requests.
- **This chat** includes all recorded requests for the conversation, including subagents, research and the chat title. The cache hit rate is cached input divided by total input. **Est. token cost** compares those tokens at [Standard API rates](https://developers.openai.com/api/docs/pricing) in USD. It excludes speed, tool and cache-write premiums. Your ChatGPT plan or credits still apply. A dash means there is no reliable measurement or price.
- Each percentage disappears after 15 minutes or at its reset, whichever comes first.
- **Details…** opens the chat’s usage breakdown. **Manage usage** opens [ChatGPT Usage](https://chatgpt.com/settings/usage) in your default browser. Verify the account there. Your browser can be signed in to a different account.
- Earlier versions could store a separate Usage web session. When that account’s old store exists, **Settings → ChatGPT → Remove old Usage data…** lets you remove it after confirmation. Removing it leaves your ChatGPT connection, chats and browser data intact.

Run `macos/Settings/test.sh` to check account switching, cancellation, stopped-service behavior, background switches and usage timing. Run `python3 macos/Browser/Tests/check.py --access` for the permission checks. Both use synthetic data and leave real account and system permissions unchanged.
