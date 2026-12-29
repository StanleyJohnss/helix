use crate::net::{
    Http, ISSUER, NetworkError, RESOURCE, SHORT, backoff, decode, identifier, network_error,
};
use crate::state::{Account, Credentials};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use openidconnect::{
    AccessToken, AccessTokenHash, ClientId, CsrfToken, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier,
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreIdTokenVerifier, CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm,
    },
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use zeroize::Zeroizing;

const DYNAMIC: &str = "dynamic_agent_client";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

pub(crate) struct Attempt {
    expected_client: Option<String>,
    pub listener: TcpListener,
    pub state: CsrfToken,
    pub nonce: Nonce,
    verifier: PkceCodeVerifier,
    pub redirect: String,
    pub url: Url,
}

pub(crate) struct Grant {
    pub client: String,
    code: String,
}

#[cfg(target_os = "macos")]
pub(crate) fn launch(url: &Url) -> Result<()> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    // Avoid putting the authorization URL or an ID-token hint in argv.
    let url = NSURL::URLWithString(&NSString::from_str(url.as_str()))
        .context("Invalid OpenAI sign-in URL.")?;
    ensure!(
        NSWorkspace::sharedWorkspace().openURL(&url),
        "Open your default browser and try signing in again."
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn launch(_url: &Url) -> Result<()> {
    bail!("Sign-in requires macOS.")
}

impl Attempt {
    pub async fn begin(
        host: &str,
        client: Option<&str>,
        hint: Option<&str>,
        reconsent: bool,
    ) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let redirect = format!("http://{}/auth/callback", listener.local_addr()?);
        let state = CsrfToken::new_random();
        let nonce = Nonce::new_random();
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut url = Url::parse(&format!("{ISSUER}/api/accounts/authorize"))?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", &redirect)
                .append_pair("resource", RESOURCE)
                .append_pair("scope", SCOPE)
                .append_pair("state", state.secret())
                .append_pair("nonce", nonce.secret())
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", challenge.as_str())
                .append_pair("ext_agent_host_id", host);
            if let Some(id) = client {
                query.append_pair("client_id", id);
                if reconsent {
                    query.append_pair("prompt", "consent");
                }
                if let Some(id) = hint.filter(|h| !h.is_empty()) {
                    query.append_pair("id_token_hint", id);
                }
            } else {
                query
                    .append_pair("client_id", DYNAMIC)
                    .append_pair("agent_name_hint", "Helix");
            }
        }
        Ok(Self {
            expected_client: client.map(str::to_owned),
            listener,
            state,
            nonce,
            verifier,
            redirect,
            url,
        })
    }

    pub fn launch(&self) -> Result<()> {
        launch(&self.url)
    }

    pub fn validate(&self, path: &str) -> Result<Grant> {
        let query = path
            .strip_prefix("/auth/callback?")
            .context("Unexpected ChatGPT callback path.")?;
        let mut params = HashMap::new();
        for (name, value) in Url::parse(&format!("{}?{}", self.redirect, query))?.query_pairs() {
            ensure!(
                params
                    .insert(name.into_owned(), value.into_owned())
                    .is_none(),
                "Duplicate sign-in parameter."
            );
        }
        let state = params.get("state").context("Missing sign-in state.")?;
        ensure!(
            bool::from(state.as_bytes().ct_eq(self.state.secret().as_bytes())),
            "Sign-in state mismatch."
        );
        if params.contains_key("error") {
            bail!("ChatGPT sign-in was declined or interrupted. No account was connected.");
        }
        let client = match (&self.expected_client, params.remove("client_id")) {
            (Some(expected), Some(id)) if id != *expected => {
                bail!("ChatGPT registration mismatch.")
            }
            (Some(expected), _) => expected.clone(),
            (None, Some(id)) => id,
            (None, None) => bail!("OpenAI did not issue a client ID."),
        };
        ensure!(
            client != DYNAMIC
                && !client.is_empty()
                && client.len() < 1024
                && !client.chars().any(|c| c.is_whitespace() || c.is_control()),
            "Invalid ChatGPT client ID."
        );
        let code = params
            .remove("code")
            .filter(|s| !s.is_empty())
            .context("Missing ChatGPT authorization code.")?;
        Ok(Grant { client, code })
    }

    /// True when the callback carries exactly one `state` equal to ours.
    /// Anything else is not our redirect and must not end the sign-in.
    fn state_matches(&self, path: &str) -> bool {
        let Some(query) = path.strip_prefix("/auth/callback?") else {
            return false;
        };
        let Ok(url) = Url::parse(&format!("{}?{}", self.redirect, query)) else {
            return false;
        };
        let mut states = url.query_pairs().filter(|(name, _)| name == "state");
        match (states.next(), states.next()) {
            (Some((_, value)), None) => {
                bool::from(value.as_bytes().ct_eq(self.state.secret().as_bytes()))
            }
            _ => false,
        }
    }

    async fn path(&self, stream: &mut TcpStream) -> Result<String> {
        let mut bytes = vec![0; 32 * 1024];
        let mut count = 0;
        loop {
            let n = stream.read(&mut bytes[count..]).await?;
            ensure!(n > 0, "Incomplete sign-in callback.");
            count += n;
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut request = httparse::Request::new(&mut headers);
            if request.parse(&bytes[..count])?.is_complete() {
                let mut hosts = request
                    .headers
                    .iter()
                    .filter(|h| h.name.eq_ignore_ascii_case("host"));
                ensure!(
                    request.method == Some("GET")
                        && hosts.next().map(|h| h.value)
                            == Some(self.listener.local_addr()?.to_string().as_bytes())
                        && hosts.next().is_none(),
                    "Unexpected callback host."
                );
                return Ok(request
                    .path
                    .context("Missing sign-in callback path.")?
                    .to_owned());
            }
        }
    }

    pub async fn callback(&self) -> Result<Grant> {
        timeout(Duration::from_secs(300), async {
            loop {
                let (mut stream, peer) = self.listener.accept().await?;
                if !peer.ip().is_loopback() {
                    continue;
                }
                let Ok(Ok(path)) = timeout(Duration::from_secs(3), self.path(&mut stream)).await
                else {
                    continue;
                };
                let callback = path.starts_with("/auth/callback?");
                let grant = self.validate(&path);
                let (status, text) = if grant.is_ok() {
                    (
                        "200 OK",
                        "Return to Helix to check sign-in. You can close this tab.",
                    )
                } else {
                    (
                        "400 Bad Request",
                        "Sign-in did not complete. Return to Helix.",
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
                     Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
                     Content-Security-Policy: default-src 'none'\r\nConnection: close\r\n\
                     Content-Length: {}\r\n\r\n{text}",
                    text.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                // A missing or wrong state is not our redirect: keep waiting
                // until the right callback, the timeout or cancellation.
                if callback && self.state_matches(&path) {
                    return grant;
                }
            }
        })
        .await
        .context("ChatGPT sign-in timed out. Try again.")?
    }

    pub async fn exchange(&self, http: &Http, grant: &Grant) -> Result<Credentials> {
        let body = [
            ("grant_type", "authorization_code"),
            ("client_id", &grant.client),
            ("code", &grant.code),
            ("redirect_uri", &self.redirect),
            ("code_verifier", self.verifier.secret()),
            ("resource", RESOURCE),
        ];
        let token = http.token(&body).await?;
        token.credentials(None)
    }
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    token_type: String,
    expires_in: i64,
    scope: Option<String>,
    #[serde(default)]
    earliest_refresh_at: Value,
}

impl Tokens {
    fn credentials(self, old: Option<&Credentials>) -> Result<Credentials> {
        let now = Utc::now().timestamp();
        ensure!(
            self.token_type.eq_ignore_ascii_case("bearer")
                && !self.access_token.is_empty()
                && self.expires_in > 0,
            "Invalid ChatGPT access token."
        );
        let scope = self
            .scope
            .or_else(|| old.map(|c| c.scope.clone()))
            .unwrap_or_default();
        let refresh_token = self.refresh_token.unwrap_or_default();
        if old.is_some()
            || scope
                .split_ascii_whitespace()
                .any(|x| x == "offline_access")
        {
            ensure!(
                !refresh_token.is_empty(),
                "Missing renewable ChatGPT session. Sign in again."
            );
        }
        // Keep the original verified ID token for returning sign-in and the
        // saved profile. A refresh response never replaces the verified identity.
        let id_token = old
            .map(|c| c.id_token.clone())
            .or(self.id_token)
            .filter(|id| !id.is_empty())
            .context("Missing ChatGPT identity.")?;
        let earliest_refresh_at = self
            .earliest_refresh_at
            .as_i64()
            .or_else(|| {
                self.earliest_refresh_at
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp())
            })
            .unwrap_or_default();
        Ok(Credentials {
            access_token: self.access_token,
            refresh_token,
            id_token,
            scope,
            expires_at: now.saturating_add(self.expires_in),
            earliest_refresh_at,
        })
    }
}

#[derive(Debug)]
pub(crate) struct OAuthError {
    pub code: String,
    status: u16,
}

impl OAuthError {
    /// The authorization service was busy or down and may accept the same
    /// request later.
    pub fn temporary(&self) -> bool {
        !self.expired() && matches!(self.status, 408 | 429 | 500..)
    }

    pub fn expired(&self) -> bool {
        matches!(
            self.code.as_str(),
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        )
    }
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ChatGPT authorization failed (HTTP {}, {}).",
            self.status, self.code
        )
    }
}
impl std::error::Error for OAuthError {}

fn profile_name(claims: &CoreIdTokenClaims) -> Option<String> {
    let name = claims.name()?.get(None)?.as_str().trim();
    // Some identity providers return an email address in the name field.
    // Keep the visible registration suffix separate from user-supplied text.
    if name.is_empty()
        || name.chars().count() > 256
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '@' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(name.to_owned())
}

impl Credentials {
    /// Older registrations saved the verified ID token in Helix's Keychain
    /// but omitted its display name. Recover only this label during ordinary
    /// catalog refresh. The hint can be expired and never authorizes a session.
    pub(super) fn saved_display_name(&self, account: &Account) -> Option<String> {
        let (_, rest) = self.id_token.split_once('.')?;
        let (payload, _) = rest.split_once('.')?;
        let data = Zeroizing::new(URL_SAFE_NO_PAD.decode(payload).ok()?);
        let claims: CoreIdTokenClaims = serde_json::from_slice(&data).ok()?;
        if claims.issuer().as_str() != ISSUER
            || claims.subject().as_str() != account.subject
            || !matches!(claims.audiences().as_slice(), [aud] if aud.as_str() == account.client_id)
        {
            return None;
        }
        profile_name(&claims)
    }
}

impl Http {
    async fn token(&self, body: &[(&str, &str)]) -> Result<Tokens> {
        self.token_response(body).await.map_err(|mut error| {
            // Renewing a session does no work for the plan, even when the
            // connection was lost after the request had been sent.
            if let Some(error) = error.downcast_mut::<NetworkError>() {
                error.sent = false;
            }
            error
        })
    }

    async fn token_response(&self, body: &[(&str, &str)]) -> Result<Tokens> {
        let response = self
            .client
            .post(format!("{}/api/accounts/oauth/token", self.issuer))
            .form(body)
            .timeout(SHORT)
            .send()
            .await
            .map_err(|e| network_error("ChatGPT authorization service is unreachable.", e))?;
        let status = response.status().as_u16();
        if status != 200 {
            let value: Value = decode(response).await.unwrap_or_default();
            let code = identifier(
                value["error"]
                    .as_str()
                    .or_else(|| value["error"]["code"].as_str()),
            )
            .filter(|code| {
                !body.iter().any(|(field, value)| {
                    matches!(*field, "refresh_token" | "code" | "code_verifier")
                        && !value.is_empty()
                        && code.contains(value)
                })
            })
            .unwrap_or("unknown_error")
            .to_owned();
            return Err(OAuthError { code, status }.into());
        }
        decode(response).await
    }

    pub async fn validate_identity(
        &self,
        credentials: &Credentials,
        client_id: &str,
        nonce: &Nonce,
        selected: Option<&Account>,
    ) -> Result<Account> {
        let keys = self.endpoint("jwks_uri").await?;
        let response = self
            .client
            .get(keys)
            .timeout(SHORT)
            .send()
            .await
            .map_err(|e| network_error("ChatGPT signing keys are unavailable.", e))?;
        ensure!(
            response.status().is_success(),
            "Cannot load ChatGPT signing keys."
        );
        let keys: CoreJsonWebKeySet = decode(response).await?;
        let verifier = CoreIdTokenVerifier::new_public_client(
            ClientId::new(client_id.to_owned()),
            IssuerUrl::new(ISSUER.into())?,
            keys,
        )
        .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]);
        let id: CoreIdToken = credentials
            .id_token
            .parse()
            .map_err(|_| anyhow!("Invalid ChatGPT ID token."))?;
        let claims = id
            .claims(&verifier, nonce)
            .map_err(|_| anyhow!("ChatGPT identity verification failed."))?;
        if let Some(expected) = claims.access_token_hash() {
            let actual = AccessTokenHash::from_token(
                &AccessToken::new(credentials.access_token.clone()),
                id.signing_alg()?,
                id.signing_key(&verifier)?,
            )?;
            ensure!(&actual == expected, "ChatGPT access token mismatch.");
        }
        let subject = claims.subject().as_str();
        ensure!(
            !subject.is_empty()
                && selected.is_none_or(|s| s.subject == subject && s.client_id == client_id),
            "Choose the original ChatGPT account for this registration."
        );
        let mut account = selected
            .cloned()
            .unwrap_or_else(|| Account::register(client_id.to_owned(), subject.to_owned(), None));
        account.email = claims.email().map(|email| email.as_str().to_owned());
        account.display_name = profile_name(claims);
        Ok(account)
    }

    pub async fn refresh(&self, account: &Account, old: &Credentials) -> Result<Credentials> {
        ensure!(
            !old.refresh_token.is_empty(),
            "Sign in again to renew your ChatGPT access."
        );
        let body = [
            ("grant_type", "refresh_token"),
            ("client_id", account.client_id.as_str()),
            ("refresh_token", &old.refresh_token),
            ("resource", RESOURCE),
        ];
        self.token(&body).await?.credentials(Some(old))
    }

    pub async fn revoke(&self, account: &Account, credentials: &Credentials) -> bool {
        if credentials.refresh_token.is_empty() {
            return false;
        }
        for attempt in 0..3 {
            if attempt > 0 {
                backoff(attempt - 1).await;
            }
            let Ok(endpoint) = self.endpoint("revocation_endpoint").await else {
                continue;
            };
            let body = [
                ("token", credentials.refresh_token.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", &account.client_id),
            ];
            if let Ok(response) = self
                .client
                .post(endpoint)
                .form(&body)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                && !response.status().is_server_error()
            {
                return response.status().as_u16() == 200;
            }
        }
        false
    }
}
