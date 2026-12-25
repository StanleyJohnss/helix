//! Sign-in to remote MCP servers from the user's own configuration.
//!
//! Every record belongs to one server name and its exact URL. A token goes out
//! only in requests to that URL and never reaches the catalog, a tool result,
//! an error or a file. Projects cannot reach a sign-in at all.
mod callback;
mod protocol;
mod vault;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as MapLock},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    config::{self, Server, expand},
    http::Http,
    wire::{Wire, deadline},
};
use callback::Callback;
pub(crate) use protocol::{Challenge, bearer, challenge};
use protocol::{Failure, Registration, Tokens, now};
pub use vault::{Memory, Vault};

type Browser = Box<dyn Fn(&Url) -> Result<()> + Send + Sync>;

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    url: String,
    /// Sent as the RFC 8707 resource indicator.
    resource: String,
    issuer: String,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
    registration: Registration,
    scope: Option<String>,
    /// None after the authorization server ended the sign-in.
    tokens: Option<Tokens>,
}

/// What a server refused, until the owner signs in again.
#[derive(Default)]
struct Refusal {
    /// Scopes for the operation it refused.
    scope: Option<String>,
    /// An access token it refused straight after issue. Do not renew again.
    token: Option<String>,
}

#[derive(Default)]
struct State {
    loaded: bool,
    failed: Option<Instant>,
    records: BTreeMap<String, Record>,
    refusals: HashMap<String, Refusal>,
}

/// Settings owns `login`, `logout` and `status`. They are not model actions.
pub struct SignIns {
    root: PathBuf,
    vault: Arc<dyn Vault>,
    browser: Browser,
    state: Arc<Mutex<State>>,
    login: Mutex<()>,
    renewals: MapLock<HashMap<String, Arc<Mutex<()>>>>,
    // Cancelled on sign-out and account change. Sessions and calls under the
    // previous sign-in end with it.
    epochs: MapLock<HashMap<String, CancellationToken>>,
}

/// A sign-in that is gone from this Mac but may still be valid at its issuer.
#[must_use]
pub struct Retired(Option<Record>);

impl Retired {
    /// None if there is nothing to revoke. Close the server's sessions first.
    pub async fn revoke(self) -> Option<bool> {
        let record = self.0?;
        let tokens = record.tokens.as_ref()?;
        let Some(endpoint) = &record.revocation_endpoint else {
            return Some(false);
        };
        Some(
            protocol::revoke(endpoint, &record.registration, tokens)
                .await
                .is_ok(),
        )
    }
}

impl SignIns {
    pub fn new(root: &Path) -> Arc<Self> {
        Self::with(
            root,
            Arc::new(vault::Keychain::new(root)),
            callback::browser,
        )
    }

    /// Fixtures supply their own storage and browser.
    pub fn with(
        root: &Path,
        vault: Arc<dyn Vault>,
        browser: impl Fn(&Url) -> Result<()> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            root: root.to_owned(),
            vault,
            browser: Box::new(browser),
            state: Arc::default(),
            login: Mutex::default(),
            renewals: MapLock::default(),
            epochs: MapLock::default(),
        })
    }

    async fn state(&self) -> Result<OwnedMutexGuard<State>> {
        const UNREADABLE: &str = "Could not read MCP sign-ins from Keychain.";
        let mut state = self.state.clone().lock_owned().await;
        if state.loaded {
            return Ok(state);
        }
        // A locked Keychain must not prompt again for every request.
        if let Some(at) = state.failed {
            ensure!(at.elapsed() > Duration::from_secs(30), UNREADABLE);
        }
        let vault = self.vault.clone();
        tokio::task::spawn_blocking(move || {
            let loaded = vault.load().and_then(|data| match data {
                Some(data) => serde_json::from_slice(&data).map_err(|_| anyhow!(UNREADABLE)),
                None => Ok(BTreeMap::new()),
            });
            match loaded {
                Ok(records) => {
                    state.records = records;
                    state.loaded = true;
                    Ok(state)
                }
                Err(error) => {
                    state.failed = Some(Instant::now());
                    Err(error)
                }
            }
        })
        .await?
    }

    // The lock moves with the Keychain write. A cancelled caller cannot leave
    // memory ahead of the Keychain or let a late renewal restore a sign-in.
    async fn save(
        self: &Arc<Self>,
        mut state: OwnedMutexGuard<State>,
        name: &str,
        record: Option<Record>,
        change: Change,
    ) -> Result<()> {
        let owner = self.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut records = state.records.clone();
            match record {
                Some(record) => records.insert(name.clone(), record),
                None => records.remove(&name),
            };
            let data = serde_json::to_vec(&records)?;
            let saved = owner
                .vault
                .save((!records.is_empty()).then_some(data.as_slice()));
            // A renewed token replaces one that no longer works. Keep it for
            // this session even if the Keychain refused it.
            if saved.is_ok() || change == Change::Renewal {
                state.records = records;
            }
            if saved.is_ok() && change == Change::Account {
                state.refusals.remove(&name);
                let mut epochs = owner.epochs.lock().unwrap();
                if let Some(previous) = epochs.insert(name, CancellationToken::new()) {
                    previous.cancel();
                }
            }
            if change == Change::Renewal {
                Ok(())
            } else {
                saved
            }
        })
        .await?
    }

    pub(crate) fn access(self: &Arc<Self>, name: &str) -> Access {
        Access {
            owner: self.clone(),
            name: name.to_owned(),
            epoch: self
                .epochs
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_default()
                .clone(),
        }
    }

    /// The user's HTTP servers with their sign-in state. Makes no request.
    pub async fn status(&self) -> Result<Value> {
        let root = self.root.clone();
        let servers =
            tokio::task::spawn_blocking(move || config::user_http_servers(&root)).await??;
        let mut urls = BTreeMap::new();
        for (name, server) in &servers {
            let url = expand(server.url.as_deref().unwrap_or_default())
                .await
                .and_then(|url| Ok(Url::parse(&url)?));
            urls.insert(name.clone(), url);
        }
        let state = self.state().await?;
        let mut rows = vec![];
        for (name, server) in &servers {
            let record = state.records.get(name);
            let (host, status) = match &urls[name] {
                Err(_) => (None, "unavailable"),
                Ok(url) => {
                    let current = record.filter(|record| record.url == url.as_str());
                    let refused = state.refusals.contains_key(name);
                    let status = if server.own_authorization() {
                        "header"
                    } else {
                        match current {
                            Some(record) if record.tokens.is_some() && !refused => "signed_in",
                            Some(_) => "expired",
                            None if refused => "required",
                            None => "signed_out",
                        }
                    };
                    (host(url), status)
                }
            };
            rows.push(json!({"name":name,"host":host,"state":status,"saved":record.is_some()}));
        }
        // The server is gone from mcp.json, its sign-in is not.
        for (name, record) in &state.records {
            if !servers.contains_key(name) {
                let host = Url::parse(&record.url).ok().and_then(|url| host(&url));
                rows.push(json!({"name":name,"host":host,"state":"removed","saved":true}));
            }
        }
        Ok(json!({"servers":rows}))
    }

    /// Runs the authorization code flow in the owner's browser. The caller
    /// closes the server's sessions, then revokes the returned sign-in.
    pub async fn login(self: &Arc<Self>, name: &str) -> Result<Retired> {
        let _turn = self
            .login
            .try_lock()
            .map_err(|_| anyhow!("Another MCP sign-in is in progress."))?;
        let root = self.root.clone();
        let server = tokio::task::spawn_blocking(move || config::user_http_servers(&root))
            .await??
            .remove(name)
            .context("This server is not in your mcp.json.")?;
        ensure!(
            !server.own_authorization(),
            "This server uses the Authorization header from mcp.json. Remove the header to sign in."
        );
        let options = Options::read(&server)?;
        let (url, challenge, outcome) = probe(&server).await?;
        protocol::secure(url.as_str(), &url)?;

        let (previous, refused) = {
            let state = self.state().await?;
            let refused = state
                .refusals
                .get(name)
                .and_then(|refusal| refusal.scope.clone());
            (state.records.get(name).cloned(), refused)
        };
        let advertised = challenge.as_ref().and_then(|c| c.metadata.as_deref());
        let found = protocol::resource(&url, advertised).await?;
        let (resource, mut issuers, supported) = match found {
            Some(found) => (
                found.resource,
                found.authorization_servers,
                found.scopes_supported,
            ),
            None => (protocol::canonical(&url), vec![], vec![]),
        };
        // Protocol 2025-03-26 has no resource metadata. There the server's
        // origin is the authorization server.
        let origin = url.origin().ascii_serialization();
        if issuers.is_empty() {
            issuers = vec![origin.clone(), format!("{origin}/")];
        }
        let mut issuer = None;
        let mut problem = None;
        for address in &issuers {
            match protocol::issuer(address, &url).await {
                Ok(Some(details)) => {
                    issuer = Some(details);
                    break;
                }
                Ok(None) => (),
                Err(error) => problem = Some(error),
            }
        }
        let Some(issuer) = issuer else {
            if let Some(problem) = problem {
                return Err(problem);
            }
            return match outcome {
                Ok(()) if challenge.is_none() => Err(anyhow!("{name} works without sign-in.")),
                Err(error) if challenge.is_none() => {
                    Err(anyhow!("{name} offers no sign-in. {error}"))
                }
                _ => Err(anyhow!(
                    "{name} asks for sign-in but does not say where to sign in."
                )),
            };
        };

        let current = previous
            .as_ref()
            .filter(|record| record.url == url.as_str());
        let scope = options.scope.clone().or_else(|| {
            let mut wanted = scopes(challenge.as_ref().and_then(|c| c.scope.as_deref()));
            if wanted.is_empty() {
                wanted = supported;
            }
            if refused.is_some() {
                // The server wants more for one operation. Ask for that on top.
                wanted.extend(scopes(current.and_then(|record| record.scope.as_deref())));
                wanted.extend(scopes(refused.as_deref()));
            }
            let offline = "offline_access".to_owned();
            if !wanted.is_empty() && issuer.scopes_supported.contains(&offline) {
                wanted.push(offline);
            }
            let mut seen = std::collections::HashSet::new();
            wanted.retain(|scope| seen.insert(scope.clone()));
            (!wanted.is_empty()).then(|| wanted.join(" "))
        });

        let callback = Callback::bind(options.callback_port.unwrap_or(0)).await?;
        let redirect = callback.redirect();
        let registration = match options.client_id {
            Some(id) => {
                // The owner created this client at one authorization server.
                ensure!(
                    current.is_none_or(
                        |record| record.registration.id != id || record.issuer == issuer.issuer
                    ),
                    "{name} moved to another authorization server. Sign out, check oauth.client_id in mcp.json and sign in again."
                );
                let secret = match &options.client_secret {
                    Some(secret) => Some(expand(secret).await?),
                    None => None,
                };
                Registration::configured(id, secret, &issuer)
            }
            // Register for every sign-in. The callback port is new and the
            // server may have dropped an older client.
            None => Registration::request(&issuer, &redirect, scope.as_deref()).await?,
        };

        let verifier = callback::random()?;
        let mut page = Url::parse(&issuer.authorization_endpoint)?;
        page.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &registration.id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &callback.state)
            .append_pair("code_challenge", &pkce(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("resource", &resource);
        if let Some(scope) = &scope {
            page.query_pairs_mut().append_pair("scope", scope);
        }
        (self.browser)(&page)?;
        let code = callback
            .code(
                &issuer.issuer,
                issuer.authorization_response_iss_parameter_supported,
            )
            .await?;
        let tokens = protocol::tokens(
            &issuer.token_endpoint,
            &registration,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &verifier),
                ("redirect_uri", &redirect),
                ("resource", &resource),
            ],
        )
        .await?;
        let record = Record {
            url: url.into(),
            resource,
            issuer: issuer.issuer,
            token_endpoint: issuer.token_endpoint,
            revocation_endpoint: issuer.revocation_endpoint,
            registration,
            scope,
            tokens: Some(tokens),
        };
        let state = self.state().await?;
        let old = state.records.get(name).cloned().filter(|old| {
            // Some servers revoke everything a client holds for the account,
            // which would include the sign-in that just finished.
            old.registration.id != record.registration.id
        });
        self.save(state, name, Some(record), Change::Account)
            .await?;
        Ok(Retired(old))
    }

    /// Forget the sign-in here first. The caller closes the server's sessions,
    /// then revokes the returned sign-in.
    pub async fn logout(self: &Arc<Self>, name: &str) -> Result<Retired> {
        let state = self.state().await?;
        let old = state.records.get(name).cloned();
        self.save(state, name, None, Change::Account).await?;
        Ok(Retired(old))
    }

    async fn renew(
        self: Arc<Self>,
        access: Access,
        url: String,
        rejected: String,
    ) -> Result<String> {
        let name = &access.name;
        let turn = self
            .renewals
            .lock()
            .unwrap()
            .entry(name.clone())
            .or_default()
            .clone();
        // One renewal at a time. Whoever waited here finds the new token.
        let _turn = turn.lock().await;
        let mut record = {
            let state = self.state().await?;
            access.check()?;
            let Some(record) = state.records.get(name).filter(|record| record.url == url) else {
                bail!(access.missing());
            };
            let refused = state
                .refusals
                .get(name)
                .is_some_and(|refusal| refusal.token.as_ref() == Some(&rejected));
            match &record.tokens {
                Some(tokens) if tokens.access != rejected => return Ok(tokens.access.clone()),
                Some(_) if !refused => record.clone(),
                _ => bail!(access.missing()),
            }
        };
        let refresh = record.tokens.take().and_then(|tokens| tokens.refresh);
        let renewed = match &refresh {
            None => Err(Failure::Rejected(String::new())),
            Some(refresh) => {
                protocol::tokens(
                    &record.token_endpoint,
                    &record.registration,
                    &[
                        ("grant_type", "refresh_token"),
                        ("refresh_token", refresh),
                        ("resource", &record.resource),
                    ],
                )
                .await
            }
        };
        let result = match renewed {
            Ok(mut tokens) => {
                tokens.refresh = tokens.refresh.or(refresh);
                let token = tokens.access.clone();
                record.tokens = Some(tokens);
                Ok(token)
            }
            // Keep the record without its tokens. Settings then says that the
            // sign-in ended instead of that there never was one.
            Err(Failure::Rejected(_)) => Err(anyhow!(access.missing())),
            Err(Failure::Other(error)) => {
                bail!("Could not renew the sign-in for {name}. {error}");
            }
        };
        let state = self.state().await?;
        if let Err(changed) = access.check() {
            // The owner signed out meanwhile. The new token must not outlive that.
            drop(state);
            let _ = Retired(Some(record)).revoke().await;
            return Err(changed);
        }
        self.save(state, name, Some(record), Change::Renewal)
            .await?;
        result
    }
}

#[derive(PartialEq)]
enum Change {
    Account,
    Renewal,
}

/// `oauth` of a server in the user's mcp.json. All fields are optional.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    #[serde(alias = "clientId")]
    client_id: Option<String>,
    #[serde(alias = "clientSecret")]
    client_secret: Option<String>,
    #[serde(alias = "callbackPort")]
    callback_port: Option<u16>,
    scope: Option<String>,
}

impl Options {
    fn read(server: &Server) -> Result<Self> {
        let Some(options) = &server.oauth else {
            return Ok(Self::default());
        };
        serde_json::from_value(options.clone()).map_err(|_| {
            anyhow!("Check oauth in mcp.json. It takes client_id, client_secret, callback_port and scope.")
        })
    }
}

fn scopes(text: Option<&str>) -> Vec<String> {
    text.unwrap_or_default()
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect()
}

fn pkce(verifier: &str) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::Digest;
    URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier))
}

fn host(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Ask without credentials, reading only. The challenge says where to sign in.
async fn probe(server: &Server) -> Result<(Url, Option<Challenge>, Result<()>)> {
    let http = Http::new(
        server.url.as_deref().unwrap_or_default(),
        &server.headers,
        Authorization::None,
    )
    .await?;
    http.stay();
    let url = http.endpoint().clone();
    let mut wire = Wire::http(http, deadline(Some(30)), CancellationToken::new());
    let outcome = async {
        wire.discover().await?;
        wire.rpc("tools/list", json!({})).await?;
        Ok(())
    }
    .await;
    wire.close().await;
    Ok((url, wire.challenge(), outcome))
}

/// Who may authorize requests to a server.
#[derive(Clone, Default)]
pub(crate) enum Authorization {
    /// The configured headers alone.
    #[default]
    None,
    /// A project's server. It can ask for sign-in but never gets one.
    Project,
    User(Access),
}

/// One server's view of its sign-in, for one session.
#[derive(Clone)]
pub(crate) struct Access {
    owner: Arc<SignIns>,
    name: String,
    epoch: CancellationToken,
}

impl Access {
    pub fn epoch(&self) -> &CancellationToken {
        &self.epoch
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.epoch.is_cancelled(),
            "The sign-in for {} changed.",
            self.name
        );
        Ok(())
    }

    fn missing(&self) -> String {
        format!(
            "{} needs the owner to sign in under Settings → Overview → MCP servers.",
            self.name
        )
    }

    /// The access token for exactly this URL, renewed shortly before it expires.
    pub async fn token(&self, url: &Url) -> Result<Option<String>> {
        // Without the Keychain go on as if signed out. Most servers need no
        // sign-in, and `required` reports the problem for one that does.
        let Ok(state) = self.owner.state().await else {
            return Ok(None);
        };
        self.check()?;
        let Some(tokens) = state
            .records
            .get(&self.name)
            .filter(|record| record.url == url.as_str())
            .and_then(|record| record.tokens.clone())
        else {
            return Ok(None);
        };
        drop(state);
        let past = |time: Option<u64>| time.is_some_and(|at| at <= now());
        if tokens.refresh.is_none() || !past(tokens.renew) {
            return Ok(Some(tokens.access));
        }
        match self.renew(url, &tokens.access).await {
            Err(_) if !past(tokens.expires) => Ok(Some(tokens.access)),
            result => result.map(Some),
        }
    }

    /// Finishes on its own once started. A cancelled call must not lose the
    /// answer, because the old refresh token may already be spent.
    pub async fn renew(&self, url: &Url, rejected: &str) -> Result<String> {
        let (owner, access) = (self.owner.clone(), self.clone());
        tokio::spawn(owner.renew(access, url.to_string(), rejected.to_owned())).await?
    }

    /// Whether the owner ever signed in at this address.
    pub async fn known(&self, url: &Url) -> bool {
        self.owner.state().await.is_ok_and(|state| {
            state
                .records
                .get(&self.name)
                .is_some_and(|record| record.url == url.as_str())
        })
    }

    /// The server wants a sign-in and there is none to send.
    pub async fn required(&self) -> anyhow::Error {
        match self.owner.state().await {
            Ok(mut state) => {
                state.refusals.entry(self.name.clone()).or_default();
                anyhow!(self.missing())
            }
            Err(error) => error,
        }
    }

    /// A token fresh from the authorization server was refused as well.
    pub async fn refused(&self, token: &str) -> anyhow::Error {
        if let Ok(mut state) = self.owner.state().await
            && self.check().is_ok()
        {
            state.refusals.entry(self.name.clone()).or_default().token = Some(token.to_owned());
        }
        anyhow!(
            "{} did not accept the renewed sign-in. {}",
            self.name,
            self.missing()
        )
    }

    pub async fn insufficient(&self, scope: Option<String>) -> anyhow::Error {
        if let Ok(mut state) = self.owner.state().await
            && self.check().is_ok()
        {
            state.refusals.entry(self.name.clone()).or_default().scope =
                Some(scope.unwrap_or_default());
        }
        anyhow!(
            "{} needs more access for this request. The owner can sign in again under Settings → Overview → MCP servers.",
            self.name
        )
    }
}
