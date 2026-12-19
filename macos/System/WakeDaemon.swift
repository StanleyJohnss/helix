import Foundation

@main
private enum WakeDaemon {
    static func main() {
        guard geteuid() == 0, CommandLine.arguments.count == 1,
              let team = HelixIdentity.team(for: HelixIdentity.daemon)
        else { exit(EX_NOPERM) }
        let delegate = WakeServer(queue: WakeQueue(system: SystemPowerQueue(), team: team))
        let listener = NSXPCListener(machServiceName: HelixIdentity.daemon)
        listener.setConnectionCodeSigningRequirement(
            HelixIdentity.requirement(team: team, roles: [HelixIdentity.app, HelixIdentity.client])
        )
        listener.delegate = delegate
        listener.activate()
        withExtendedLifetime((listener, delegate)) { dispatchMain() }
    }
}
