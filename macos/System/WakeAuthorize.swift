import Foundation
import Carbon

/// Only embedded in the personal build's wake client. The service and app never
/// run elevated. The OS prompt receives no chat input or project paths.
@MainActor
enum WakeAuthorization {
    static func command(app: URL, enabled: Bool, installation: LocalWake) -> String? {
        let daemon = app.appending(path: "Contents/MacOS/helix-waked")
        guard let bundle = Bundle(url: app),
              bundle.object(forInfoDictionaryKey: "HelixLocalWake") as? Bool == true,
              bundle.object(forInfoDictionaryKey: "HelixFixture") == nil,
              let helper = LocalWake.verifiedCode(daemon, role: HelixIdentity.daemon),
              let appSignature = LocalWake.verifiedCode(app, role: HelixIdentity.app),
              appSignature.developmentTeam == helper.developmentTeam,
              let binary = try? Data(contentsOf: daemon)
        else { return nil }

        // Send a copy of exactly this signed image. The privileged side never
        // opens a user-writable path, even if the app moves during approval.
        let cdhash = helper.hash.map { String(format: "%02x", $0) }.joined()
        return """
        set -eu
        umask 077
        dir=$(/usr/bin/mktemp -d /private/var/root/helix-wake.XXXXXXXX)
        trap '/bin/rm -f "$dir/helix-waked"; /bin/rmdir "$dir"' EXIT
        /usr/bin/base64 -D > "$dir/helix-waked" <<'HELIX'
        \(binary.base64EncodedString())
        HELIX
        /bin/chmod 700 "$dir/helix-waked"
        /usr/bin/codesign --verify --strict -R '=identifier "\(HelixIdentity.daemon)" and cdhash H"\(cdhash)"' "$dir/helix-waked"
        "$dir/helix-waked" \(enabled ? "install" : "remove") \(installation.owner)
        """
    }

    static func change(enabled: Bool, installation: LocalWake) -> WakeReply {
        guard let client = Bundle.main.executableURL,
              let setup = command(app: client.deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent(), enabled: enabled, installation: installation)
        else { return .failure("Couldn’t verify this copy of Helix. Rebuild the app and try again.") }
        let prompt = "Helix needs permission to \(enabled ? "install" : "remove") its local wake helper."
        guard let script = NSAppleScript(source: """
            on authorize(setupCommand)
                return do shell script setupCommand with prompt "\(prompt)" with administrator privileges
            end authorize
            """)
        else { return .failure("Couldn’t start the administrator request.") }
        var error: NSDictionary?
        let result = script.executeAppleEvent(event(setup), error: &error)
        if error?[NSAppleScript.errorNumber] as? Int == -128 {
            return .failure("Administrator approval was cancelled.")
        }
        guard error == nil, let text = result.stringValue,
              let reply = try? JSONDecoder().decode(WakeReply.self, from: Data(text.utf8))
        else { return .failure("macOS couldn’t change the local wake helper. Check Login Items and try again.") }
        return reply
    }

    static func event(_ setup: String) -> NSAppleEventDescriptor {
        let event = NSAppleEventDescriptor(
            eventClass: AEEventClass(kASAppleScriptSuite), eventID: AEEventID(kASSubroutineEvent),
            targetDescriptor: nil, returnID: AEReturnID(kAutoGenerateReturnID), transactionID: AETransactionID(kAnyTransactionID)
        )
        event.setParam(NSAppleEventDescriptor(string: "authorize"), forKeyword: AEKeyword(keyASSubroutineName))
        let arguments = NSAppleEventDescriptor.list()
        arguments.insert(NSAppleEventDescriptor(string: setup), at: 1)
        event.setParam(arguments, forKeyword: AEKeyword(keyDirectObject))
        return event
    }
}
