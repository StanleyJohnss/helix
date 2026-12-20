import Foundation

/// Runs only from the verified, temporary copy approved by macOS. Installation
/// and removal are never XPC operations. All destinations are derived from UID.
struct WakeInstall {
    let job: LocalWake
    let queue: WakeQueue
    let launch: (LocalWake.Action) throws -> Int32

    private var definition: [String: Any] {
        ["Label": job.label, "ProgramArguments": [job.daemon.path, "serve", String(job.owner)],
         "MachServices": [job.label: true], "ProcessType": "Background"]
    }

    private func loaded() throws -> Bool {
        switch try launch(.status) {
        case 0: return true
        case ESRCH, 113: return false // launchd's service-not-found status
        default: throw PowerError("Couldn’t check the local wake helper.")
        }
    }

    private func exists(_ url: URL, directory: Bool = false) throws -> Bool {
        var info = stat()
        let status = lstat(url.path, &info)
        if status != 0 && errno == ENOENT { return false }
        guard status == 0, info.st_uid == geteuid(), info.st_mode & 0o022 == 0,
              info.st_mode & S_IFMT == (directory ? S_IFDIR : S_IFREG), directory || info.st_nlink == 1
        else { throw PowerError("Check the ownership and permissions of the local wake helper.") }
        return true
    }

    private func create(_ file: URL, _ data: Data, mode: mode_t) throws {
        let fd = open(file.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw PowerError("Couldn’t create a local wake helper file.") }
        let output = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        do {
            try output.write(contentsOf: data)
            guard fchmod(fd, mode) == 0 else { throw PowerError("Couldn’t set wake helper permissions.") }
            try output.synchronize()
            try output.close()
        } catch {
            unlink(file.path)
            throw error
        }
    }

    func install(image: URL) throws {
        guard LocalWake.verifiedCode(image, role: HelixIdentity.daemon) != nil else {
            throw PowerError("Couldn’t verify the local wake helper.")
        }
        let directory = job.daemon.deletingLastPathComponent()
        guard try exists(directory.deletingLastPathComponent(), directory: true),
              try exists(job.plist.deletingLastPathComponent(), directory: true)
        else { throw PowerError("Couldn’t find the system LaunchDaemons folder.") }
        if try !exists(directory, directory: true) {
            guard mkdir(directory.path, 0o755) == 0, chmod(directory.path, 0o755) == 0 else {
                throw PowerError("Couldn’t create the system helper folder.")
            }
        }
        guard try !exists(job.plist), try !exists(job.daemon), try !loaded() else {
            throw PowerError("A wake helper already exists. Turn off Wake this Mac before reinstalling.")
        }
        let plist = try PropertyListSerialization.data(fromPropertyList: definition, format: .xml, options: 0)
        try create(job.daemon, Data(contentsOf: image), mode: 0o755)
        do { try create(job.plist, plist, mode: 0o644) }
        catch {
            unlink(job.daemon.path)
            throw error
        }
        do {
            guard try launch(.bootstrap) == 0, try loaded() else {
                throw PowerError("macOS couldn’t start the local wake helper. Check Login Items.")
            }
        } catch {
            // An ambiguous launch must keep its executable until removal.
            if (try? loaded()) == false {
                unlink(job.plist.path)
                unlink(job.daemon.path)
            }
            throw error
        }
    }

    func remove() throws {
        let directory = job.daemon.deletingLastPathComponent()
        guard try exists(directory.deletingLastPathComponent(), directory: true),
              try exists(job.plist.deletingLastPathComponent(), directory: true)
        else { throw PowerError("Couldn’t verify the system LaunchDaemons folder.") }
        let binary = try exists(directory, directory: true) && exists(job.daemon)
        let plist = try exists(job.plist)
        if binary, LocalWake.verifiedCode(job.daemon, role: HelixIdentity.daemon) == nil {
            throw PowerError("Couldn’t verify the installed wake helper. Nothing was removed.")
        }
        if plist {
            let contents = try PropertyListSerialization.propertyList(from: Data(contentsOf: job.plist), format: nil)
            guard let values = contents as? NSDictionary, values.isEqual(to: definition) else {
                throw PowerError("The installed launch settings don’t match Helix. Nothing was removed.")
            }
        }
        // Stop accepting requests before the final queue check. On failure
        // retain both files and bring back a previously running service.
        let active = try loaded()
        if active {
            guard binary, plist, try launch(.bootout) == 0, try !loaded() else {
                throw PowerError("Couldn’t stop the local wake helper. Nothing was removed.")
            }
        }
        let reply = queue.perform(.cancel(retiring: false), uid: job.owner)
        guard reply.ok, reply.status == "clear" else {
            if active { _ = try? launch(.bootstrap) }
            throw PowerError(reply.error ?? "Couldn’t cancel the pending Mac wake.")
        }
        if (plist && unlink(job.plist.path) != 0) || (binary && unlink(job.daemon.path) != 0) {
            throw PowerError("Wake is off, but the helper files couldn’t be removed. Try turning it off again.")
        }
    }
}
