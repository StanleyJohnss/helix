import Foundation

/// Reports changes to one file, following atomic replacements and renames.
final class HelixFileWatcher: @unchecked Sendable {
    private let path: String
    private let queue = DispatchQueue(label: "org.helix.desktop.watch")
    private var source: DispatchSourceFileSystemObject?
    private var pending: DispatchWorkItem?
    private var stopped = false
    private let changed: @MainActor () -> Void

    init(path: String, changed: @escaping @MainActor () -> Void) {
        self.path = path
        self.changed = changed
        queue.async { self.arm() }
    }

    func stop() {
        queue.async {
            self.stopped = true
            self.pending?.cancel()
            self.source?.cancel()
            self.source = nil
        }
    }

    /// The file, or the nearest folder there is while the file is missing.
    private func nearest() -> (path: String, descriptor: Int32) {
        var target = path
        var descriptor = open(target, O_EVTONLY)
        while descriptor < 0, target != "/" {
            target = (target as NSString).deletingLastPathComponent
            descriptor = open(target, O_EVTONLY)
        }
        return (target, descriptor)
    }

    /// Whether something closer to the file has appeared, or the target has gone.
    private func moved(from target: String) -> Bool {
        let now = nearest()
        if now.descriptor >= 0 { close(now.descriptor) }
        return now.path != target
    }

    /// `missing`: the file was last seen missing, so finding it is itself a change.
    private func arm(missing: Bool = false) {
        guard !stopped else { return }
        source?.cancel()
        source = nil
        let (target, descriptor) = nearest()
        guard descriptor >= 0 else { return }
        let folder = target != path
        if missing && !folder {
            close(descriptor)
            schedule(rearm: true)
            return
        }
        let next = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: descriptor, eventMask: [.write, .extend, .delete, .rename, .attrib, .revoke], queue: queue)
        next.setEventHandler { [weak self, weak next] in
            guard let self, let next else { return }
            let replaced = !next.data.intersection([.delete, .rename, .revoke]).isEmpty
            if folder && !FileManager.default.fileExists(atPath: self.path) {
                if replaced || self.moved(from: target) { self.arm(missing: true) }
                return
            }
            self.schedule(rearm: folder || replaced)
        }
        next.setCancelHandler { close(descriptor) }
        source = next
        next.resume()
        // A folder on the way, or the file, may have appeared before the watch began.
        if folder && moved(from: target) {
            arm(missing: true)
        }
    }

    private func schedule(rearm: Bool) {
        pending?.cancel()
        // An editor may delete and recreate the file; look again after it settles.
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.stopped else { return }
            if rearm || !FileManager.default.fileExists(atPath: self.path) { self.arm() }
            let changed = self.changed
            Task { @MainActor in changed() }
        }
        pending = work
        // A replaced file needs rearming even if a later plain event cancels this.
        if rearm { source?.cancel(); source = nil }
        queue.asyncAfter(deadline: .now() + 0.25, execute: work)
    }

    deinit { source?.cancel() }
}
