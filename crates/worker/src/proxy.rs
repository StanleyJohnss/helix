//! The only way out for a dependency download: a CONNECT proxy that knows the
//! two crates.io hosts. The download's sandbox can open no other connection,
//! so a manifest that slips past the source checks still has nowhere to go.

use anyhow::{Context, Result};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

const HOSTS: &[&str] = &["index.crates.io:443", "static.crates.io:443"];
const MAX_HEADER: usize = 8 * 1024;
const MAX_CONNECTIONS: usize = 64;

/// Stops with its connections when dropped.
pub(crate) struct Proxy {
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Proxy {
    pub async fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let task = tokio::spawn(async move {
            // Dropping the set when the task is aborted closes every tunnel.
            let mut tunnels = JoinSet::new();
            loop {
                while tunnels.try_join_next().is_some() {}
                if tunnels.len() >= MAX_CONNECTIONS {
                    tunnels.join_next().await;
                }
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tunnels.spawn(async move {
                            let _ = serve(stream).await;
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        });
        Ok(Self { port, task })
    }
}

/// The requested host when it is one of ours.
fn target(header: &[u8]) -> Option<&'static str> {
    let line = std::str::from_utf8(header).ok()?.lines().next()?;
    let mut parts = line.split(' ');
    let (method, host) = (parts.next()?, parts.next()?);
    (method == "CONNECT" && parts.next()?.starts_with("HTTP/1."))
        .then(|| HOSTS.iter().find(|h| h.eq_ignore_ascii_case(host)).copied())
        .flatten()
}

async fn serve(mut client: TcpStream) -> Result<()> {
    let mut header = Vec::new();
    timeout(Duration::from_secs(10), async {
        while !header.ends_with(b"\r\n\r\n") {
            anyhow::ensure!(header.len() < MAX_HEADER, "Header too large");
            header.push(client.read_u8().await?);
        }
        Ok(())
    })
    .await??;
    let Some(host) = target(&header) else {
        client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    let mut server = timeout(Duration::from_secs(30), TcpStream::connect(host))
        .await
        .context("crates.io did not answer")??;
    client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_crates_io_hosts_are_targets() {
        let ask = |line: &str| target(format!("{line}\r\n\r\n").as_bytes());
        assert_eq!(
            ask("CONNECT index.crates.io:443 HTTP/1.1"),
            Some("index.crates.io:443")
        );
        for bad in [
            "CONNECT example.com:443 HTTP/1.1",
            "CONNECT index.crates.io:80 HTTP/1.1",
            "CONNECT index.crates.io.example.com:443 HTTP/1.1",
            "CONNECT example.com:443@index.crates.io:443 HTTP/1.1",
            "GET https://index.crates.io/ HTTP/1.1",
            "GET http://127.0.0.1/ HTTP/1.1",
        ] {
            assert_eq!(ask(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn other_hosts_are_refused_without_a_connection() -> Result<()> {
        let trap = std::net::TcpListener::bind("127.0.0.1:0")?;
        trap.set_nonblocking(true)?;
        let proxy = Proxy::start().await?;
        let mut client = TcpStream::connect(("127.0.0.1", proxy.port)).await?;
        let request = format!("CONNECT {} HTTP/1.1\r\n\r\n", trap.local_addr()?);
        client.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        client.read_to_string(&mut answer).await?;
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(trap.accept().is_err());
        Ok(())
    }
}
