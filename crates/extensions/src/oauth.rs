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
    sync::{
        Arc, Mutex as MapLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, OwnedMutexGuard, RwLock},
    task::JoinHandle,
    time::{Instant, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    config::{self, Server, expand},
    http::Http,
    wire::{Wire, deadline},
};
use callback::Callback;
pub(crate) use protocol::{Challenge, bearer, challenge};
use protocol::{Failure, Issuer, Registration, Tokens, now};
pub use vault::{Denied, Memory, Vault};

const UNREADABLE: &str = "Could not read MCP sign-ins from Keychain.";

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

/// What the server at one address refused.
#[derive(Default)]
struct Refusal {
    /// It asked for a sign-in when there was none to send.
    required: bool,
    /// Scopes for the operation it refused.
    scope: Option<String>,
    /// An access token that did not work and that a renewal did not help.
    /// Cleared when the server accepts it after all.
    token: Option<String>,
}

/// A renewal that just failed, for the calls that waited for it.
struct Failed {
    token: String,
    at: Instant,
    error: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Cause {
    /// The token is about to expire or has expired.
    Expiry,
    /// The server answered 401.
    Refusal,
}

/// The Keychain lacks a renewed sign-in that is in memory.
#[derive(Clone, Copy)]
struct Unsaved {
    /// When a request may try again. None after the owner denied access. Then
    /// only the next renewal, sign-in or sign-out writes.
    next: Option<Instant>,
    wait: Duration,
}

#[derive(Default)]
struct State {
    failed: Option<Instant>,
    unsaved: Option<Unsaved>,
    records: BTreeMap<String, Record>,
    /// By server name and URL.
    refusals: HashMap<(String, String), Refusal>,
}

/// Settings owns `login`, `logout` and `status`. They are not model actions.
pub struct SignIns {
    root: PathBuf,
    vault: Arc<dyn Vault>,
    browser: Browser,
    state: Arc<Mutex<State>>,
    // The records were read. Set under the lock of `state`.
    loaded: Arc<AtomicBool>,
    // Requests do not wait again for a Keychain that kept one waiting.
    slow: AtomicBool,
    login: Arc<Mutex<()>>,
    renewals: MapLock<HashMap<String, Arc<Mutex<Option<Failed>>>>>,
    // Held for reading while a grant is on its way from the authorization
    // server to the Keychain.
    storing: Arc<RwLock<()>>,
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
            loaded: Arc::default(),
            slow: AtomicBool::default(),
            login: Arc::default(),
            renewals: MapLock::default(),
            storing: Arc::default(),
            epochs: MapLock::default(),
        })
    }

    async fn state(&self) -> Result<OwnedMutexGuard<State>> {
        let mut state = self.state.clone().lock_owned().await;
        if self.loaded.load(Ordering::Relaxed) {
            return Ok(state);
        }
        // A locked Keychain must not prompt again for every request.
        if let Some(at) = state.failed {
            ensure!(at.elapsed() > Duration::from_secs(30), UNREADABLE);
        }
        let (vault, read) = (self.vault.clone(), self.loaded.clone());
        tokio::task::spawn_blocking(move || {
            let loaded = vault.load().and_then(|data| match data {
                Some(data) => serde_json::from_slice(&data).map_err(|_| anyhow!(UNREADABLE)),
                None => Ok(BTreeMap::new()),
            });
            match loaded {
                Ok(records) => {
                    state.records = records;
                    read.store(true, Ordering::Relaxed);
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

    /// For requests. Most servers need no sign-in, so a prompt for the first
    /// Keychain read holds one up for a few seconds only. Reading goes on in
    /// the background. None means that the records were never read.
    async fn glance(&self) -> Option<OwnedMutexGuard<State>> {
        if !self.loaded.load(Ordering::Relaxed) {
            let patience = if self.slow.load(Ordering::Relaxed) {
                Duration::from_millis(50)
            } else {
                Duration::from_secs(3)
            };
            match timeout(patience, self.state()).await {
                Ok(state) => return state.ok(),
                Err(_) => self.slow.store(true, Ordering::Relaxed),
            }
            if !self.loaded.load(Ordering::Relaxed) {
                return None;
            }
        }
        // Another server's sign-in is being stored. Going on without this
        // one's would run a call as nobody.
        self.state().await.ok()
    }

    /// Wait until every token already issued is stored. No new renewal starts
    /// while the result is held. A sign-in that the Keychain did not take
    /// earlier gets one more try.
    pub async fn settle(&self) -> impl Drop + use<> {
        let settled = self.storing.clone().write_owned().await;
        if self.loaded.load(Ordering::Relaxed) {
            let _ = timeout(Duration::from_secs(3), async {
                let state = self.state.clone().lock_owned().await;
                if state.unsaved.is_some_and(|unsaved| unsaved.next.is_some()) {
                    let _ = self.store(state).await;
                }
            })
            .await;
        }
        settled
    }

    /// Let go of the state after a request. If a renewed sign-in still has to
    /// reach the Keychain and it is time to try again, do that in the
    /// background first.
    fn release(&self, state: OwnedMutexGuard<State>) {
        let due = |unsaved: Unsaved| unsaved.next.is_some_and(|at| at <= Instant::now());
        if state.unsaved.is_some_and(due) {
            drop(self.store(state));
        }
    }

    fn store(&self, mut state: OwnedMutexGuard<State>) -> JoinHandle<()> {
        let vault = self.vault.clone();
        tokio::task::spawn_blocking(move || {
            let saved = write(&*vault, &state.records);
            state.wrote(&saved, Change::Renewal);
        })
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
            let saved = write(&*owner.vault, &records);
            state.wrote(&saved, change);
            // A renewed token replaces one that no longer works. Keep it for
            // this session even if the Keychain refused it.
            if saved.is_ok() || change == Change::Renewal {
                state.records = records;
            }
            if saved.is_ok() && change == Change::Account {
                state.refusals.retain(|(server, _), _| *server != name);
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
        // Nothing to show is no reason for a Keychain prompt.
        if servers.is_empty() && !self.loaded.load(Ordering::Relaxed) {
            return Ok(json!({"servers":[]}));
        }
        let state = self.state().await?;
        let mut rows = vec![];
        for (name, server) in &servers {
            let record = state.records.get(name);
            let (host, status) = match &urls[name] {
                Err(_) => (None, "unavailable"),
                Ok(url) => {
                    let current = record.filter(|record| record.url == url.as_str());
                    let refusal = state.refusals.get(&(name.clone(), url.to_string()));
                    let works = |tokens: &Tokens| {
                        refusal.is_none_or(|refusal| {
                            refusal.scope.is_none()
                                && refusal.token.as_ref() != Some(&tokens.access)
                        })
                    };
                    let status = if server.own_authorization() {
                        "header"
                    } else {
                        match current {
                            Some(record) if record.tokens.as_ref().is_some_and(works) => {
                                "signed_in"
                            }
                            Some(_) => "expired",
                            None if refusal.is_some() => "required",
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
        let mut status = json!({"servers":rows});
        if state.unsaved.is_some() {
            status["warning"] = json!(
                "A renewed sign-in could not be saved in Keychain. It works until Helix stops. Allow Helix to use its Keychain item, or you may have to sign in again."
            );
        }
        self.release(state);
        Ok(status)
    }

    /// Runs the authorization code flow in the owner's browser. The caller
    /// closes the server's sessions, then revokes the returned sign-in.
    pub async fn login(
        self: &Arc<Self>,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Retired> {
        let turn = self
            .login
            .clone()
            .try_lock_owned()
            .map_err(|_| anyhow!("Another MCP sign-in is in progress."))?;
        let approval = tokio::select! {
            biased;
            approval = self.approval(name) => approval?,
            _ = cancel.cancelled() => bail!("Sign-in cancelled."),
        };
        // The owner approved and the server may issue tokens from here on.
        // Finish, so that none of them is left without a place in Settings.
        let (owner, name) = (self.clone(), name.to_owned());
        tokio::spawn(async move {
            let _turn = turn;
            let _storing = owner.storing.read().await;
            owner.exchange(&name, approval).await
        })
        .await?
    }

    async fn approval(&self, name: &str) -> Result<Approval> {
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
                .get(&(name.to_owned(), url.to_string()))
                .and_then(|refusal| refusal.scope.clone());
            (state.records.get(name).cloned(), refused)
        };
        let advertised = challenge.as_ref().and_then(|c| c.metadata.as_deref());
        let (resource, supported, issuer) =
            timeout(Duration::from_secs(45), discover(&url, advertised))
                .await
                .with_context(|| format!("{name} took too long to say where to sign in."))??;
        let Some(issuer) = issuer else {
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
        Ok(Approval {
            record: Record {
                url: url.into(),
                resource,
                issuer: issuer.issuer,
                token_endpoint: issuer.token_endpoint,
                revocation_endpoint: issuer.revocation_endpoint,
                registration,
                scope,
                tokens: None,
            },
            code,
            verifier,
            redirect,
        })
    }

    async fn exchange(self: &Arc<Self>, name: &str, approval: Approval) -> Result<Retired> {
        let mut record = approval.record;
        let tokens = protocol::tokens(
            &record.token_endpoint,
            &record.registration,
            &[
                ("grant_type", "authorization_code"),
                ("code", &approval.code),
                ("code_verifier", &approval.verifier),
                ("redirect_uri", &approval.redirect),
                ("resource", &record.resource),
            ],
        )
        .await?;
        record.tokens = Some(tokens);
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
        let _storing = self.storing.read().await;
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
        cause: Cause,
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
        let mut turn = turn.lock().await;
        let _storing = self.storing.read().await;
        let mut record = {
            let state = self.state().await?;
            access.check()?;
            // They share its failure too, instead of each trying in turn.
            if let Some(failed) = &*turn
                && failed.token == rejected
                && failed.at.elapsed() < Duration::from_secs(5)
            {
                bail!(failed.error.clone());
            }
            let Some(record) = state.records.get(name).filter(|record| record.url == url) else {
                bail!(access.missing());
            };
            // Renewing did not help with this token before. Once it expires,
            // a new one is due in any case.
            let futile = |tokens: &Tokens| {
                cause == Cause::Refusal
                    && !past(tokens.expires)
                    && state
                        .refusals
                        .get(&(name.clone(), url.clone()))
                        .is_some_and(|refusal| refusal.token.as_ref() == Some(&rejected))
            };
            match &record.tokens {
                Some(tokens) if tokens.access != rejected => return Ok(tokens.access.clone()),
                Some(tokens) if !futile(tokens) => record.clone(),
                _ => bail!(access.missing()),
            }
        };
        let old = record.tokens.take();
        let expired = old.as_ref().is_some_and(|tokens| past(tokens.expires));
        let refresh = old.and_then(|tokens| tokens.refresh);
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
            Err(failure) => {
                let definite = matches!(failure, Failure::Refused(_));
                let mut error = format!(
                    "Could not renew the sign-in for {name}. {}",
                    anyhow::Error::from(failure)
                );
                // The old token is of no use either. Offer a new sign-in.
                if definite && (expired || cause == Cause::Refusal) {
                    error = format!("{error} {}", access.missing());
                    let mut state = self.state().await?;
                    access.check()?;
                    state.refusal(name, &url).token = Some(rejected.clone());
                }
                *turn = Some(Failed {
                    token: rejected,
                    at: Instant::now(),
                    error: error.clone(),
                });
                bail!(error);
            }
        };
        let state = self.state().await?;
        if let Err(changed) = access.check() {
            // The owner signed out meanwhile. The new token must not outlive
            // that. If the owner signed in again with the same client, some
            // servers would end the new sign-in with it.
            let shared = state.records.get(name).is_some_and(|current| {
                current.issuer == record.issuer && current.registration.id == record.registration.id
            });
            drop(state);
            if !shared {
                let _ = Retired(Some(record)).revoke().await;
            }
            return Err(changed);
        }
        self.save(state, name, Some(record), Change::Renewal)
            .await?;
        result
    }
}

fn write(vault: &dyn Vault, records: &BTreeMap<String, Record>) -> Result<()> {
    let data = serde_json::to_vec(records)?;
    vault.save((!records.is_empty()).then_some(data.as_slice()))
}

impl State {
    /// Every write holds all records, so one that works makes up for others.
    fn wrote(&mut self, saved: &Result<()>, change: Change) {
        match saved {
            Ok(()) => self.unsaved = None,
            Err(error) if change == Change::Renewal => {
                // Try with the next request, then less and less often.
                let wait = self.unsaved.map_or(Duration::ZERO, |unsaved| {
                    (unsaved.wait * 2).clamp(Duration::from_secs(60), Duration::from_secs(3600))
                });
                let denied = error.downcast_ref::<Denied>().is_some();
                self.unsaved = Some(Unsaved {
                    next: (!denied).then(|| Instant::now() + wait),
                    wait,
                });
            }
            // Memory did not change either. The owner sees the error.
            Err(_) => (),
        }
    }

    fn refusal(&mut self, name: &str, url: &str) -> &mut Refusal {
        self.refusals
            .entry((name.to_owned(), url.to_owned()))
            .or_default()
    }

    fn token(&self, name: &str, url: &str) -> Option<&Tokens> {
        self.records
            .get(name)
            .filter(|record| record.url == url)
            .and_then(|record| record.tokens.as_ref())
    }
}

/// What the browser returned, ready to exchange for tokens.
struct Approval {
    record: Record,
    code: String,
    verifier: String,
    redirect: String,
}

fn past(time: Option<u64>) -> bool {
    time.is_some_and(|at| at <= now())
}

/// The resource to name, its scopes and the first usable authorization server.
async fn discover(
    url: &Url,
    advertised: Option<&str>,
) -> Result<(String, Vec<String>, Option<Issuer>)> {
    let (resource, mut issuers, supported) = match protocol::resource(url, advertised).await? {
        Some(found) => (
            found.resource,
            found.authorization_servers,
            found.scopes_supported,
        ),
        None => (protocol::canonical(url), vec![], vec![]),
    };
    // Protocol 2025-03-26 has no resource metadata. There the server's
    // origin is the authorization server.
    let origin = url.origin().ascii_serialization();
    if issuers.is_empty() {
        issuers = vec![origin.clone(), format!("{origin}/")];
    }
    let mut problem = None;
    for address in issuers.iter().take(3) {
        match protocol::issuer(address, url).await {
            Ok(Some(issuer)) => return Ok((resource, supported, Some(issuer))),
            Ok(None) => (),
            Err(error) => problem = Some(error),
        }
    }
    problem.map_or(Ok((resource, supported, None)), Err)
}

#[derive(Clone, Copy, PartialEq)]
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

pub(crate) enum Credential {
    Token(String),
    /// The owner is not signed in at this address.
    Missing,
    /// The Keychain was never read, so nobody knows.
    Unread,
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
    pub async fn token(&self, url: &Url) -> Result<Credential> {
        // Without the Keychain go on as if signed out. Most servers need no
        // sign-in, and `required` reports the problem for one that does.
        let Some(state) = self.owner.glance().await else {
            return Ok(Credential::Unread);
        };
        self.check()?;
        let tokens = state.token(&self.name, url.as_str()).cloned();
        self.owner.release(state);
        let Some(tokens) = tokens else {
            return Ok(Credential::Missing);
        };
        if tokens.refresh.is_none() || !past(tokens.renew) {
            return Ok(Credential::Token(tokens.access));
        }
        match self.spawn(url, &tokens.access, Cause::Expiry).await {
            Err(_) if !past(tokens.expires) => Ok(Credential::Token(tokens.access)),
            result => result.map(Credential::Token),
        }
    }

    /// A replacement for a token that the server refused.
    pub async fn renew(&self, url: &Url, rejected: &str) -> Result<String> {
        self.spawn(url, rejected, Cause::Refusal).await
    }

    /// Finishes on its own once started. A cancelled call must not lose the
    /// answer, because the old refresh token may already be spent.
    async fn spawn(&self, url: &Url, rejected: &str, cause: Cause) -> Result<String> {
        let (owner, access) = (self.owner.clone(), self.clone());
        tokio::spawn(owner.renew(access, url.to_string(), rejected.to_owned(), cause)).await?
    }

    /// The server ran a request. It has no complaint about this token, or
    /// about having none.
    pub fn accepted(&self, url: &Url, token: Option<&str>) {
        // A busy state means another request is close behind. Do not wait.
        if let Ok(mut state) = self.owner.state.try_lock()
            && !state.refusals.is_empty()
            && self.check().is_ok()
        {
            let refusal = state.refusal(&self.name, url.as_str());
            refusal.required = false;
            if refusal.token.as_deref() == token {
                refusal.token = None;
            }
            state
                .refusals
                .retain(|_, r| r.required || r.token.is_some() || r.scope.is_some());
        }
    }

    /// Whether the owner ever signed in at this address.
    pub async fn known(&self, url: &Url) -> bool {
        self.owner.glance().await.is_some_and(|state| {
            state
                .records
                .get(&self.name)
                .is_some_and(|record| record.url == url.as_str())
        })
    }

    /// The server wants a sign-in and there is none to send.
    pub async fn required(&self, url: &Url) -> anyhow::Error {
        let Some(mut state) = self.owner.glance().await else {
            return anyhow!(
                "{UNREADABLE} Allow Helix to use its Keychain item if macOS asks, then try again."
            );
        };
        if self.check().is_ok() {
            state.refusal(&self.name, url.as_str()).required = true;
        }
        anyhow!(self.missing())
    }

    /// A token fresh from the authorization server was refused as well.
    pub async fn refused(&self, url: &Url, token: &str) -> anyhow::Error {
        if let Some(mut state) = self.owner.glance().await
            && self.check().is_ok()
        {
            let current = state.token(&self.name, url.as_str());
            if current.is_some_and(|tokens| tokens.access != token) {
                return anyhow!(
                    "The sign-in for {} was renewed during this request. The server refused the request. Try again.",
                    self.name
                );
            }
            state.refusal(&self.name, url.as_str()).token = Some(token.to_owned());
        }
        anyhow!(
            "{} did not accept the renewed sign-in. {}",
            self.name,
            self.missing()
        )
    }

    pub async fn insufficient(&self, url: &Url, scope: Option<String>) -> anyhow::Error {
        if let Some(mut state) = self.owner.glance().await
            && self.check().is_ok()
        {
            state.refusal(&self.name, url.as_str()).scope = Some(scope.unwrap_or_default());
        }
        anyhow!(
            "{} needs more access for this request. The owner can sign in again under Settings → Overview → MCP servers.",
            self.name
        )
    }
}

#[cfg(test)]
pub(super) fn check_fuzzed_options(server: &Server, port: u64, rng: &mut crate::fuzz::Rng) {
    use reqwest::header::{HeaderMap, HeaderValue, WWW_AUTHENTICATE};
    let options = Options::read(server);
    if let Ok(port) = u16::try_from(port) {
        let options = options.unwrap();
        assert_eq!(options.callback_port, Some(port));
        assert_eq!(scopes(options.scope.as_deref()), ["read", "list"]);
    } else {
        assert!(options.is_err());
    }

    let raw = br#"Basic realm="a,b", Bearer error="insufficient_scope", scope="read list""#;
    let bytes = rng.mutate(raw);
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_bytes(&bytes) {
        headers.insert(WWW_AUTHENTICATE, value);
    }
    let parsed = challenge(&headers);
    if bytes == raw {
        let parsed = parsed.unwrap();
        assert!(parsed.insufficient);
        assert_eq!(parsed.scope.as_deref(), Some("read list"));
    }
}

#[cfg(test)]
#[tokio::test]
async fn sign_out_still_cancels_existing_sessions_after_a_registry_panic() -> Result<()> {
    let root = tempfile::tempdir()?;
    let owner = SignIns::with(root.path(), Arc::new(Memory::default()), |_| {
        bail!("Unexpected browser request")
    });
    let previous = owner.access("reports");
    let epochs = &owner.epochs;
    let interrupted = std::panic::catch_unwind(|| {
        let _guard = epochs.lock().unwrap();
        panic!("Interrupted registry update");
    });
    assert!(interrupted.is_err());

    let _ = owner.logout("reports").await?;
    assert!(previous.epoch().is_cancelled());
    assert!(!owner.access("reports").epoch().is_cancelled());
    Ok(())
}
