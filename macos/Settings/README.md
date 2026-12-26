# Setting up Helix

A new, empty profile opens **Set up Helix** once. Connect ChatGPT there or choose **Skip for now**. After connecting a plan, you can [sign in separately to show remaining limits](#usage-limits). Expand **Mac control**, **Chrome tabs**, **Startup and wake** or **Gmail** to configure them. To check their status or change these options later, open **Settings → Overview**.

Your selected model and its subagents have tools by default in chats and scheduled tasks, including existing ones. A project sets the working directory. Commands run with your macOS account’s file and network access. The model can use conversation context to form web searches. Restarting, updating Helix or switching projects keeps the same tool access.

Settings open in the main window, in place of the chat. Press ⌘, or click your name at the bottom of the sidebar and choose **Settings**. **Back** or Esc returns to the chat. Unsaved instructions and a sign-in in progress stay until you quit the interface.

Choose a [theme](../../docs/design/themes/README.md) in **Settings → Appearance** or **View → Theme**, or press ⇧⌘K and type its name, such as `Washi`. Helix starts in Instrument and follows macOS. Choose **Light** or **Dark** to override the system mode. Zine is always light. Cyberpunk, Night Shift and Phosphor are always dark. Your mode choice returns when you pick a theme that supports both.

To use different themes during the day and at night, select **System** and turn on **Match System with Separate Themes**. Pick the light and dark themes independently. Helix switches when your Mac does. Choosing **Light** or **Dark** keeps that side of the pair until you return to **System**. Choosing a theme directly turns matching off and keeps the pair for next time.

**Dock icon** selects a white or black background for Coil while Helix runs. Helix remembers the choice on this Mac independently of theme and mode. The original white icon appears in Finder and in the Dock after you quit Helix. The chat preview reflects the same font and size as the View menu. New profiles use Inter at 14 points.

**Settings → Instructions → Global instructions** shows the active file for all chats, scheduled tasks and subagents on this Mac, across projects and ChatGPT accounts. Helix uses `~/.helix/agents.md` unless a nonempty `~/.helix/AGENTS.override.md` takes precedence. Edit the file directly or enter a preference such as “Ask me before deleting files or emails” and choose **Save** or press ⌘S. The change applies to subsequent requests. **Revert** discards unsaved changes. If the file changes elsewhere, copy any edits you want to keep before choosing **Discard Draft and Reload**.

**Project instructions** are separate from the global editor. At the start of a task, Helix checks each folder from the Git root down to the selected folder. Outside Git it checks the selected folder alone. Linked folders have their own rules. Files deeper in a folder are named to Astra, which reads them before changing something there. In each folder Helix uses the first nonempty file in this order — `AGENTS.override.md`, `AGENTS.md`, then `CLAUDE.md`. **Fall back to CLAUDE.md** is on by default. Switching it off skips the last file for new tasks across all projects. The switch saves immediately and leaves your draft untouched. Your request takes priority over files, and rules closer to the working folder take priority over global rules.

**Settings → Protected Mode** is optional and off on a new install. When it is on, commands see only the chat’s project and have no network, and web search, MCP, Gmail, Mac control and scheduling are off.

**Settings → ChatGPT** manages accounts and sign-out. **Plan and usage** shows the limits ChatGPT last reported. The sidebar shows the profile name when ChatGPT supplies one. An older registration can recover its name on the next successful catalog refresh. When the name is missing, type a **Display name** and choose **Save**. Clear the field and choose **Reset** to remove it. This name stays on this Mac, is scoped to that registration and never decides which account to use. **Daily tip from your chats** is off by default. It sends chat titles and message excerpts to Astra once a day. The text beside the switch lists what is sent.

Open the model menu in a chat to choose a model available to your account. GPT-6.3 Astra is the default. Effort levels, Persistent and web search depend on the model. If Astra or one of its features is unavailable, **Check again** reloads the model catalog. When ChatGPT pauses requests, Helix shows its reported reset time if available. **Check again** can clear the pause after a successful catalog refresh. **Resume requests** lets you retry manually.

**Settings → [Browser & Mac](../Browser/README.md)** checks Accessibility and Screen Recording automatically when you return to Helix or focus Settings. Returning from Screen Recording triggers one ScreenCaptureKit check. Choose **Verify Access** to recheck both permissions. The check can trigger a macOS permission prompt. It does not capture a window. If an enabled switch refers to an older build, [locate and authorize the running copy](../Browser/README.md#mac-controls). Helix can use signed-in sites in its own browser. To share a Chrome tab, select it with the extension.

**Settings → [Gmail](../../crates/gmail/README.md)** connects one mailbox. Enter your Google desktop client details or import JSON once. New connections default to **Manage mail**. To change access for the same account, choose a level and click **Update access**. Your current connection stays active until Google confirms the change. With the appropriate access, a clear request to send a message or move it to Trash takes effect without a second confirmation. Schedules linked to a disconnected mailbox can continue other work. They keep their original address even if you connect another one.

**Settings → Overview → MCP servers** appears when your user `mcp.json` contains HTTP servers. **Sign In** opens your browser for a server that uses OAuth. **Sign Out** removes the sign-in from this Mac and closes the server’s connections. Servers defined by a project are not listed and cannot use a sign-in. [Details and limits](../../crates/extensions/README.md#sign-in-to-a-remote-server).

**Settings → [Background](../System/README.md)** shows whether the service is running in this session. **Start at macOS login** and **Wake this Mac** have separate switches. If macOS requires approval, the switch stays off. Choose **Open Login Items…** to allow Helix, or **Cancel Request…** to withdraw the request. In a personal build signed ad hoc or with Apple Development, turning on **Wake this Mac** asks an administrator to install a local helper for your Mac account. Turning it off cancels your next wake and removes the helper. A Developer ID build uses the notarized app’s bundled helper.

**Stop Service…** in Background opens a confirmation before interrupting work. Settings still opens after the service stops. You can change appearance and review Mac permissions. Choose **Start Service** to edit instructions or manage accounts, startup and scheduled wake.

## Mobile Remote

On your Mac, open **Settings → Background → Mobile Remote**. Remote access is off by default. A paired device can read your chats and working-copy diffs, answer questions, approve actions, send messages and start or cancel tasks. The service must be running and the Mac must be awake.

1. Choose **Tailscale** to connect over your tailnet, **Local Network** for trusted private Wi-Fi, or **Localhost only** to use a browser on this Mac. If you have several addresses, choose the one your device can reach. The default port is 7742.
2. Turn on **Allow remote access**. For Local Network, compare the certificate’s SHA-256 fingerprint with the one in Settings before trusting it. If your phone can’t show the fingerprint, use Tailscale. Keep the service on a private network.
3. Scan the QR code or choose **Copy One-Time Link** and open it on your device. Keep the link private. It works once and expires after five minutes. Enter a device name and tap **Pair Device**. To pair another device, choose **Pair Device** on the Mac.
4. In Safari, use **Share → Add to Home Screen** for quick access. If the Home Screen app asks you to pair separately, paste a fresh link there.

Use **Needs You** to find decisions. **Skip** leaves a question unanswered. Hide the card to write a separate message. **Changes** shows working-copy diffs for the chat’s project.

**Send** delivers your message at the next safe opportunity. **Wake & Send** resumes a waiting task on an awake Mac. To leave the current task or timer alone, type your message and tap **Send after this task**. The chat shows pending messages and their delivery status.

Sessions last up to 30 days. **Revoke All Devices** invalidates every session and any unused code. Turning off remote access also closes the listener. Changing the network, address or port disconnects paired devices.

## Voice input

In **Settings → Background → Voice input**, choose **Apple Speech** or **Local Whisper**. Helix asks for the microphone when you start dictation. Apple Speech also asks for Speech Recognition. If access was denied, use the link beside the microphone to open **System Settings → Privacy & Security**.

- **Apple Speech** runs on this Mac. **Auto** follows the current Russian or English keyboard, falling back to your preferred languages. Choose **RU** or **EN** to keep one language across keyboard changes. Names of open tabs, attached files and project folders and files help it recognize code. If the on-device language is missing, enable **System Settings → Keyboard → Dictation** for that language and wait for the download. Helix stops if local speech is unavailable.
- **Local Whisper** needs a trusted [whisper.cpp](https://github.com/ggml-org/whisper.cpp) `whisper-cli` executable and a compatible model on your Mac, for example in `~/.helix/models/`. Choose a multilingual model for Russian and English. **Auto** lets Whisper detect the language. Helix passes a mono 16 kHz WAV to the program on standard input, leaves its default hardware acceleration enabled and reads the transcript from standard output. Metal and Core ML support depend on your local build and model. Helix includes no weights and downloads none.

Under **Quick entry**, choose **Dictate from any app** to start dictation in the panel with a shortcut. Press the shortcut again to finish. It starts off and is separate from the shortcut for opening the panel without the microphone.

Dictation writes text into the [message draft](../UI/README.md#dictating-a-message). Only the text you choose to send becomes part of your message. Attaching an audio file with **+** sends that file as an attachment.

## Usage limits

The **Context** bar beside the model shows the last input reported for this chat as a share of the model’s context window. Click it for input tokens, the cached count and the cached share. The readings update as each model request reports its usage, even while the panel is open. Cached tokens are included in input. When the catalog omits Astra’s window, Helix labels its published size as a reference. If the reading or capacity is unknown, the bar stays empty.

**Compact context** rebuilds the next input locally. It keeps your instructions, working notes, selected excerpts and pointers to the originals. Your draft, pending questions and running tools stay in place. The token reading updates with the next reported request. **Working memory** opens the notes and version history.

After connecting ChatGPT in setup, select **Show limits from ChatGPT Usage** and click **Sign in…**. You can also do this later in **Settings → ChatGPT → Plan and usage** or use **Sign in to see limits…** in the Usage panel. This step is optional. Chat works without it, but ChatGPT can omit the percentages from its replies.

Sign in on the [ChatGPT Usage page](https://chatgpt.com/settings/usage) in the new window. If sign-in takes you to the home page, click **Open Usage**. Check that the account and workspace match the Helix account named in the title. Helix can’t verify the match. Choose **Use these limits** once you see the correct percentages. **Reconnect…** lets you switch the web account.

The interface keeps the sign-in in a separate WebKit store for each Helix account. Turning the checkbox off or signing out of that Helix account clears its Usage sign-in. Other browser data stays intact. If the site blocks embedded sign-in, changes its layout or uses unsupported labels, use **Manage usage** to check in your browser.

Open **Usage** to the left of **Context**. You can check the selected account even before you send the first message. Click either button to switch panels. Click the same button again, click outside the panel or press Esc to close it.

- **ChatGPT limits** shows the periods ChatGPT reports, including five-hour and weekly limits when available. The button shows the lowest remaining percentage. Hover for all periods or open the panel for reset times and countdowns.
- The service checks the selected ChatGPT account at startup. It checks about once a minute while the main window is visible, while work is active or pending, and during the minute before a scheduled task or chat timer. It reads the model catalog without sending a prompt or resuming paused requests. When readings are missing, opening Usage also requests a check. Checks within ten seconds share the last successful result.
- If the selected plan has no current readings, Helix can show the percentages labeled **Web** from your connected Usage page. Helix reads English and Russian labels, including the difference between used and remaining. It checks the page about every five minutes while you’re active in a chat, and when you open Usage if the reading is over a minute old. Website readings never pause or resume requests.
- **This chat** includes all recorded requests for the conversation, including subagents, research and the chat title. The cache hit rate is cached input divided by total input. **Est. token cost** compares those tokens at [Standard API rates](https://developers.openai.com/api/docs/pricing) in USD. It excludes speed, tool and cache-write premiums. Your ChatGPT plan or credits still apply. A dash means there is no reliable measurement or price.
- Each percentage disappears after 15 minutes or at its reset, whichever comes first.
- **Details…** opens the chat’s usage breakdown. **Manage usage** opens [ChatGPT Usage](https://chatgpt.com/settings/usage) in your default browser. Verify the account there. Your browser can be signed in to a different account.
- Earlier versions could store a separate Usage web session. When that account’s old store exists, **Settings → ChatGPT → Remove old Usage data…** lets you remove it after confirmation. Removing it leaves your ChatGPT connection, chats and browser data intact.

Run `macos/Settings/test.sh` to check account switching, cancellation, stopped-service behavior, background switches and usage timing. Run `python3 macos/Browser/Tests/check.py --access` for the permission checks. Both use synthetic data and leave real account and system permissions unchanged.
