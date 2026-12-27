import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

/// The service owns the listener and the device sessions. A settings read
/// never opens a port, issues a pairing link or starts a stopped service.
@MainActor
final class MobileRemote: ObservableObject {
    enum Network: String, Decodable, CaseIterable {
        case tailscale, lan, loopback

        var title: String {
            switch self {
            case .tailscale: "Tailscale"
            case .lan: "Local Network"
            case .loopback: "Localhost only"
            }
        }

        var detail: String {
            switch self {
            case .tailscale: "Connect both devices to the same Tailscale network."
            case .lan: "Use trusted Wi-Fi. Verify this Mac’s certificate on your phone before pairing."
            case .loopback: "Only a browser on this Mac can connect."
            }
        }
    }

    struct Status: Decodable, Equatable {
        struct Device: Decodable, Equatable {
            let name: String
            let created, expires: TimeInterval
        }
        struct Address: Decodable, Equatable {
            let bindMode: Network
            let address, interface: String
        }

        let enabled: Bool
        let bindMode: Network
        let address: String
        let port: Int
        let addresses: [Address]
        let url, fingerprint, error, pairId: String?
        let pairExpires: TimeInterval?
        let devices: [Device]

        var settings: Settings { Settings(network: bindMode, address: address, port: String(port)) }
    }

    struct Settings: Equatable {
        var network: Network = .tailscale
        var address = ""
        var port = "7742"

        var number: UInt16? {
            guard let value = UInt16(port), value > 0 else { return nil }
            return value
        }
    }

    /// The pairing link is shown only in response to an explicit request.
    /// Status replies carry a public ID so a used code can disappear at once.
    struct Invitation {
        let id: String
        let expires: Date
        private let link: String
        let image: CGImage?

        init(id: String, expires: TimeInterval, link: String) {
            self.id = id
            self.expires = Date(timeIntervalSince1970: expires)
            self.link = link
            let filter = CIFilter.qrCodeGenerator()
            filter.message = Data(link.utf8)
            filter.correctionLevel = "M"
            image = filter.outputImage.flatMap { code in
                let context = CIContext(options: [.useSoftwareRenderer: true])
                let scaled = code.samplingNearest().transformed(by: .init(scaleX: 6, y: 6))
                return context.createCGImage(scaled, from: scaled.extent, format: .RGBA8,
                                             colorSpace: CGColorSpace(name: CGColorSpace.sRGB))
            }
        }

        func copyLink() {
            let item = NSPasteboardItem()
            item.setString(link, forType: .string)
            item.setData(Data(), forType: .init("org.nspasteboard.ConcealedType"))
            item.setData(Data(), forType: .init("org.nspasteboard.TransientType"))
            NSPasteboard.general.clearContents()
            NSPasteboard.general.writeObjects([item])
        }
    }

    @Published private(set) var status: Status?
    @Published private(set) var invitation: Invitation?
    @Published private(set) var busy = false
    @Published private(set) var warning: String?
    @Published var draft = Settings()
    private let transport: Transport
    private var revision = 0

    init(_ transport: Transport) {
        self.transport = transport
    }

    private func accept(_ reply: Any, saved: Bool = false) throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let latest = try decoder.decode(Status.self, from: JSONSerialization.data(withJSONObject: reply))
        if saved || status == nil || draft == status?.settings { draft = latest.settings }
        if latest != status { status = latest }
        if let id = latest.pairId, let expires = latest.pairExpires,
           let link = (reply as? [String: Any])?["pair_url"] as? String {
            invitation = Invitation(id: id, expires: expires, link: link)
        } else if let code = invitation, code.id != latest.pairId || code.expires.timeIntervalSinceNow <= 0 {
            invitation = nil
        }
    }

    func refresh() async {
        guard !busy else { return }
        revision += 1
        let current = revision
        do {
            let reply = try await transport.remoteStatus()
            guard current == revision, !Task.isCancelled else { return }
            try accept(reply)
            warning = nil
        } catch {
            guard current == revision, !Task.isCancelled else { return }
            invitation = nil
            warning = error.localizedDescription
        }
    }

    func configure(_ enabled: Bool) {
        if !enabled {
            // Disconnection works even with an invalid port in the editor or
            // an interface that has since disappeared.
            perform("remote.set", ["enabled": false])
        } else if let port = draft.number {
            perform("remote.set", ["enabled": true, "port": Int(port), "bind_mode": draft.network.rawValue,
                                   "address": draft.address])
        }
    }

    func pair() { perform("remote.pair") }
    func revoke() { perform("remote.revoke") }

    private func perform(_ command: String, _ arguments: [String: Any] = [:]) {
        guard !busy, status != nil else { return }
        revision += 1
        busy = true
        warning = nil
        invitation = nil
        Task {
            defer { busy = false }
            do {
                let enabling = arguments["enabled"] as? Bool == true
                try accept(await transport.send(command, arguments), saved: enabling)
                if enabling, status?.enabled == true, status?.url != nil {
                    try accept(await transport.send("remote.pair"))
                }
            } catch {
                warning = error.localizedDescription
                // A lost reply does not mean a configuration change failed.
                if let latest = try? await transport.remoteStatus() { try? accept(latest) }
            }
        }
    }

    /// Only a displayed, unexpired invitation needs to notice a scan.
    func watchInvitation() async {
        guard let id = invitation?.id else { return }
        while let code = invitation, code.id == id, !Task.isCancelled {
            let remaining = code.expires.timeIntervalSinceNow
            if remaining <= 0 { invitation = nil; return }
            do { try await Task.sleep(for: .seconds(min(remaining, 2))) }
            catch { return }
            guard invitation?.id == id else { return }
            await refresh()
        }
    }
}

@MainActor
struct RemotePanel: View {
    @StateObject private var remote: MobileRemote
    @Environment(\.helixType) private var type
    private let check: Int
    @State private var copied: String?

    init(transport: Transport, check: Int) {
        _remote = StateObject(wrappedValue: MobileRemote(transport))
        self.check = check
    }

    var body: some View {
        SettingsGroup("Mobile Remote") {
            if let status = remote.status {
                SettingsRow("Allow remote access") {
                    HStack {
                        if remote.busy {
                            ProgressView().controlSize(.small).helixStatus("settings.remote.progress", "Updating Mobile Remote")
                        }
                        Toggle("Allow remote access", isOn: Binding(get: { status.enabled }, set: remote.configure))
                            .labelsHidden().toggleStyle(.switch).tint(Color.helixSwitch)
                            .accessibilityIdentifier("helix.settings.remote.enabled")
                            .accessibilityLabel("Allow remote access")
                            .accessibilityHint("Paired devices can read chats and run tasks on this Mac.")
                            .disabled(!status.enabled && remote.draft.number == nil)
                    }
                }
                Text("Paired devices can read chats, answer questions and start tasks with your Mac account’s access to files and apps.")
                    .font(.callout).foregroundStyle(Color.helixMuted).fixedSize(horizontal: false, vertical: true)
                connection(status)
                if let error = status.error { SettingsWarning(message: error) }
                if status.enabled {
                    Divider()
                    if let url = status.url { pairing(status, url: url) }
                    devices(status)
                }
            } else if remote.warning == nil {
                ProgressView("Checking Mobile Remote…").controlSize(.small)
                    .accessibilityIdentifier("helix.settings.remote.checking")
            }
            if let warning = remote.warning {
                SettingsWarning(message: warning)
                Button("Check Again") { Task { await remote.refresh() } }
            }
        }
        .task(id: check) { await remote.refresh() }
        .task(id: remote.invitation?.id) { await remote.watchInvitation() }
        .disabled(remote.busy)
    }

    @ViewBuilder private func connection(_ status: MobileRemote.Status) -> some View {
        let selected = remote.draft.network
        let addresses = status.addresses.filter { $0.bindMode == selected }
        HStack(alignment: .firstTextBaseline, spacing: 16) {
            Picker("Network", selection: Binding(get: { selected }, set: { network in
                remote.draft.network = network
                remote.draft.address = ""
            })) {
                ForEach(MobileRemote.Network.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            HStack(spacing: 6) {
                Text("Port")
                TextField("Port", text: $remote.draft.port).frame(width: 62)
                    .accessibilityIdentifier("helix.settings.remote.port")
                    .accessibilityLabel("Port")
                    .accessibilityHint("Enter a number from 1 to 65535.")
            }
        }
        if selected != .loopback && (!addresses.isEmpty || !remote.draft.address.isEmpty) {
            Picker("Address", selection: $remote.draft.address) {
                Text("Automatic").tag("")
                if !remote.draft.address.isEmpty && !addresses.contains(where: { $0.address == remote.draft.address }) {
                    Text(verbatim: remote.draft.address + " · Unavailable").tag(remote.draft.address)
                }
                ForEach(addresses, id: \.address) { row in
                    Text(verbatim: row.address + " · " + row.interface).tag(row.address)
                }
            }
        }
        Text(selected.detail).font(.callout).foregroundStyle(Color.helixMuted)
            .fixedSize(horizontal: false, vertical: true)
        if remote.draft.number == nil {
            SettingsWarning(message: "Enter a port from 1 to 65535.")
        }
        if status.enabled && (remote.draft != status.settings || status.url == nil) {
            SettingsRow("Update connection", detail: "Changing the network, address or port disconnects all devices.") {
                Button("Apply Changes") { remote.configure(true) }.disabled(remote.draft.number == nil)
                    .accessibilityIdentifier("helix.settings.remote.apply")
                    .accessibilityHint("Changing the network, address or port disconnects all devices.")
            }
        }
    }

    @ViewBuilder private func pairing(_ status: MobileRemote.Status, url: String) -> some View {
        Text(verbatim: url).font(type.code(13)).textSelection(.enabled)
        if let fingerprint = status.fingerprint {
            Text("Match this SHA-256 fingerprint with the certificate on your phone. If you can’t check it, use Tailscale.")
                .font(.callout).foregroundStyle(Color.helixMuted).fixedSize(horizontal: false, vertical: true)
            Text(verbatim: fingerprint).font(type.code(12)).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        if let code = remote.invitation {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { qrCode(code); instructions(code, network: status.bindMode) }
                VStack(alignment: .leading, spacing: 10) { qrCode(code); instructions(code, network: status.bindMode) }
            }
        } else {
            Button(status.pairId == nil ? "Pair Device" : "Get New Code") { remote.pair() }
                .accessibilityIdentifier("helix.settings.remote.pair")
        }
    }

    @ViewBuilder private func qrCode(_ code: MobileRemote.Invitation) -> some View {
        if let image = code.image {
            Image(decorative: image, scale: 2)
                .interpolation(.none)
                .padding(12).background(Color(nsColor: HelixTone.srgb(0xffffff)))
                .privacySensitive()
        }
    }

    private func instructions(_ code: MobileRemote.Invitation, network: MobileRemote.Network) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(network == .loopback || code.image == nil ? "Open the one-time link in your browser." :
                    "Scan the code with your phone to pair.")
                .fontWeight(.medium)
            Text("Use once by \(code.expires.formatted(date: .omitted, time: .standard)). Keep this link private.")
                .font(.callout).foregroundStyle(Color.helixMuted)
            Button(copied == code.id ? "Copied" : "Copy One-Time Link") { code.copyLink(); copied = code.id }
                .accessibilityIdentifier("helix.settings.remote.copy")
                .accessibilityHint("Copies the private pairing link to the clipboard.")
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func devices(_ status: MobileRemote.Status) -> some View {
        if !status.devices.isEmpty || status.pairId != nil {
            Divider()
            SettingsRow(status.devices.isEmpty ? "Pairing in progress" : "Paired devices") {
                Button("Revoke All Devices", role: .destructive) { remote.revoke() }
            }
            ForEach(Array(status.devices.enumerated()), id: \.offset) { _, device in
                Label {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: device.name).fixedSize(horizontal: false, vertical: true)
                        let created = Date(timeIntervalSince1970: device.created)
                        let expires = Date(timeIntervalSince1970: device.expires)
                        Text("Paired \(created.formatted()) · Expires \(expires.formatted())")
                            .font(.callout).foregroundStyle(Color.helixMuted)
                    }
                } icon: {
                    Image(systemName: "iphone").foregroundStyle(Color.helixMuted).accessibilityHidden(true)
                }
            }
        }
    }
}
