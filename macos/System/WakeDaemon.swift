import Foundation

@main
private enum WakeDaemon {
    static func main() {
        guard geteuid() == 0 else { exit(EX_NOPERM) }
        #if HELIX_LOCAL_WAKE
        let args = CommandLine.arguments
        guard args.count == 3, let uid = uid_t(args[2]), uid > 0, uid < uid_t.max - 1,
              getpwuid(uid) != nil, let image = Bundle.main.executableURL else { exit(EX_USAGE) }
        let job = LocalWake(owner: uid)
        let queue = WakeQueue(system: SystemPowerQueue(), team: LocalWake.namespace)
        if args[1] == "install" || args[1] == "remove" {
            let setup = WakeInstall(job: job, queue: queue, launch: job.launchctl)
            let result: WakeReply
            do {
                if args[1] == "install" { try setup.install(image: image) }
                else { try setup.remove() }
                result = .clear
            } catch {
                result = .failure(error.localizedDescription)
            }
            FileHandle.standardOutput.write(result.json)
            return
        }
        guard args[1] == "serve", image.path == job.daemon.path else { exit(EX_USAGE) }
        let endpoint = WakeEndpoint.local(job)
        let delegate = WakeServer(queue: queue, owner: uid)
        let clients = [HelixIdentity.client]
        #else
        guard CommandLine.arguments.count == 1,
              let team = HelixIdentity.team(for: HelixIdentity.daemon)
        else { exit(EX_NOPERM) }
        let endpoint = WakeEndpoint.developerID(team)
        let delegate = WakeServer(queue: WakeQueue(system: SystemPowerQueue(), team: team))
        let clients = [HelixIdentity.app, HelixIdentity.client]
        #endif
        let listener = NSXPCListener(machServiceName: endpoint.name)
        listener.setConnectionCodeSigningRequirement(endpoint.requirement(roles: clients))
        listener.delegate = delegate
        listener.activate()
        withExtendedLifetime((listener, delegate)) { dispatchMain() }
    }
}
