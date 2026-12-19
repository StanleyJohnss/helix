# Background work and Mac wake

The Rust service owns the calendar and decides when to start a run. A power event can only wake a sleeping computer. It cannot unlock the screen, sign a user in, start a powered-off Mac or authorize a task.

## Enable and disable

1. Open Helix and choose **Settings → Background**. **Quit Interface** leaves the current user service running. For a fresh login, turn on **Start at login**. macOS may require approval in Login Items. This registers the bundled LaunchAgent for the current user through [SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice).
2. The optional **Wake this Mac** control requires a Developer ID Application build, notarization and administrator approval. Keep that build in Applications. A local ad hoc build reports **Requires signing**. The app uses **Run when Mac is available** when it cannot confirm a wake request.
3. Choose wake on each relevant scheduled task. Helix requests the nearest one-off wake for this user. The target is one minute before the task or the deadline itself when less than a minute remains. A separate, bounded assertion can prevent idle sleep during preparation. Forced sleep, lid position, FileVault and battery conditions still matter.
4. Before moving, replacing or removing the app, turn off **Wake this Mac** and then **Start at login**. **Stop Helix Service…** performs both steps and stops the current service. These operations leave the SQLite database and project files intact. Turn the services back on after updating the bundle if needed. Re-register changed executables or plists per the SDK's SMAppService guidance.
5. If cancellation fails, keep the installed copy until the problem is resolved. If approval was revoked in Login Items while a request remained, approve the helper there and try turning wake off again. Another signed-in user's pending Helix wake blocks removal of the shared daemon. That user must clear their requests first.

## Boundary

- `org.helix.desktop.service.plist` runs the per-user Rust service in an Aqua login session and relaunches it on failure. An explicit clean stop does not create a crash loop.
- `power.rs` starts an unprivileged event observer. It emits wake, clock and zone changes. Only this process can hold a short idle-sleep assertion. It releases it on request or EOF and asks IOKit to time it out independently within 120 seconds.
- `helix-wake` verifies the signing identity of its parent service for privileged requests. Both ends of [XPC](https://developer.apple.com/documentation/foundation/nsxpclistener/setconnectioncodesigningrequirement(_:)) check [Developer ID requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) against their own team and specific signing IDs. The UI can ask the daemon to clear pending requests before removal. Fixture builds disable service management.
- `helix-waked` is the only LaunchDaemon. It accepts a status query, one UUID and timestamp, or a cancellation. The owner UID comes from the connection. It receives no account, path, task text, shell command or credentials. The daemon [stores one-off wake events](https://developer.apple.com/documentation/iokit/1557076-iopmschedulepowerevent) in the system queue. Each app name encodes the team, user ID and request UUID. The daemon [reads the queue](https://developer.apple.com/documentation/iokit/1557109-iopmcopyscheduledpowerevents) again before reporting success and [cancels the exact date, app name and type](https://developer.apple.com/documentation/iokit/1557116-iopmcancelscheduledpowerevent) only for the requesting user. It never resets global power settings. While unregistering, a two-minute guard rejects racing replacement requests even if unregister fails.

## Verification

Run `macos/System/test.sh` for isolated anonymous XPC, signature rejection, ownership across restarts, failed cancellation, replacement and service removal. Run `cargo test -p helix --features fixture power::tests` for the service adapter. The main app build invokes `macos/System/build.sh` and verifies the embedded signatures. These checks do not register services, require administrator rights or create system wake events.

The signed, notarized installation and physical wake path require separate owner-approved checks. Use an isolated task and record the requested time, queue confirmation, actual wake, actual run time and lateness. Repeat on power and battery with the lid open and closed where possible. Check login recovery, permission revocation and cancellation with an unrelated power event present. Keep device results separate from local fixture results.
