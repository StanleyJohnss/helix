import Foundation
import Security
import IOKit.pwr_mgt
import ServiceManagement

// Compile into a separate, unprivileged process. The tests never use the system queue.
private final class Fixture: PowerQueue {
    var stored: [PowerEvent] = []
    var cancellations: [PowerEvent] = []
    var schedules = 0
    var rejectCancellation = false
    var ignoreScheduling = false

    func events() -> [PowerEvent] { stored }

    func schedule(_ event: PowerEvent) {
        schedules += 1
        if !ignoreScheduling { stored.append(event) }
    }

    func cancel(_ event: PowerEvent) throws {
        if rejectCancellation { throw PowerError("Test cancellation failed.") }
        cancellations.append(event)
        stored.removeAll { $0 == event }
    }
}

@main
private enum PowerTests {
    static let team = "A1B2C3D4E5"
    static let request = "2b496ea1-684d-4c3e-9598-e9362dab4440"
    static let time = Date(timeIntervalSince1970: 500)

    static func main() async throws {
        precondition(geteuid() != 0, "Run the fixtures as a normal login user")
        requireDeveloperID()
        verifyOwnership()
        verifyFailedTransition()
        verifyRemoval()
        verifyUntrustedClient()
        verifyUntrustedClient(localOwner: geteuid() + 1)
        try verifyAnonymousXPC()
        try verifyLocalInstall(URL(fileURLWithPath: CommandLine.arguments[1]))
        try await verifyTestSettings()
        print("Wake queue, cancellation, local installation, ownership, XPC and fixture settings passed.")
    }

    private static func requireDeveloperID() {
        let requirement = HelixIdentity.requirement(team: team, roles: [HelixIdentity.client, HelixIdentity.app])
        var compiled: SecRequirement?
        precondition(SecRequirementCreateWithString(requirement as CFString, [], &compiled) == errSecSuccess)
        precondition(HelixIdentity.team(for: HelixIdentity.daemon) == nil)
    }

    private static func verifyOwnership() {
        let fixture = Fixture()
        let name = HelixIdentity.daemon + "." + team + ".501." + request.uppercased()
        let stale = PowerEvent(time: time.addingTimeInterval(0.25), name: name, type: kIOPMAutoWake)
        let unrelated = [
            PowerEvent(time: time, name: name, type: kIOPMAutoPowerOn),
            PowerEvent(time: time, name: name + ".extra", type: kIOPMAutoWake),
            PowerEvent(time: time, name: "org.example.music", type: kIOPMAutoWake)
        ]
        fixture.stored = unrelated + [stale]
        let queue = WakeQueue(system: fixture, team: team)
        precondition(queue.perform(.reconcile(request, 700), uid: 502, now: time).ok)
        let anotherUser = fixture.stored.last!
        precondition(queue.perform(.reconcile(request, 800), uid: 501, now: time).at == 800)
        precondition(fixture.cancellations == [stale])
        let restored = WakeQueue(system: fixture, team: team)
        precondition(restored.perform(.reconcile(request, 800), uid: 501, now: time).ok)
        precondition(fixture.schedules == 2)
        precondition(restored.perform(.inspect, uid: 501, now: time).at == 800)
        precondition(!restored.perform(.cancel(retiring: true), uid: 501, now: time).ok)
        precondition(restored.perform(.cancel(retiring: false), uid: 501, now: time).ok)
        precondition(fixture.stored == unrelated + [anotherUser])
    }

    private static func verifyFailedTransition() {
        let fixture = Fixture()
        let queue = WakeQueue(system: fixture, team: team)
        precondition(queue.perform(.reconcile(request, 600), uid: 501, now: time).ok)
        precondition(!queue.perform(.reconcile(request, 400), uid: 501, now: time).ok)
        precondition(!queue.perform(.reconcile("invalid", 650), uid: 501, now: time).ok)
        precondition(!queue.perform(.cancel(retiring: true), uid: 0, now: time).ok)
        precondition(fixture.cancellations.isEmpty)
        fixture.rejectCancellation = true
        let reply = queue.perform(.reconcile(request, 700), uid: 501, now: time)
        precondition(!reply.ok && reply.error == "Test cancellation failed.")
        precondition(fixture.schedules == 1 && queue.perform(.inspect, uid: 501, now: time).at == 600)
        fixture.rejectCancellation = false
        fixture.ignoreScheduling = true
        precondition(!queue.perform(.reconcile(request, 700), uid: 501, now: time).ok)
    }

    private static func verifyRemoval() {
        let fixture = Fixture()
        let queue = WakeQueue(system: fixture, team: team)
        precondition(queue.perform(.reconcile(request, 800), uid: 501, now: time).ok)
        precondition(queue.perform(.cancel(retiring: true), uid: 501, now: time).ok)
        precondition(!queue.perform(.reconcile(request, 800), uid: 501, now: time).ok)
        precondition(fixture.stored.isEmpty)
    }

    private static func verifyUntrustedClient(localOwner: uid_t? = nil) {
        let fixture = Fixture()
        let listener = NSXPCListener.anonymous()
        let delegate = WakeServer(queue: WakeQueue(system: fixture, team: team), owner: localOwner)
        let endpoint = localOwner.map { WakeEndpoint.local(LocalWake(owner: $0)) } ?? .developerID(team)
        listener.setConnectionCodeSigningRequirement(endpoint.requirement(roles: [HelixIdentity.client]))
        listener.delegate = delegate
        listener.activate()
        defer { listener.invalidate() }
        let client = NSXPCConnection(listenerEndpoint: listener.endpoint)
        client.remoteObjectInterface = NSXPCInterface(with: WakeProtocol.self)
        client.activate()
        defer { client.invalidate() }
        var rejected = false
        let proxy = client.synchronousRemoteObjectProxyWithErrorHandler { _ in
            rejected = true
        } as! WakeProtocol
        withExtendedLifetime(delegate) {
            proxy.reconcile(request, at: 4_102_444_800) { _ in }
            precondition(rejected && fixture.schedules == 0)
        }
    }

    private static func verifyAnonymousXPC() throws {
        let fixture = Fixture()
        let listener = NSXPCListener.anonymous()
        let delegate = WakeServer(queue: WakeQueue(system: fixture, team: team), owner: geteuid())
        let endpoint = WakeEndpoint.local(LocalWake(owner: geteuid()))
        listener.setConnectionCodeSigningRequirement(endpoint.requirement(roles: [HelixIdentity.client]))
        listener.delegate = delegate
        listener.activate()
        defer { listener.invalidate() }
        let client = NSXPCConnection(listenerEndpoint: listener.endpoint)
        client.remoteObjectInterface = NSXPCInterface(with: WakeProtocol.self)
        client.activate()
        defer { client.invalidate() }
        let proxy = client.synchronousRemoteObjectProxyWithErrorHandler { _ in
            fatalError("Local XPC fixture disconnected")
        } as! WakeProtocol
        try withExtendedLifetime(delegate) {
            let at: Int64 = 4_102_444_800
            var response = Data()
            proxy.reconcile(request, at: at) { response = $0 }
            let reply = try JSONDecoder().decode(WakeReply.self, from: response)
            precondition(reply.ok && reply.at == at)
            precondition(fixture.stored.first?.name.contains(".\(geteuid()).") == true)
            proxy.cancel(false) { response = $0 }
            let cancelled = try JSONDecoder().decode(WakeReply.self, from: response)
            precondition(cancelled.ok && fixture.stored.isEmpty)
        }
    }

    @MainActor private static func verifyLocalInstall(_ app: URL) throws {
        let image = app.appending(path: "Contents/MacOS/helix-waked")
        let library = app.deletingLastPathComponent().appending(path: "Library")
        let job = LocalWake(owner: geteuid(), library: library)
        try FileManager.default.createDirectory(at: job.plist.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        // Exercise the full-sized, signed image through Standard Additions.
        // No administrator request, no daemon execution, no system directory.
        guard let command = WakeAuthorization.command(app: app, enabled: true, installation: job),
              let finalLine = command.lastIndex(of: "\n") else { fatalError("Invalid local app signature") }
        let stage = command[..<finalLine].replacingOccurrences(of: "/private/var/root/", with: #""${TMPDIR:-/private/tmp}"/"#)
        let script = NSAppleScript(source: """
            on authorize(setupCommand)
                return do shell script setupCommand
            end authorize
            """)!
        var error: NSDictionary?
        let result = script.executeAppleEvent(WakeAuthorization.event(stage + "\necho verified"), error: &error)
        precondition(result.stringValue == "verified", "Wake helper staging failed (\(error?[NSAppleScript.errorNumber] ?? 0))")

        let fixture = Fixture()
        let queue = WakeQueue(system: fixture, team: LocalWake.namespace)
        var loaded = false
        var deny = true
        let registration = WakeInstall(job: job, queue: queue) { action in
            let args = job.arguments(for: action)
            if args == ["print", "system/" + job.label] { return loaded ? 0 : 113 }
            if args == ["bootstrap", "system", job.plist.path] {
                if deny { return 5 }
                loaded = true
            } else {
                precondition(args == ["bootout", "system/" + job.label])
                loaded = false
            }
            return 0
        }
        do {
            try registration.install(image: image)
            fatalError("Registration succeeded despite launchd rejection")
        } catch is PowerError {}
        precondition(!FileManager.default.fileExists(atPath: job.daemon.path))
        precondition(!FileManager.default.fileExists(atPath: job.plist.path))
        deny = false
        try registration.install(image: image)
        // Switching to Apple Development leaves the existing ad hoc daemon in place.
        // The new installer must still recognize it for cancellation and removal.
        if CommandLine.arguments.count == 3 {
            let legacy = URL(fileURLWithPath: CommandLine.arguments[2])
            precondition(LocalWake.verifiedCode(image, role: HelixIdentity.daemon)?.developmentTeam != nil)
            try FileManager.default.removeItem(at: job.daemon)
            try FileManager.default.copyItem(at: legacy, to: job.daemon)
        }
        let plist = try PropertyListSerialization.propertyList(from: Data(contentsOf: job.plist), format: nil)
        let args = (plist as? NSDictionary)?["ProgramArguments"] as? [String]
        precondition(loaded && args == [job.daemon.path, "serve", String(job.owner)])
        precondition(queue.perform(.reconcile(request, 4_102_444_800), uid: job.owner).ok)
        fixture.rejectCancellation = true
        do {
            try registration.remove()
            fatalError("Removed the helper after cancellation failed")
        } catch is PowerError {}
        precondition(loaded && fixture.stored.count == 1)
        fixture.rejectCancellation = false
        try registration.remove()
        precondition(!loaded && fixture.stored.isEmpty && !FileManager.default.fileExists(atPath: job.plist.path))
        try FileManager.default.createSymbolicLink(at: job.daemon, withDestinationURL: image)
        do {
            try registration.install(image: image)
            fatalError("Ignored a conflicting helper path")
        } catch is PowerError {}
        precondition(!loaded && FileManager.default.isExecutableFile(atPath: image.path))
    }

    @MainActor private static func verifyTestSettings() async throws {
        // macOS 27 can return notFound for a correctly bundled, unregistered agent.
        let agent = HelixServices.Registration.resolve(.notFound, embedded: true)
        precondition(agent.canEnable && !agent.registered, "The user must be able to request startup without claiming success")
        precondition(!HelixServices.Registration.resolve(.notFound, embedded: false).canEnable)
        precondition(!HelixServices.agentEnabled && !HelixServices.wakeEnabled)
        try await HelixServices.setAgent(false)
        try await HelixServices.setWake(false)
        do {
            try await HelixServices.setWake(true)
            fatalError("Fixture registration succeeded")
        } catch CocoaError.featureUnsupported {}
    }
}
