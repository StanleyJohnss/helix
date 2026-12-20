# Setting up Helix

A new, empty profile opens **Set up Helix** once. Connect ChatGPT there or choose **Skip for now**. Expand **Mac control**, **Chrome tabs**, **Startup and wake** or **Gmail** to configure them. Reopen setup in **Settings → Set Up Helix…**.

Astra and its subagents have tools by default in chats and scheduled tasks, including existing ones. A project sets the working directory. Commands run with your macOS account’s file and network access. Astra can use conversation context to form web searches. You can give Astra specific limits in your instructions. Restarting, updating Helix or switching projects keeps the same tool access.

**Settings → Appearance** previews the chat font and size. Inter at 14 points is the default. Existing choices carry over. These controls and the View menu use the same preferences.

**Settings → ChatGPT** manages accounts and sign-out. The sidebar shows the profile name when ChatGPT supplies one. An older registration can recover its name on the next successful catalog refresh. When the name is missing, type a **Display name** and choose **Save**. Clear the field and choose **Reset** to remove it. This name stays on this Mac, is scoped to that registration and never decides which account to use.

ChatGPT capabilities are checked on normal requests. **Check again** reloads the catalog if Astra or Persistent is unavailable.

**Settings → [Browser & Mac](../Browser/README.md)** shows the macOS permissions for controlling apps and taking snapshots. macOS may require renewed permissions after a local rebuild or move. Astra can use sign-ins in Helix Browser. To share a Chrome tab, select it with the extension.

**Settings → [Gmail](../../crates/gmail/README.md)** connects one mailbox. Choose the level of access when you sign in. **Read only** is the default. With the appropriate access, a clear request to send a message or move it to Trash takes effect without a second confirmation. Schedules linked to a disconnected mailbox can continue other work. They keep their original address even if you connect another one.

**Settings → [Background](../System/README.md)** shows the service running in your current session. Start at login and scheduled wake are separate options. Turning on scheduled wake requires administrator approval.

## Usage limits

The indicator next to the model shows the lowest remaining percentage reported for the selected ChatGPT account. Its clock counts down to that period’s reset. The display changes from **2d 5h** to **3h 09m**, **27m** and **<1m**. A percentage without a clock means the provider supplied no reset time.

Hover to compare each reported period. Click to open a small native panel with remaining balances, progress bars, local reset times and the time of the last report. In a narrow window the widget can shrink to a ring. The tooltip and details still show each percentage and countdown. An orange dot marks an exhausted period or a pause reported by ChatGPT.

- Helix uses limit data returned with normal requests. Opening the native panel never sends a model request. Helix does not estimate your allowance from token counts.
- After 15 minutes the percentage leaves the composer. With a known future reset it remains under **Last reported** in **Limits** until that reset. Other readings expire immediately at 15 minutes. If there is no reading, **↗ Usage** opens [ChatGPT Usage](https://chatgpt.com/settings/usage) in your default browser. Verify the account there. The browser can be signed in to a different account.
- Earlier versions could store a separate Usage web session. When that account’s old store exists, **Settings → ChatGPT → Remove old Usage data…** lets you remove it after confirmation. Removing it leaves your ChatGPT connection, chats and browser data intact.

Run `macos/Settings/test.sh` to check account switching, cancellation, profile isolation, independent reset times, expiry and countdowns using synthetic data. The checks do not sign in or make plan requests.
