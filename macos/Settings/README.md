# Usage limits

Click **Limits** next to the model and choose **Open Usage**. If requests have paused, the same action is **Manage usage**. Helix opens [ChatGPT Usage](https://chatgpt.com/settings/usage) in its own window. Sign in there manually and check the account and workspace. The page uses a separate web sign-in, whose identity Helix cannot verify against the selected plan account. **Open in Browser** gives you a direct fallback when embedded sign-in is unsupported. Helix cannot read that browser’s limits.

The indicator shows the smallest remaining percentage among recognized five-hour, weekly and monthly limits. Its clock counts down to that period’s reset. As the deadline approaches, the display changes from **2d 5h** to **3h 09m**, **27m** and finally **<1m**. The timer updates locally. A missing or ambiguous reset leaves the percentage visible on its own.

Hover for each period’s remaining balance and countdown. Click for progress bars, reset dates in local time and the last observation time. This also works in a narrow window where only the percentage fits. An orange dot indicates a reported pause or an observed zero balance. The website remains the authoritative source for [plan limits and credit balances](https://help.openai.com/en/articles/20001516-managing-usage-with-gpt-6-astra-in-chatgpt-and-codex). A separate limit can apply to Helix.

- **Read visible limits** retries the current view after you scroll. **Refresh** reloads the official page, with at least five seconds between requests. **Refresh every minute** works while this window is visible after a successful reading. Closing it stops refreshes. Main-page HTTP 429 and 5xx responses trigger backoff and respect Retry-After.
- A private WebKit content world reads labeled values in a visible Usage panel on the official route. It recognizes English and Russian labels, including the difference between used and remaining. Unsupported layouts, conflicting values and hidden cards may prevent a reading. No model calls, API keys, browser automation, imported cookies or private endpoints are needed.
- The reading expires after five minutes or at the first recognized reset, whichever comes first. Click **Limits → Refresh Usage** for a new reading. Re-reading the same document does not extend that lifetime. Readings stay in memory and clear on account change.
- The web sign-in persists in a dedicated WebKit store for each Helix registration. **Clear web sign-in** removes that store’s site data. Signing out of the account in Helix also clears its Usage web sign-in.
- The Helix account section reports local request and token totals from the provider. Unknown counts are marked separately. These totals cannot determine the plan balance.

Run `macos/Settings/test.sh` to check account switching, cancellation, profile boundaries, expiry, retry timing and an isolated WebKit page with synthetic usage cards. The test requires a macOS desktop session. It makes no live sign-in or plan requests.
