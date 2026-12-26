//! Select exactly one active interface. No wildcard or fallback from the
//! tailnet to a private LAN. Local networks get their own TLS identity.
use super::*;
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose};
use std::{
    ffi::CStr,
    net::Ipv4Addr,
    sync::Weak,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::CryptoProvider, pki_types::PrivatePkcs8KeyDer},
};

// Use the same provider as the rest of the locked HTTP stack. This provider
// does not support post-quantum key exchange.
fn tls_provider() -> Arc<CryptoProvider> {
    #[expect(
        deprecated,
        reason = "rustls 0.23 deprecates the configured ring provider"
    )]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

#[derive(Serialize)]
pub(super) struct Interface {
    bind_mode: Mode,
    pub address: Ipv4Addr,
    interface: String,
}

fn tailnet(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [100, 64..=127, _, _])
}

fn mode(name: &str, address: Ipv4Addr, tunnel: bool) -> Option<Mode> {
    if address == Ipv4Addr::LOCALHOST {
        Some(Mode::Loopback)
    } else if tailnet(address)
        && (tunnel || name.starts_with("utun") || name.starts_with("tailscale"))
    {
        Some(Mode::Tailscale)
    } else if address.is_private() && !tunnel && !name.starts_with("utun") {
        Some(Mode::Lan)
    } else {
        None
    }
}

pub(super) fn interfaces() -> Result<Vec<Interface>> {
    let mut result = Vec::new();
    let mut tailscale = std::collections::HashSet::new();
    let mut list = std::ptr::null_mut();
    // getifaddrs supplies a linked list whose names and sockaddr pointers
    // live until freeifaddrs. Copy only the IPv4 rows, including the names.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return Err(std::io::Error::last_os_error()).context("Could not list networks.");
        }
        let mut next = list;
        while let Some(row) = next.as_ref() {
            next = row.ifa_next;
            if row.ifa_flags & libc::IFF_UP as u32 == 0
                || row.ifa_name.is_null()
                || row.ifa_addr.is_null()
            {
                continue;
            }
            let name = CStr::from_ptr(row.ifa_name).to_string_lossy().into_owned();
            match i32::from((*row.ifa_addr).sa_family) {
                libc::AF_INET6 => {
                    // Other VPNs also use the carrier-grade NAT range. A
                    // Tailscale interface has this node prefix as well.
                    let addr = (*row.ifa_addr.cast::<libc::sockaddr_in6>())
                        .sin6_addr
                        .s6_addr;
                    if addr.starts_with(&[0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0]) {
                        tailscale.insert(name);
                    }
                    continue;
                }
                libc::AF_INET => {}
                _ => continue,
            }
            let address = Ipv4Addr::from(
                (*row.ifa_addr.cast::<libc::sockaddr_in>())
                    .sin_addr
                    .s_addr
                    .to_ne_bytes(),
            );
            if let Some(bind_mode) = mode(
                &name,
                address,
                row.ifa_flags & libc::IFF_POINTOPOINT as u32 != 0,
            ) {
                result.push(Interface {
                    bind_mode,
                    address,
                    interface: name,
                });
            }
        }
        libc::freeifaddrs(list);
    }
    result.retain(|i| i.bind_mode != Mode::Tailscale || tailscale.contains(&i.interface));
    result.sort_by_key(|i| (!i.interface.starts_with("en"), i.address));
    Ok(result)
}

pub(super) fn resolve(settings: &Settings) -> Result<Interface> {
    let mut matches = interfaces()?.into_iter().filter(|i| {
        i.bind_mode == settings.bind_mode
            && (settings.address.is_empty() || settings.address == i.address.to_string())
    });
    let selected = matches.next().context(match settings.bind_mode {
        Mode::Tailscale => "Connect Tailscale or choose another network.",
        Mode::Lan => "Connect to a private local network or choose another address.",
        Mode::Loopback => "Choose the local address 127.0.0.1.",
    })?;
    ensure!(
        settings.bind_mode != Mode::Tailscale || matches.next().is_none(),
        "More than one tunnel is active. Choose the Tailscale address."
    );
    Ok(selected)
}

#[derive(Deserialize, Serialize)]
struct Identity {
    address: Ipv4Addr,
    certificate: Vec<u8>,
    key: Vec<u8>,
    expires: i64,
}

impl Identity {
    fn load(root: &Path, address: Ipv4Addr) -> Result<Self> {
        let path = root.join("remote-identity.json");
        match fs::read(&path) {
            Ok(bytes) => {
                let identity: Self = serde_json::from_slice(&bytes)
                    .context("Could not load the local Mobile Remote certificate.")?;
                if identity.address == address && identity.expires > now() + 24 * 60 * 60 {
                    return Ok(identity);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Could not read the local Mobile Remote certificate."),
        }
        let mut params = CertificateParams::new(vec![address.to_string()])?;
        params
            .distinguished_name
            .push(DnType::CommonName, "Helix Mobile Remote");
        params
            .extended_key_usages
            .push(ExtendedKeyUsagePurpose::ServerAuth);
        params.key_usages.push(KeyUsagePurpose::DigitalSignature);
        let start = SystemTime::now();
        let end = start + Duration::from_secs(365 * 24 * 60 * 60);
        params.not_before = (start - Duration::from_secs(3600)).into();
        params.not_after = end.into();
        let key = KeyPair::generate()?;
        let identity = Self {
            address,
            certificate: params.self_signed(&key)?.der().to_vec(),
            key: key.serialize_der(),
            expires: end.duration_since(UNIX_EPOCH)?.as_secs() as i64,
        };
        save_private(&path, &identity)?;
        Ok(identity)
    }

    fn fingerprint(&self) -> String {
        Sha256::digest(&self.certificate)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    fn acceptor(self) -> Result<TlsAcceptor> {
        let config = ServerConfig::builder_with_provider(tls_provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![self.certificate.into()],
                PrivatePkcs8KeyDer::from(self.key).into(),
            )?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

pub(super) struct Server {
    listener: TcpListener,
    pub origin: String,
    address: Ipv4Addr,
    pub port: u16,
    mode: Mode,
    tls: Option<TlsAcceptor>,
    fingerprint: Option<String>,
}

pub(super) fn bind(app: &App, endpoint: Interface, port: u16) -> Result<Server> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    let Interface {
        address,
        bind_mode,
        interface,
    } = endpoint;
    // Binding to a tunnel address alone is insufficient on a multi-homed
    // Mac. Also require incoming packets to arrive on that interface.
    #[cfg(target_os = "macos")]
    if bind_mode == Mode::Tailscale {
        use std::{ffi::CString, os::fd::AsRawFd};
        let name = CString::new(interface)?;
        // The index is a value, copied by setsockopt before it returns.
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        ensure!(index != 0, "Reconnect Tailscale and try again.");
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::IPPROTO_IP,
                libc::IP_BOUND_IF,
                (&index as *const u32).cast(),
                std::mem::size_of_val(&index) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error())
                .context("Could not bind the Tailscale interface.");
        }
    }
    socket
        .bind((address, port).into())
        .context("Could not open Mobile Remote. Choose an available address and port.")?;
    let listener = socket.listen(64)?;
    let port = listener.local_addr()?.port();
    let (scheme, tls, fingerprint) = if bind_mode == Mode::Lan {
        let identity = Identity::load(&app.root, address)?;
        let fingerprint = identity.fingerprint();
        ("https", Some(identity.acceptor()?), Some(fingerprint))
    } else {
        ("http", None, None)
    };
    let origin = url::Url::parse(&format!("{scheme}://{address}:{port}"))?
        .origin()
        .ascii_serialization();
    Ok(Server {
        listener,
        origin,
        address,
        port,
        mode: bind_mode,
        tls,
        fingerprint,
    })
}

pub(super) struct Running {
    pub origin: String,
    pub address: Ipv4Addr,
    pub port: u16,
    pub fingerprint: Option<String>,
    disconnect: mpsc::Sender<oneshot::Sender<()>>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl Running {
    pub async fn disconnect(&self) {
        // Wait for the owner of the accepted sockets to close streams,
        // idle keep-alives and incomplete POSTs before acknowledging revoke.
        let (ack, closed) = oneshot::channel();
        if self.disconnect.send(ack).await.is_ok() {
            let _ = closed.await;
        }
    }

    pub async fn close(mut self) {
        self.stop.cancel();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Server {
    pub fn start(self, app: &App) -> Running {
        let stop = app.shutdown.child_token();
        let (disconnect, requests) = mpsc::channel(1);
        Running {
            address: self.address,
            port: self.port,
            origin: self.origin.clone(),
            fingerprint: self.fingerprint.clone(),
            task: tokio::spawn(self.serve(Arc::downgrade(app), stop.clone(), requests)),
            disconnect,
            stop,
        }
    }

    async fn serve(
        self,
        app: Weak<Service>,
        stop: CancellationToken,
        mut requests: mpsc::Receiver<oneshot::Sender<()>>,
    ) {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                request = requests.recv() => {
                    let Some(ack) = request else {break};
                    clients.shutdown().await;
                    let _ = ack.send(());
                }
                _ = clients.join_next(), if !clients.is_empty() => continue,
                next = self.listener.accept() => {
                    let Ok((stream, peer)) = next else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    if clients.len() >= 64 || !match peer.ip() {
                        std::net::IpAddr::V4(ip) => match self.mode {
                            Mode::Loopback => ip.is_loopback(),
                            Mode::Lan => ip.is_private(),
                            Mode::Tailscale => tailnet(ip),
                        },
                        _ => false,
                    } {
                        continue;
                    }
                    clients.spawn(connection(app.clone(), stream, self.origin.clone(), self.tls.clone()));
                }
            }
        }
        drop(self.listener);
        clients.shutdown().await;
    }
}

async fn connection(
    app: Weak<Service>,
    stream: TcpStream,
    origin: String,
    tls: Option<TlsAcceptor>,
) {
    let _ = stream.set_nodelay(true);
    if let Some(tls) = tls {
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(10), tls.accept(stream)).await
        {
            web::serve(app, stream, origin).await;
        }
    } else {
        web::serve(app, stream, origin).await;
    }
}

#[cfg(test)]
#[tokio::test]
async fn lan_identity_is_private_stable_and_valid_for_the_selected_ip() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::{
        TlsConnector,
        rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
    };

    let root = tempfile::tempdir()?;
    let ip = Ipv4Addr::LOCALHOST;
    let local = Identity::load(root.path(), ip)?;
    let same = Identity::load(root.path(), ip)?;
    assert_eq!(local.fingerprint(), same.fingerprint());
    assert_eq!(
        fs::metadata(root.path().join("remote-identity.json"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    let mut roots = RootCertStore::empty();
    roots.add(same.certificate.into())?;
    let client = ClientConfig::builder_with_provider(tls_provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connect = TlsConnector::from(Arc::new(client));
    let server = local.acceptor()?;
    let (a, b) = tokio::io::duplex(16384);
    let (mut browser, mut remote) = tokio::try_join!(
        connect.connect(ServerName::IpAddress(ip.into()), a),
        server.accept(b)
    )?;
    browser.write_all(b"hello").await?;
    browser.flush().await?;
    let mut data = [0; 5];
    remote.read_exact(&mut data).await?;
    assert_eq!(&data, b"hello");
    Ok(())
}
