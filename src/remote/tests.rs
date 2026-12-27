use super::*;
use std::os::unix::fs::PermissionsExt;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

async fn local(app: &App, command: &str, args: Value) -> Result<Value> {
    commands::handle(app, command, &args, &uuid()).await
}

struct Phone {
    host: String,
    cookie: String,
}

struct Reply {
    status: u16,
    header: String,
    data: Value,
}

impl Phone {
    async fn enable(app: &App) -> Result<Self> {
        let result = local(
            app,
            "remote.set",
            json!({"enabled":true,"bind_mode":"loopback","port":0}),
        )
        .await?;
        Ok(Self {
            host: required(&result, "url")?
                .strip_prefix("http://")
                .context("Expected loopback")?
                .into(),
            cookie: String::new(),
        })
    }

    async fn request(
        &self,
        path: &str,
        body: Option<Value>,
        host: &str,
        origin: &str,
    ) -> Result<TcpStream> {
        let mut socket = TcpStream::connect(&self.host).await?;
        let method = if body.is_some() { "POST" } else { "GET" };
        let data = body.map(|v| v.to_string()).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{origin}\r\nCookie: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            self.cookie,
            data.len()
        );
        socket.write_all(request.as_bytes()).await?;
        Ok(socket)
    }

    async fn call(&self, path: &str, body: Option<Value>) -> Result<Reply> {
        self.read(self.request(path, body, &self.host, &self.host).await?)
            .await
    }

    async fn read(&self, mut socket: TcpStream) -> Result<Reply> {
        let mut wire = String::new();
        timeout(Duration::from_secs(5), socket.read_to_string(&mut wire)).await??;
        let (head, body) = wire
            .split_once("\r\n\r\n")
            .context("Missing HTTP headers")?;
        let status = head
            .split_whitespace()
            .nth(1)
            .context("Missing HTTP status")?
            .parse()?;
        Ok(Reply {
            status,
            header: head.to_owned(),
            data: serde_json::from_str(body)?,
        })
    }

    async fn pair(&mut self, app: &App) -> Result<()> {
        let link = local(app, "remote.pair", json!({})).await?;
        let token = required(&link, "pair_url")?
            .split_once("#pair=")
            .context("Missing fragment")?
            .1;
        assert_eq!(URL_SAFE_NO_PAD.decode(token)?.len(), 32);
        let scan = || self.call("/api/pair", Some(json!({"token":token,"name":"Телефон"})));
        let (left, right) = tokio::try_join!(scan(), scan())?;
        let (success, replay) = if left.status == 200 {
            (left, right)
        } else {
            (right, left)
        };
        assert_eq!(success.status, 200);
        assert_eq!(replay.status, 401);
        let cookie = success
            .header
            .lines()
            .find_map(|s| s.strip_prefix("set-cookie: "))
            .context("Missing cookie")?;
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        self.cookie = cookie.split(';').next().unwrap().to_owned();
        let path = app.root.join(FILE);
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        let saved = fs::read_to_string(&path)?;
        let secret = self.cookie.split_once('=').unwrap().1;
        assert!(!saved.contains(token) && !saved.contains(secret));
        let settings = local(app, "remote.get", json!({})).await?;
        assert_eq!(settings["devices"][0]["name"], "Телефон");
        assert!(settings["pair_id"].is_null() && settings.get("pair_url").is_none());
        assert!(!settings.to_string().contains(secret));
        Ok(())
    }

    async fn action(&self, command: &str, args: Value) -> Result<Reply> {
        self.call(
            "/api/action",
            Some(json!({"id":uuid(),"cmd":command,"args":args})),
        )
        .await
    }
}

#[tokio::test]
async fn the_listener_is_opt_in_and_disable_waits_for_the_port_to_close() -> Result<()> {
    let (_tmp, app, _) = crate::tests::setup().await?;
    let state = local(&app, "remote.get", json!({})).await?;
    assert_eq!(state["enabled"], false);
    assert_eq!(state["bind_mode"], "tailscale");
    assert_eq!(state["port"], 7742);
    assert!(state["url"].is_null() && !app.root.join(FILE).exists());
    assert!(app.remote.0.lock().await.running.is_none());
    assert!(local(&app, "remote.pair", json!({})).await.is_err());
    let wildcard = json!({"enabled":true,"bind_mode":"loopback","address":"0.0.0.0","port":0});
    assert!(local(&app, "remote.set", wildcard).await.is_err());
    let phone = Phone::enable(&app).await?;
    assert_eq!(phone.call("/api/snapshot", None).await?.status, 401);
    assert_eq!(phone.call("/api/events", None).await?.status, 401);
    assert_eq!(phone.action("stop", json!({})).await?.status, 401);
    let config = local(&app, "remote.set", json!({"enabled":false})).await?;
    assert!(config["url"].is_null());
    assert!(TcpStream::connect(&phone.host).await.is_err());
    let root = app.root.clone();
    drop(app);
    let reopened = Service::open(root, true).await?;
    assert!(reopened.remote.0.lock().await.running.is_none());
    assert!(TcpStream::connect(&phone.host).await.is_err());
    Ok(())
}

async fn next_cursor(reader: &mut BufReader<TcpStream>) -> Result<i64> {
    timeout(Duration::from_secs(5), async {
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(
                reader.read_line(&mut line).await? > 0,
                "Event stream closed"
            );
            if let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str::<Value>(data)?["cursor"]
                    .as_i64()
                    .context("Missing cursor");
            }
        }
    })
    .await?
}

#[tokio::test]
async fn revoke_disconnects_active_streams_and_cancels_unused_invitations() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    let mut events = BufReader::new(
        phone
            .request("/api/events", None, &phone.host, &phone.host)
            .await?,
    );
    let first = next_cursor(&mut events).await?;
    app.transaction(|db| event(db, &run.id, "assistant", "Сводка", json!({})))?;
    assert!(next_cursor(&mut events).await? > first);
    let link = local(&app, "remote.pair", json!({})).await?;
    let token = required(&link, "pair_url")?.split_once("#pair=").unwrap().1;
    let mut waiting = std::pin::pin!(local(
        &app,
        "remote.wait",
        json!({"pair_id":link["pair_id"]})
    ));
    assert!(futures_util::poll!(&mut waiting).is_pending());
    local(&app, "remote.revoke", json!({})).await?;
    let status = timeout(Duration::from_secs(5), waiting).await??;
    assert!(status["pair_id"].is_null() && status["devices"] == json!([]));
    let mut tail = String::new();
    timeout(Duration::from_secs(5), events.read_to_string(&mut tail)).await??;
    assert_eq!(phone.call("/api/snapshot", None).await?.status, 401);
    assert_eq!(
        phone
            .call("/api/pair", Some(json!({"token":token,"name":"Phone"})))
            .await?
            .status,
        401
    );
    phone.pair(&app).await?;
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn same_origin_only_and_no_pass_through_to_the_service_socket() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    for (host, origin) in [
        (&*phone.host, "elsewhere.invalid"),
        ("elsewhere.invalid", &*phone.host),
    ] {
        let socket = phone
            .request("/api/action", Some(json!({})), host, origin)
            .await?;
        assert_eq!(phone.read(socket).await?.status, 403);
    }
    assert_eq!(phone.action("remote.pair", json!({})).await?.status, 400);
    let args = json!({"thread":run.thread,"run":run.id,"account":run.account,
        "revision":run.revision,"text":"Look","files":["/should-not-open"]});
    assert_eq!(phone.action("followup.queue", args).await?.status, 400);
    let malformed = phone.call("/api/action", Some(json!([]))).await?;
    assert_eq!(malformed.status, 400);
    let fresh = phone.call("/api/snapshot?thread=missing", None).await?.data;
    assert!(fresh["thread"].is_null() && fresh["events"] == json!([]));
    assert!(fresh["provider"]["accounts"].is_null() && fresh["gmail"].is_null());
    app.remote.0.lock().await.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_paired_device_can_answer_only_the_displayed_run_and_cancel_its_current_revision()
-> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    let id = app.transaction(|db| ask(db, &run, &json!([{"id":"q","title":"Какой файл?"}])))?;
    let list = phone.call("/api/snapshot", None).await?.data;
    assert_eq!(list["threads"][0]["id"], run.thread);
    assert_eq!(list["questions"][0]["id"], id);
    let path = format!("/api/snapshot?thread={}", run.thread);
    let detail = phone.call(&path, None).await?.data;
    assert_eq!(
        detail["events"][0]["text"],
        "Prepare a report for the team."
    );
    assert!(detail["runs"][0]["gmail"].is_null());
    let answer =
        json!({"thread":run.thread,"run":run.id,"question":id,"answers":{"q":"Отчёт.csv"}});
    let mut wrong = answer.clone();
    wrong["thread"] = json!(uuid());
    assert_eq!(phone.action("answer", wrong).await?.status, 400);
    assert_eq!(phone.action("answer", answer.clone()).await?.status, 200);
    assert_eq!(phone.action("answer", answer).await?.status, 400);
    let latest = phone.call(&path, None).await?.data;
    assert!(latest["questions"] == json!([]));
    assert_eq!(
        latest["events"].as_array().unwrap().last().unwrap()["text"],
        "Отчёт.csv"
    );
    let mut cancel =
        json!({"thread":run.thread,"run":run.id,"revision":run.revision + 1,"account":run.account});
    assert_eq!(phone.action("cancel", cancel.clone()).await?.status, 400);
    cancel["revision"] = json!(run.revision);
    assert_eq!(phone.action("cancel", cancel).await?.status, 200);
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.status, "cancelled");
    app.remote.0.lock().await.stop().await;
    Ok(())
}

#[tokio::test]
async fn restart_recovers_paired_devices_but_never_revoked_sessions() -> Result<()> {
    let (_tmp, app, _) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    let root = app.root.clone();
    app.remote.0.lock().await.stop().await;
    drop(app);
    let reopened = Service::open(root.clone(), true).await?;
    assert_eq!(phone.call("/api/snapshot", None).await?.status, 200);
    local(&reopened, "remote.revoke", json!({})).await?;
    reopened.remote.0.lock().await.stop().await;
    drop(reopened);
    let reopened = Service::open(root, true).await?;
    assert_eq!(phone.call("/api/snapshot", None).await?.status, 401);
    local(&reopened, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn expired_invitations_and_sessions_never_reopen_access() -> Result<()> {
    let (_tmp, app, _) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    let invitation = local(&app, "remote.pair", json!({})).await?;
    let token = required(&invitation, "pair_url")?
        .split_once("#pair=")
        .unwrap()
        .1;
    let mut waiting = std::pin::pin!(local(
        &app,
        "remote.wait",
        json!({"pair_id":invitation["pair_id"]}),
    ));
    assert!(futures_util::poll!(&mut waiting).is_pending());
    app.remote
        .0
        .lock()
        .await
        .saved
        .pair
        .as_mut()
        .unwrap()
        .expires = now();
    app.power.signal();
    let status = timeout(Duration::from_secs(5), waiting).await??;
    assert!(status["pair_id"].is_null() && status["pair_expires"].is_null());
    assert_eq!(
        phone
            .call("/api/pair", Some(json!({"token":token,"name":"Old"})))
            .await?
            .status,
        401
    );
    phone.pair(&app).await?;
    app.remote.0.lock().await.saved.devices[0].expires = now();
    assert_eq!(phone.call("/api/snapshot", None).await?.status, 401);
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn a_phone_draft_never_switches_account_or_default_model_on_send() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let thread = uuid();
    let args = json!({"thread":thread,"project":null,"account":run.account,"mode":"local",
        "model":"gpt-6.3-astra","text":"Private draft"});
    let send = || api::action(&app, json!({"id":uuid(),"cmd":"chat.start","args":args}));
    app.profiles.lock()["provider"]["model"] = json!("fixture-mini");
    assert!(
        send()
            .await
            .unwrap_err()
            .to_string()
            .contains("model changed")
    );
    app.profiles.lock()["provider"]["model"] = args["model"].clone();
    app.profiles.lock()["provider"]["account"] = json!("other");
    assert!(
        send()
            .await
            .unwrap_err()
            .to_string()
            .contains("account changed")
    );
    assert!(
        find(
            &app.db.lock(),
            "SELECT id FROM threads WHERE id=?",
            [&thread]
        )?
        .is_none()
    );
    // A running task stays attached to its original owner after a switch.
    let followup = json!({"thread":run.thread,"run":run.id,"revision":run.revision,
        "account":run.account,"text":"Keep going"});
    api::action(
        &app,
        json!({"id":uuid(),"cmd":"followup.queue","args":followup}),
    )
    .await?;
    assert_eq!(
        followups::list(&app.db.lock(), Some(&run.thread))?[0]["text"],
        "Keep going"
    );
    Ok(())
}
