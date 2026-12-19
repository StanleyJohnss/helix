import Foundation

private final class Session: NSObject, WakeProtocol {
    let uid: uid_t
    let queue: WakeQueue

    init(uid: uid_t, queue: WakeQueue) {
        self.uid = uid
        self.queue = queue
    }

    private func handle(_ request: WakeRequest, reply: (Data) -> Void) {
        guard NSXPCConnection.current()?.effectiveUserIdentifier == uid else {
            reply(WakeReply.failure("Unexpected wake request owner.").json)
            return
        }
        reply(queue.perform(request, uid: uid).json)
    }

    func inspect(withReply reply: @escaping (Data) -> Void) {
        handle(.inspect, reply: reply)
    }

    func reconcile(_ request: String, at time: Int64, withReply reply: @escaping (Data) -> Void) {
        handle(.reconcile(request, time), reply: reply)
    }

    func cancel(_ retiring: Bool, withReply reply: @escaping (Data) -> Void) {
        handle(.cancel(retiring: retiring), reply: reply)
    }
}

final class WakeServer: NSObject, NSXPCListenerDelegate {
    let queue: WakeQueue

    init(queue: WakeQueue) {
        self.queue = queue
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        let uid = connection.effectiveUserIdentifier
        guard uid != 0, uid < uid_t.max - 1 else { return false }
        connection.exportedInterface = NSXPCInterface(with: WakeProtocol.self)
        connection.exportedObject = Session(uid: uid, queue: queue)
        connection.activate()
        return true
    }
}
