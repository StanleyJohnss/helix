//! The browser returns the authorization code to a loopback listener.
use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{error::Elapsed, timeout},
};

use super::protocol::known_error;

pub fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow!("Could not start a secure sign-in."))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub struct Callback {
    listener: TcpListener,
    host: String,
    pub state: String,
}

impl Callback {
    /// Port 0 picks a free one.
    pub async fn bind(port: u16) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("Port {port} for the sign-in callback is in use"))?;
        let host = listener.local_addr()?.to_string();
        Ok(Self {
            listener,
            host,
            state: random()?,
        })
    }

    pub fn redirect(&self) -> String {
        format!("http://{}/callback", self.host)
    }

    /// `issuer` was recorded from validated metadata before the browser opened.
    /// Its server may promise to name itself in every reply (RFC 9207).
    pub async fn code(&self, issuer: &str, names_itself: bool) -> Result<String> {
        // A browser may hold a speculative connection open while it sends the
        // redirect on another one. Dropping the attempt cancels all reads.
        let wait = async {
            let mut reads: JoinSet<Result<Option<(TcpStream, String)>, Elapsed>> = JoinSet::new();
            loop {
                tokio::select! {
                    Some(read) = reads.join_next(), if !reads.is_empty() => {
                        let Ok(Ok(Some((mut socket, request)))) = read else { continue };
                        // Another page can reach this port. Only a reply with
                        // our state may end the sign-in.
                        let Some(reply) = self.reply(&request) else {
                            answer(&mut socket, "404 Not Found", "").await;
                            continue;
                        };
                        let code = accept(reply, issuer, names_itself);
                        let (status, text) = if code.is_ok() {
                            ("200 OK", "Return to Helix to finish signing in. You can close this tab.")
                        } else {
                            ("400 Bad Request", "Sign-in did not complete. Return to Helix.")
                        };
                        answer(&mut socket, status, text).await;
                        return code;
                    }
                    accepted = self.listener.accept() => {
                        let (socket, peer) = accepted?;
                        if peer.ip().is_loopback() {
                            reads.spawn(timeout(Duration::from_secs(5), receive(socket)));
                        }
                    }
                }
            }
        };
        timeout(Duration::from_secs(300), wait)
            .await
            .context("Sign-in timed out. Try again.")?
    }

    fn reply(&self, request: &str) -> Option<HashMap<String, String>> {
        let mut lines = request.split("\r\n");
        let target = lines
            .next()?
            .strip_prefix("GET ")?
            .strip_suffix(" HTTP/1.1")?;
        target.strip_prefix("/callback?")?;
        let mut hosts = lines
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case("host"));
        if hosts.next()?.1.trim() != self.host || hosts.next().is_some() {
            return None;
        }
        let url = Url::parse(&format!("http://{}{target}", self.host)).ok()?;
        let mut fields = HashMap::new();
        for (name, value) in url.query_pairs() {
            if fields
                .insert(name.into_owned(), value.into_owned())
                .is_some()
            {
                return None;
            }
        }
        (fields.get("state") == Some(&self.state)).then_some(fields)
    }
}

fn accept(reply: HashMap<String, String>, issuer: &str, names_itself: bool) -> Result<String> {
    // Checked before anything else in the reply, errors included.
    match reply.get("iss") {
        Some(sender) => ensure!(
            sender == issuer,
            "Sign-in stopped: the reply came from a different authorization server."
        ),
        None => ensure!(
            !names_itself,
            "Sign-in stopped: the reply does not name its authorization server."
        ),
    }
    if let Some(error) = reply.get("error") {
        if error == "access_denied" {
            bail!("Sign-in was declined.");
        }
        bail!(
            "The authorization server refused sign-in ({}).",
            known_error(error)
        );
    }
    reply
        .get("code")
        .filter(|code| !code.is_empty())
        .cloned()
        .context("The sign-in reply has no authorization code.")
}

async fn receive(mut socket: TcpStream) -> Option<(TcpStream, String)> {
    let mut request = Vec::new();
    let mut buffer = [0; 2048];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let count = socket.read(&mut buffer).await.ok()?;
        if count == 0 || request.len() + count > 32 * 1024 {
            return None;
        }
        request.extend_from_slice(&buffer[..count]);
    }
    Some((socket, String::from_utf8(request).ok()?))
}

async fn answer(socket: &mut TcpStream, status: &str, text: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = timeout(
        Duration::from_secs(5),
        socket.write_all(response.as_bytes()),
    )
    .await;
}

/// Hand the address to the default browser without putting it in argv.
pub fn browser(url: &Url) -> Result<()> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    let url = NSURL::URLWithString(&NSString::from_str(url.as_str()))
        .context("Invalid sign-in address.")?;
    ensure!(
        NSWorkspace::sharedWorkspace().openURL(&url),
        "Open your default browser and try signing in again."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn get(host: &str, target: &str) -> Result<String> {
        let mut socket = TcpStream::connect(host).await?;
        socket
            .write_all(format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .await?;
        let mut response = String::new();
        socket.read_to_string(&mut response).await?;
        Ok(response)
    }

    #[tokio::test]
    async fn only_a_reply_with_our_state_ends_the_wait() -> Result<()> {
        let callback = Callback::bind(0).await?;
        let (host, state) = (callback.host.clone(), callback.state.clone());
        let browser = async {
            let _idle = TcpStream::connect(&host).await?;
            for stray in [
                "/favicon.ico".to_owned(),
                "/callback?state=wrong&error=access_denied".into(),
                format!("/callback?state={state}&state=wrong&code=stolen"),
                format!("/other?state={state}&code=stolen"),
            ] {
                ensure!(get(&host, &stray).await?.starts_with("HTTP/1.1 404"));
            }
            get(&host, &format!("/callback?state={state}&code=ours")).await
        };
        let (code, page) = tokio::join!(callback.code("https://issuer.example", false), browser);
        assert_eq!(code?, "ours");
        assert!(page?.starts_with("HTTP/1.1 200"));
        Ok(())
    }

    #[test]
    fn the_reply_must_come_from_the_recorded_issuer() {
        let issuer = "https://issuer.example";
        let check = |fields: &[(&str, &str)], names_itself| {
            let reply = fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            accept(reply, issuer, names_itself)
        };
        assert!(check(&[("code", "a"), ("iss", issuer)], true).is_ok());
        assert!(check(&[("code", "a")], false).is_ok());
        assert!(check(&[("code", "a")], true).is_err());
        for iss in ["https://issuer.example/", "https://other.example"] {
            let error = check(&[("error", "access_denied"), ("iss", iss)], false).unwrap_err();
            assert!(error.to_string().contains("different authorization server"));
        }
        let error = check(&[("error", "<b>custom text</b>")], false).unwrap_err();
        assert!(!error.to_string().contains("custom"), "{error}");
    }
}
