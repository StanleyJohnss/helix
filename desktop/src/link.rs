//! One request per connection to the running service, as in Transport.swift.
//! Both sides check the peer's user and the path of its executable.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    io::{ErrorKind, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const REQUEST: usize = 16 * 1024 * 1024;
const REPLY: u64 = 64 * 1024 * 1024;

/// The connection closed after the command was sent, so its outcome is unknown.
#[derive(Debug)]
pub struct Lost;

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Lost contact with Helix Service. Check the chat before trying again.")
    }
}
impl std::error::Error for Lost {}

pub struct Link {
    root: PathBuf,
    service: PathBuf,
}

impl Link {
    pub fn new() -> Result<Self> {
        // The kernel reports real paths, so the installed link is resolved first.
        let app = std::env::current_exe()?.canonicalize()?;
        Ok(Self {
            root: root()?,
            service: app.with_file_name("helix-service"),
        })
    }

    pub fn bundle(&self) -> Result<&Path> {
        self.service
            .ancestors()
            .nth(3)
            .filter(|path| path.join("Contents/Info.plist").is_file())
            .context("Run this command from an installed copy of Helix.")
    }

    /// Start the service if it is not running. A command is sent only once.
    pub fn send(&self, cmd: &str, args: Value) -> Result<Value> {
        let end = Instant::now() + Duration::from_secs(10);
        let mut launched = false;
        let socket = loop {
            match UnixStream::connect(self.socket()) {
                Ok(socket) => break socket,
                Err(error)
                    if !matches!(
                        error.kind(),
                        ErrorKind::NotFound | ErrorKind::ConnectionRefused
                    ) =>
                {
                    return Err(error).context("Couldn't reach Helix Service.");
                }
                Err(_) => {}
            }
            ensure!(Instant::now() < end, "Helix Service did not start.");
            if !launched {
                self.launch()?;
                launched = true;
            }
            sleep(Duration::from_millis(100));
        };
        self.exchange(socket, cmd, args)
    }

    fn exchange(&self, mut socket: UnixStream, cmd: &str, args: Value) -> Result<Value> {
        self.verify(&socket)?;
        socket.set_read_timeout(Some(Duration::from_secs(45)))?;
        socket.set_write_timeout(Some(Duration::from_secs(45)))?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut request = serde_json::to_vec(&json!({"cmd":cmd,"args":args,"id":id}))?;
        request.push(b'\n');
        ensure!(request.len() <= REQUEST, "This request is too large.");
        socket.write_all(&request).map_err(|_| Lost)?;
        let mut reply = Vec::new();
        socket
            .take(REPLY)
            .read_to_end(&mut reply)
            .map_err(|_| Lost)?;
        if reply.pop() != Some(b'\n') {
            return Err(Lost.into());
        }
        let mut reply: Value = serde_json::from_slice(&reply).map_err(|_| Lost)?;
        if reply["ok"] != true {
            bail!(
                "{}",
                reply["error"]
                    .as_str()
                    .unwrap_or("The service declined this request.")
            );
        }
        Ok(reply["data"].take())
    }

    fn launch(&self) -> Result<()> {
        ensure!(
            self.service.is_file(),
            "Run this command from an installed copy of Helix."
        );
        // The service starts its own session, so it outlives this terminal.
        Command::new(&self.service)
            .env_remove("HELIX_UPDATE_PENDING")
            .current_dir(std::env::home_dir().unwrap_or_else(|| "/".into()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Couldn't start Helix Service.")?;
        Ok(())
    }

    fn socket(&self) -> PathBuf {
        let path = self.root.join("control.sock");
        if path.as_os_str().len() <= 103 {
            return path;
        }
        let key = format!("{:x}", Sha256::digest(self.root.as_os_str().as_bytes()));
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        format!("/private/tmp/helix-{uid}-{}/control.sock", &key[..16]).into()
    }

    fn verify(&self, socket: &UnixStream) -> Result<()> {
        unsafe extern "C" {
            fn proc_pidpath_audittoken(
                token: *mut [u32; 8],
                buf: *mut libc::c_void,
                size: u32,
            ) -> i32;
        }
        let fd = socket.as_raw_fd();
        let (mut uid, mut gid) = (0, 0);
        let mut token = [0u32; 8];
        let mut len = std::mem::size_of_val(&token) as u32;
        let mut path = [0u8; 4096];
        // SAFETY: every pointer refers to a live local of the stated size.
        // Option 6 is LOCAL_PEERTOKEN from sys/un.h.
        let known = unsafe {
            libc::getpeereid(fd, &mut uid, &mut gid) == 0
                && uid == libc::geteuid()
                && libc::getsockopt(fd, 0, 6, token.as_mut_ptr().cast(), &mut len) == 0
                && len == 32
                && proc_pidpath_audittoken(&mut token, path.as_mut_ptr().cast(), path.len() as u32)
                    > 0
        };
        ensure!(
            known && path.split(|b| *b == 0).next() == Some(self.service.as_os_str().as_bytes()),
            "Couldn't verify Helix Service. Check for another copy of Helix running on this Mac."
        );
        Ok(())
    }
}

fn root() -> Result<PathBuf> {
    #[cfg(feature = "fixture")]
    let root = {
        ensure!(
            std::env::var("HELIX_FIXTURE").as_deref() == Ok("1"),
            "Set HELIX_FIXTURE=1 for this test-only build"
        );
        PathBuf::from(std::env::var_os("HELIX_HOME").context("Set HELIX_HOME")?)
    };
    #[cfg(not(feature = "fixture"))]
    let root = std::env::home_dir()
        .context("No login directory available")?
        .join("Library/Application Support/org.helix.desktop");
    fs::canonicalize(root).context("Open Helix once before using this command.")
}
