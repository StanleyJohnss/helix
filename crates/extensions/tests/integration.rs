//! Loopback OAuth and local MCP fixtures. No Keychain or external services.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
};

use anyhow::Result;
use helix_extensions::{
    Pool, SignIns, catalog, execute,
    oauth::{Denied, Memory, Vault},
};
use serde_json::{Value, json};
use tokio::{
    sync::Semaphore,
    time::{Duration, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

#[path = "fixtures/oauth.rs"]
mod fixture;
use fixture::Server;

struct Owner {
    _temp: tempfile::TempDir,
    root: PathBuf,
    cwd: PathBuf,
    vault: Arc<Memory>,
    sign_ins: Arc<SignIns>,
    pool: Pool,
}

impl Owner {
    fn new(server: Value) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("data");
        let cwd = temp.path().join("project");
        fs::create_dir_all(root.join("extensions"))?;
        fs::create_dir_all(&cwd)?;
        let vault = Arc::new(Memory::default());
        let owner = Self {
            sign_ins: start(&root, &vault),
            _temp: temp,
            root,
            cwd,
            vault,
            pool: Pool::default(),
        };
        owner.configure(server)?;
        Ok(owner)
    }

    fn configure(&self, server: Value) -> Result<()> {
        let config = json!({"mcpServers":{"files":server}});
        fs::write(self.root.join("extensions/mcp.json"), config.to_string())?;
        Ok(())
    }

    /// Everything Helix keeps in memory is gone, the Keychain is not.
    fn restart(&mut self) {
        self.sign_ins = start(&self.root, &self.vault);
        self.pool = Pool::default();
    }

    fn request(
        &mut self,
        run: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let sessions = self.pool.for_run(run, &self.root, &self.cwd);
        let sign_ins = self.sign_ins.clone();
        let log = self.root.join("unused");
        async move {
            sessions
                .execute_signed_in(args, cancel, &log, &Semaphore::new(1), &sign_ins)
                .await
        }
    }

    fn call(&mut self, run: &str) -> impl Future<Output = Result<Value>> + Send + use<> {
        self.request(run, call("files"), CancellationToken::new())
    }

    async fn sign_in(&mut self) -> Result<Option<bool>> {
        let retired = self
            .sign_ins
            .login("files", &CancellationToken::new())
            .await?;
        self.pool.release_server("files").await;
        Ok(retired.revoke().await)
    }

    async fn sign_out(&mut self) -> Result<Option<bool>> {
        let retired = self.sign_ins.logout("files").await?;
        self.pool.release_server("files").await;
        Ok(retired.revoke().await)
    }

    async fn state(&self) -> Result<String> {
        let status = self.sign_ins.status().await?;
        Ok(status["servers"][0]["state"]
            .as_str()
            .unwrap_or_default()
            .into())
    }

    fn stored(&self) -> String {
        let data = self.vault.load().unwrap().unwrap_or_default();
        String::from_utf8(data).unwrap()
    }
}

fn start(root: &std::path::Path, vault: &Arc<Memory>) -> Arc<SignIns> {
    SignIns::with(root, vault.clone(), |page| fixture::approve(page.as_str()))
}

fn call(server: &str) -> Value {
    json!({"op":"call","server":server,"tool":"save"})
}

fn http(url: String) -> Value {
    json!({"url":url})
}

fn text<T>(result: Result<T>) -> String {
    format!("{:#}", result.err().expect("Expected an error"))
}

#[tokio::test]
async fn the_owner_signs_in_once_and_stays_signed_in() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    assert_eq!(owner.state().await?, "signed_out");
    let error = text(owner.call("run").await);
    assert!(error.contains("sign in under Settings"), "{error}");
    assert_eq!(owner.state().await?, "required");
    assert!(server.seen("/token").is_empty() && server.seen("/meta").is_empty());

    owner.sign_in().await?;
    assert_eq!(owner.state().await?, "signed_in");
    let registration: Value = serde_json::from_str(&server.seen("/register")[0].body)?;
    let page = server.seen("/authorize")[0].clone();
    let exchange = server.seen("/token")[0].clone();
    let redirect = page.field("redirect_uri").unwrap();
    assert!(redirect.starts_with("http://127.0.0.1:") && redirect.ends_with("/callback"));
    assert_eq!(registration["redirect_uris"], json!([redirect]));
    assert_eq!(registration["application_type"], "native");
    assert_eq!(page.field("code_challenge_method").unwrap(), "S256");
    assert_eq!(page.field("scope").unwrap(), "files:read offline_access");
    for request in [&page, &exchange] {
        assert_eq!(request.field("resource").unwrap(), server.url());
        assert_eq!(request.field("client_id").unwrap(), "client-1");
    }

    let output = owner.call("run").await?;
    assert_eq!(output["text"], json!(["Saved"]));
    owner.restart();
    let again = owner.call("run").await?;
    let catalog = owner
        .request("run", json!({"op":"catalog"}), CancellationToken::new())
        .await?;
    assert_eq!(owner.state().await?, "signed_in");
    assert_eq!(server.grants("authorization_code"), 1);
    assert_eq!(server.executed(), 2);
    let status = owner.sign_ins.status().await?;
    for shown in [output, again, catalog, status] {
        assert!(!shown.to_string().contains("secret"), "{shown}");
    }
    // Nothing reaches the disk.
    for entry in fs::read_dir(&owner.root)?.chain(fs::read_dir(owner.root.join("extensions"))?) {
        let path = entry?.path();
        if path.is_file() {
            assert!(!fs::read_to_string(path)?.contains("secret"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn concurrent_calls_share_one_renewal_and_each_runs_once() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    owner.sign_in().await?;
    // Open the sessions first, so that every tools/list is refused at once.
    let runs = ["a", "b", "c", "d"];
    for run in runs {
        owner.call(run).await?;
    }
    server.expire();
    let calls: Vec<_> = runs.map(|run| tokio::spawn(owner.call(run))).into();
    for call in calls {
        call.await??;
    }
    assert_eq!(server.grants("refresh_token"), 1);
    assert_eq!(server.executed(), 8);
    let refresh = &server.seen("/token")[1];
    assert_eq!(refresh.field("resource").unwrap(), server.url());

    // An announced expiry is renewed before the request, without a refusal.
    server.change(|b| b.expires_in = 0);
    server.expire();
    owner.call("a").await?;
    server.change(|b| b.expires_in = 3600);
    server.forget();
    let calls: Vec<_> = runs.map(|run| tokio::spawn(owner.call(run))).into();
    for call in calls {
        call.await??;
    }
    assert_eq!(server.grants("refresh_token"), 1);
    // A short life alone does not mean a renewal for every request.
    server.change(|b| b.expires_in = 30);
    server.expire();
    owner.call("a").await?;
    server.forget();
    owner.call("a").await?;
    assert_eq!(server.grants("refresh_token"), 0);
    // The rotated refresh token was stored for the next start.
    owner.restart();
    server.expire();
    owner.call("a").await?;
    Ok(())
}

#[tokio::test]
async fn a_rejected_renewal_ends_the_sign_in_without_retries() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    owner.sign_in().await?;
    owner.call("run").await?;
    server.expire();
    server.change(|b| b.refuse_refresh = Some(("400 Bad Request", "invalid_grant")));
    for _ in 0..3 {
        let error = text(owner.call("run").await);
        assert!(error.contains("sign in under Settings"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }
    assert_eq!(server.grants("refresh_token"), 1);
    assert_eq!(server.executed(), 1);
    owner.restart();
    assert_eq!(owner.state().await?, "expired");

    // Renewed, and the server refuses the new token too.
    server.change(|b| b.refuse_refresh = None);
    owner.sign_in().await?;
    server.forget();
    server.change(|b| b.refuse_access = true);
    for _ in 0..3 {
        assert!(text(owner.call("run").await).contains("sign in"));
    }
    assert_eq!(server.grants("refresh_token"), 1);
    assert_eq!(owner.state().await?, "expired");

    // The trouble passes. The same token works and the sign-in is healthy.
    server.change(|b| b.refuse_access = false);
    owner.call("run").await?;
    assert_eq!(owner.state().await?, "signed_in");
    server.expire();
    owner.call("run").await?;
    assert_eq!(server.grants("refresh_token"), 2);
    Ok(())
}

/// A Keychain that refuses the next writes.
struct Faulty {
    memory: Arc<Memory>,
    failures: AtomicUsize,
    denied: bool,
    writes: AtomicUsize,
}

impl Vault for Faulty {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        self.memory.load()
    }

    fn save(&self, data: Option<&[u8]>) -> Result<()> {
        self.writes.fetch_add(1, SeqCst);
        let fails = self
            .failures
            .try_update(SeqCst, SeqCst, |left| left.checked_sub(1));
        match fails {
            Ok(_) if self.denied => Err(anyhow::Error::new(Denied).context("Not saved")),
            Ok(_) => anyhow::bail!("Locked"),
            Err(_) => self.memory.save(data),
        }
    }
}

#[tokio::test]
async fn a_renewal_the_keychain_did_not_take_is_stored_later() -> Result<()> {
    // Failed writes, denied by the owner, writes after three calls and after
    // the service stopped, whether the renewed sign-in is stored then.
    for (failures, denied, called, settled, stored) in [
        (1, false, 2, 2, true),
        (2, false, 2, 3, true),
        (9, true, 1, 1, false),
    ] {
        let server = Server::start().await?;
        let mut owner = Owner::new(http(server.url()))?;
        owner.sign_in().await?;
        server.expire();
        let vault = Arc::new(Faulty {
            memory: owner.vault.clone(),
            failures: failures.into(),
            denied,
            writes: 0.into(),
        });
        owner.sign_ins = SignIns::with(&owner.root, vault.clone(), |_| Ok(()));
        for _ in 0..3 {
            owner.call("run").await?;
        }
        assert_eq!(owner.state().await?, "signed_in");
        assert_eq!(vault.writes.load(SeqCst), called);
        let warned = !owner.sign_ins.status().await?["warning"].is_null();
        assert_eq!(warned, failures > 1);
        drop(owner.sign_ins.settle().await);
        assert_eq!(vault.writes.load(SeqCst), settled);
        assert_eq!(owner.stored().contains("refresh-secret-2"), stored);
        let warned = !owner.sign_ins.status().await?["warning"].is_null();
        assert_eq!(warned, !stored);

        // The next start needs the rotated refresh token.
        owner.restart();
        server.expire();
        assert_eq!(owner.call("run").await.is_ok(), stored);
    }
    Ok(())
}

#[tokio::test]
async fn sign_out_ends_sessions_and_the_call_in_progress() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(json!({"url":server.url(),"persistent":true}))?;
    owner.sign_in().await?;
    owner.call("run").await?;
    server.change(|b| b.hold_call = true);
    let pending = tokio::spawn(owner.call("run"));
    server.calling.notified().await;
    server.calling.notified().await;

    let revoked = timeout(Duration::from_secs(3), owner.sign_out()).await??;
    assert_eq!(revoked, Some(true));
    let error = text(pending.await?);
    assert!(error.contains("Check its outcome"), "{error}");
    assert_eq!(server.executed(), 2, "The interrupted call must not repeat");
    assert_eq!(
        server.seen("/revoke")[0].field("token").unwrap(),
        "refresh-secret-1"
    );
    assert!(!server.accepts("access-secret-1") && !owner.stored().contains("secret"));
    assert_eq!(owner.state().await?, "signed_out");

    server.forget();
    server.change(|b| b.hold_call = false);
    assert!(owner.call("run").await.is_err());
    let after = server.seen("/mcp");
    // A new session: it negotiates again, without the old token.
    assert_eq!(after[0].rpc().as_deref(), Some("server/discover"));
    assert!(after.iter().all(|s| !s.headers.contains("authorization")));

    // Another account replaces the first one everywhere.
    owner.sign_in().await?;
    owner.call("run").await?;
    assert_eq!(owner.sign_in().await?, Some(true));
    server.forget();
    owner.call("run").await?;
    let calls = server.seen("/mcp");
    assert_eq!(calls[0].rpc().as_deref(), Some("server/discover"));
    assert!(calls.iter().all(|s| s.headers.contains("access-secret-3")));
    Ok(())
}

#[tokio::test]
async fn a_token_goes_only_to_the_address_it_was_issued_for() -> Result<()> {
    let server = Server::start().await?;
    let other = Server::start().await?;
    other.change(|b| b.protected = false);
    let mut owner = Owner::new(http(server.url()))?;
    owner.sign_in().await?;
    owner.call("run").await?;

    // The same name now points elsewhere, also on the same host.
    owner.configure(http(other.url()))?;
    owner.call("run").await?;
    owner.configure(http(format!("{}?team=2", server.url())))?;
    server.forget();
    assert!(owner.call("run").await.is_err());
    assert_eq!(owner.state().await?, "required");

    // A project uses the same address under its own name, or the same name.
    owner.configure(http(server.url()))?;
    fs::write(
        owner.cwd.join(".mcp.json"),
        json!({"mcpServers":{"copy":{"url":server.url()},"files":{"url":other.url()}}}).to_string(),
    )?;
    let error = text(
        owner
            .request("run", call("copy"), CancellationToken::new())
            .await,
    );
    assert!(error.contains("project server"), "{error}");
    assert!(
        owner
            .sign_ins
            .login("copy", &CancellationToken::new())
            .await
            .is_err()
    );
    for request in server.seen("/mcp").iter().chain(&other.seen("/mcp")) {
        assert!(!request.headers.contains("authorization"));
    }
    owner.call("run").await?;

    // A signed-in request follows no redirect. This one would repeat the call.
    other.forget();
    server.change(|b| b.redirect = Some(other.url()));
    let error = text(owner.call("run").await);
    assert!(error.contains("redirects"), "{error}");
    assert!(other.seen("/mcp").is_empty());
    server.change(|b| b.redirect = None);

    // The owner's own header wins.
    owner.configure(json!({"url":server.url(),"headers":{"authorization":"Bearer mine"}}))?;
    server.forget();
    let error = text(owner.call("run").await);
    assert!(
        error.contains("401") && !error.contains("Settings"),
        "{error}"
    );
    assert_eq!(owner.state().await?, "header");
    let requests = server.seen("/mcp");
    assert!(
        requests
            .iter()
            .all(|s| s.headers.contains("authorization: Bearer mine\r\n"))
    );
    assert!(server.seen("/token").is_empty());
    assert!(text(owner.sign_in().await).contains("Authorization header"));
    Ok(())
}

#[tokio::test]
async fn a_call_with_an_unknown_outcome_is_never_repeated() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    owner.sign_in().await?;
    owner.call("run").await?;
    server.change(|b| b.drop_call = true);
    server.forget();
    assert!(owner.call("run").await.is_err());
    let arrived = |server: &Server| {
        let requests = server.seen("/mcp");
        requests
            .iter()
            .filter(|s| s.rpc().as_deref() == Some("tools/call"))
            .count()
    };
    assert_eq!(arrived(&server), 1);
    assert_eq!(server.grants("refresh_token"), 0);
    Ok(())
}

#[tokio::test]
async fn sign_in_stops_at_details_that_do_not_match() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    let reset = |b: &mut fixture::Behavior| *b = fixture::Behavior::default();
    type Edit = fn(&mut fixture::Behavior);
    let cases: [(Edit, &str, usize); 5] = [
        (
            |b| b.resource = Some("https://other.example/mcp".into()),
            "different address",
            0,
        ),
        (
            |b| b.issuer = Some("https://other.example".into()),
            "different issuer",
            0,
        ),
        (|b| b.pkce = false, "PKCE", 0),
        (|b| b.registration = false, "oauth.client_id", 0),
        (
            |b| b.iss = Some("https://other.example".into()),
            "different authorization server",
            1,
        ),
    ];
    for (edit, message, pages) in cases {
        server.forget();
        server.change(edit);
        let error = text(owner.sign_in().await);
        assert!(error.contains(message), "{error}");
        assert_eq!(server.seen("/authorize").len(), pages, "{message}");
        assert!(server.seen("/token").is_empty(), "{message}");
        server.change(reset);
    }
    assert!(owner.stored().is_empty());

    // A long list of authorization servers does not mean a long wait.
    let mut many: Vec<_> = (1..9).map(|n| format!("{}/{n}", server.origin)).collect();
    many.push(server.origin.clone());
    server.change(|b| b.authorization_servers = Some(many));
    assert!(text(owner.sign_in().await).contains("does not say where"));
    let asked = |n| {
        server
            .seen(&format!("/.well-known/oauth-authorization-server/{n}"))
            .len()
    };
    assert_eq!((asked(1), asked(3), asked(4)), (1, 1, 0));
    server.change(reset);

    server.change(|b| b.protected = false);
    assert!(text(owner.sign_in().await).contains("works without sign-in"));
    Ok(())
}

#[tokio::test]
async fn a_new_sign_in_reads_the_tool_list_again() -> Result<()> {
    let server = Server::start().await?;
    let mut owner = Owner::new(http(server.url()))?;
    let lists = || {
        let requests = server.seen("/mcp");
        let methods = requests.iter().filter_map(|request| request.rpc());
        methods.filter(|method| method == "tools/list").count()
    };
    owner.sign_in().await?;
    server.forget();
    owner.call("run").await?;
    owner.call("run").await?;
    assert_eq!(lists(), 1);
    owner.sign_out().await?;
    owner.sign_in().await?;
    server.forget();
    owner.call("run").await?;
    assert_eq!(lists(), 1);
    Ok(())
}

struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
    cwd: PathBuf,
    slots: Semaphore,
}

impl Project {
    fn new(mut options: Value) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let root = dir.join("private");
        let cwd = dir.join("project");
        fs::create_dir_all(root.join("extensions"))?;
        fs::create_dir(&cwd)?;
        fs::write(root.join("fixture"), include_bytes!("fixtures/report-mcp"))?;
        options["command"] = json!("/bin/sh");
        options["args"] = json!([root.join("fixture"), "persistent"]);
        options["persistent"] = json!(true);
        fs::write(
            root.join("extensions/mcp.json"),
            serde_json::to_vec(&json!({"mcpServers":{"test":options}}))?,
        )?;
        Ok(Self {
            _temp: temp,
            root,
            cwd,
            slots: Semaphore::new(1),
        })
    }

    async fn call(&self, pool: &mut Pool, run: &str, cwd: &Path, count: u64) -> Result<String> {
        let logs = tempfile::tempdir_in(&self.root)?;
        let spool = logs.path().join("stderr");
        let result = pool
            .for_run(run, &self.root, cwd)
            .execute(
                json!({"op":"call","server":"test","tool":"status"}),
                CancellationToken::new(),
                &spool,
                &self.slots,
            )
            .await?;
        assert_eq!(self.slots.available_permits(), 1);
        assert_eq!(result["stderr"], format!("Call {count}\n"));
        assert_eq!(result["stderr"], fs::read_to_string(spool)?);
        Ok(result["text"][0].as_str().unwrap().to_owned())
    }
}

async fn wait_for_file(path: &Path) -> Result<String> {
    Ok(timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(value) = fs::read_to_string(path)
                && !value.is_empty()
            {
                return value;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?)
}

#[tokio::test]
async fn cancelling_a_run_preserves_a_responsive_server_without_replaying_the_call() -> Result<()> {
    let p = Project::new(json!({}))?;
    let mut pool = Pool::default();
    let pid = p.call(&mut pool, "a", &p.cwd, 1).await?;
    let session = pool.for_run("a", &p.root, &p.cwd);
    let args = json!({"op":"call","server":"test","tool":"status","arguments":{"wait":"reply"}});
    let log = p.root.join("waiting");
    // Use independent command budgets so only the project's server lock
    // can prevent another run from entering the same process concurrently.
    let background = Semaphore::new(1);
    let request = session.execute(args, CancellationToken::new(), &log, &background);
    let interrupt = async {
        let waiting = wait_for_file(&p.cwd.join("waiting.txt")).await?;
        pool.release("a");
        let next = p.call(&mut pool, "b", &p.cwd, 3).await?;
        Ok::<_, anyhow::Error>((waiting, next))
    };
    let (result, queued) = timeout(Duration::from_secs(5), async {
        tokio::join!(request, interrupt)
    })
    .await?;
    let (waiting, next) = queued?;
    assert_eq!(background.available_permits(), 1);
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert_eq!(fs::read_to_string(log)?, "Call 2\n");
    let event: Value = serde_json::from_str(&fs::read_to_string(p.cwd.join("cancellations.txt"))?)?;
    assert_eq!(event["params"]["requestId"], waiting.trim().parse::<u64>()?);
    assert_eq!(next, pid);
    pool.shutdown().await;
    assert_eq!(
        fs::read_to_string(p.cwd.join("calls.txt"))?,
        format!("{pid}\n{pid}\n{next}\n")
    );
    Ok(())
}

#[tokio::test]
async fn closing_a_server_reaps_its_process_group_even_if_the_leader_exits_on_eof() -> Result<()> {
    let p = Project::new(json!({"env":{"HELIX_MCP_TEST_HELPER":"1"}}))?;
    let mut pool = Pool::default();
    p.call(&mut pool, "a", &p.cwd, 1).await?;
    let helper: libc::pid_t = fs::read_to_string(p.cwd.join("helper.pid"))?
        .trim()
        .parse()?;
    pool.shutdown().await;
    timeout(Duration::from_secs(1), async {
        // SAFETY: signal zero checks existence without sending a signal.
        while unsafe { libc::kill(helper, 0) } == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_skill_resource_is_bound_to_the_reviewed_version() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().join("project");
    fs::create_dir(&cwd)?;
    let root = temp.path().join("private");
    let skill = root.join("extensions/skills/check-report");
    fs::create_dir_all(skill.join("references"))?;
    let source = include_str!("fixtures/check-report/SKILL.md");
    fs::write(skill.join("SKILL.md"), source)?;
    fs::write(
        skill.join("references/checklist.md"),
        include_str!("fixtures/check-report/references/checklist.md"),
    )?;
    let listing = catalog(&root, &cwd)?;
    let request = json!({
        "op":"skill", "name":"check-report", "version":listing["skills"][0]["version"],
        "path":"references/checklist.md"
    });
    let read = || execute(&root, &cwd, request.clone(), CancellationToken::new());
    assert!(read().await?["text"].as_str().unwrap().contains("timezone"));
    fs::write(skill.join("SKILL.md"), format!("{source}\nUpdated"))?;
    assert!(read().await.unwrap_err().to_string().contains("changed"));
    Ok(())
}
