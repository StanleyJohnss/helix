# Setting up Helix

A new, empty profile opens **Set up Helix** once. Connect ChatGPT there or choose **Skip for now**. Expand Mac control, Chrome tabs, Background tasks or Gmail only if needed. Reopen setup in **Settings → Set Up Helix…**. Existing users keep their account and permissions. macOS may require renewed permissions after a local rebuild or move.

**Settings → ChatGPT** manages accounts and sign-out. Capabilities are checked on normal requests. **Check again** reloads the catalog if Astra or Persistent is unavailable. For Chrome sharing and Mac permissions see [Browser & Mac](../Browser/README.md). The [service controls](../System/README.md) separate this session from login startup and privileged wake.

## Usage limits

The indicator next to the model shows the lowest remaining percentage reported for the selected ChatGPT account. Its clock counts down to that period’s reset. The display changes from **2d 5h** to **3h 09m**, **27m** and **<1m**. A percentage without a clock means the provider supplied no reset time.

Hover to compare each reported period. Click to open a small native panel with remaining balances, progress bars, local reset times and the time of the last report. In a narrow window the percentage stays visible and the countdown moves into this panel and the tooltip. An orange dot marks an exhausted period or a pause reported by ChatGPT.

- Helix uses limit data returned with normal requests. Opening the panel never starts a request or a separate sign-in. Helix does not estimate your allowance from token counts.
- Each period disappears at its reported reset or after 15 minutes, whichever comes first. If no current balance is available, the control reads **Limits**. A later response can supply new values. **Manage usage** opens [ChatGPT Usage](https://chatgpt.com/settings/usage) in your default browser.
- Earlier versions could store a separate Usage web session. When that account’s old store exists, **Settings → ChatGPT → Remove old Usage data…** lets you remove it after confirmation. Removing it leaves your ChatGPT connection, chats and browser data intact.

Run `macos/Settings/test.sh` to check account switching, cancellation, profile isolation, independent reset times, expiry and countdowns using synthetic data. The checks do not sign in or make plan requests.
