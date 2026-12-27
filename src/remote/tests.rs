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
async fn a_waiting_event_stream_sends_the_latest_cursor_without_a_timer() -> Result<()> {
    use http_body_util::BodyExt;

    let (_tmp, app, _) = crate::tests::setup().await?;
    let mut stream = web::events(app.clone(), now() + DEVICE_LIFETIME).into_body();
    stream.frame().await.context("Missing initial cursor")??;
    let mut next = stream.frame();
    assert!(futures_util::poll!(&mut next).is_pending());
    app.changed();
    app.changed();
    let std::task::Poll::Ready(Some(frame)) = futures_util::poll!(&mut next) else {
        bail!("Cursor update did not wake the event stream");
    };
    let cursor = app.cursor.load(Ordering::Acquire);
    assert_eq!(
        frame?.into_data().unwrap(),
        format!("data: {{\"cursor\":{cursor}}}\n\n")
    );
    Ok(())
}

#[tokio::test]
async fn a_scan_completes_both_pending_and_late_invitation_waits() -> Result<()> {
    let (_tmp, app, _) = crate::tests::setup().await?;
    let phone = Phone::enable(&app).await?;
    let link = local(&app, "remote.pair", json!({})).await?;
    let token = required(&link, "pair_url")?.split_once("#pair=").unwrap().1;
    let watch = || local(&app, "remote.wait", json!({"pair_id":link["pair_id"]}));
    let mut waiting = std::pin::pin!(watch());
    assert!(futures_util::poll!(&mut waiting).is_pending());
    let paired = phone
        .call("/api/pair", Some(json!({"token":token,"name":"Phone"})))
        .await?;
    assert_eq!(paired.status, 200);
    for status in [
        timeout(Duration::from_secs(5), waiting).await??,
        timeout(Duration::from_secs(5), watch()).await??,
    ] {
        assert!(status["pair_id"].is_null() && status.get("pair_url").is_none());
        assert_eq!(status["devices"][0]["name"], "Phone");
    }
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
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
async fn start_and_send_use_native_receipts_and_reject_a_stale_chat() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    let thread = uuid();
    let mut args = json!({"thread":thread,"project":run.project,"account":run.account,"mode":"local",
        "model":"gpt-6.3-astra","text":"First"});
    let request = json!({"id":uuid(),"cmd":"chat.start","args":args});
    let started = phone.call("/api/action", Some(request.clone())).await?;
    assert_eq!(started.status, 200);
    assert_eq!(
        phone.call("/api/action", Some(request)).await?.data,
        started.data
    );
    let first = required(&started.data, "run")?;
    app.transaction(|db| finish(db, first, "completed", None))?;
    args["last_run"] = json!(first);
    args["text"] = json!("Second");
    // Only an explicit null means the phone observed no checkout.
    assert_eq!(phone.action("send", args.clone()).await?.status, 400);
    args["worktree"] = Value::Null;
    args["last_run"] = json!(run.id);
    assert_eq!(phone.action("send", args.clone()).await?.status, 400);
    args["last_run"] = json!(first);
    let next = phone.action("send", args).await?;
    assert_eq!(next.status, 200);
    assert_eq!(next.data["thread"], thread);
    let snapshot = phone
        .call(&format!("/api/snapshot?thread={thread}"), None)
        .await?
        .data;
    assert_eq!(snapshot["runs"].as_array().unwrap().len(), 2);
    let boundary = snapshot["events"].as_array().unwrap().last().unwrap()["id"]
        .as_i64()
        .unwrap();
    let older = phone
        .call(
            &format!("/api/history?thread={thread}&before={boundary}"),
            None,
        )
        .await?
        .data;
    assert_eq!(older["events"][0]["text"], "First");
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn wake_and_send_resumes_the_same_wait_and_keeps_the_message() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    app.transaction(|db| {
        waits::register(
            db,
            &run,
            &json!({"until": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339()}),
        )?;
        waits::enter(db, &run.id, Some("Check later"))
    })?;
    let waiting = phone
        .call(&format!("/api/snapshot?thread={}", run.thread), None)
        .await?
        .data;
    let wait = waiting["runs"][0]["wait_id"].as_i64().unwrap();
    let mut args = json!({"thread":run.thread,"run":run.id,"revision":run.revision,
        "account":run.account,"text":"Check now","wait_id":wait - 1});
    assert_eq!(
        phone.action("followup.queue", args.clone()).await?.status,
        400
    );
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.status, "waiting");
    args["wait_id"] = json!(wait);
    assert_eq!(phone.action("followup.queue", args).await?.status, 200);
    let snapshot = phone
        .call(&format!("/api/snapshot?thread={}", run.thread), None)
        .await?
        .data;
    assert_eq!(snapshot["runs"][0]["status"], "ready");
    assert_eq!(snapshot["followups"][0]["text"], "Check now");
    assert_eq!(snapshot["followups"][0]["delivery"], "next_safe");
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn a_phone_can_review_only_the_chat_project_and_cannot_apply_a_diff() -> Result<()> {
    let (_tmp, app, other) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    // Use a sibling of the service data as a real linked folder.
    let external = tempfile::tempdir()?;
    fs::write(external.path().join("example.txt"), "Initial\n")?;
    let project = local(
        &app,
        "project.create",
        json!({"name":"Phone","path":external.path()}),
    )
    .await?;
    let thread = local(&app, "thread.create", json!({"project":project["id"]})).await?;
    let run = local(
        &app,
        "send",
        json!({"thread":thread["id"],"text":"Edit example"}),
    )
    .await?;
    let task = Run::get(&app.db.lock(), required(&run, "run")?)?;
    fs::write(task.cwd.join("example.txt"), "Updated\n")?;
    let path = format!("/api/changes?project={}&thread=", s(&project["id"]));
    assert_eq!(
        phone
            .call(&format!("{path}{}", other.thread), None)
            .await?
            .status,
        400
    );
    let changes = phone
        .call(&format!("{path}{}", task.thread), None)
        .await?
        .data;
    assert!(s(&changes["files"][0]["diff"]).contains("+Updated"));
    assert_eq!(phone.action("project.apply", changes).await?.status, 400);
    assert_eq!(
        fs::read_to_string(external.path().join("example.txt"))?,
        "Initial\n"
    );
    local(&app, "remote.set", json!({"enabled":false})).await?;
    Ok(())
}

#[tokio::test]
async fn streaming_reuses_the_native_event_run_and_list_cursors() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let path = format!("thread={}", run.thread);
    let full = api::read(&app, "/api/snapshot", &path).await?;
    let cursor = full["cursor"].as_i64().unwrap();
    let boundary = full["events"].as_array().unwrap().last().unwrap()["id"]
        .as_i64()
        .unwrap();
    app.transaction(|db| {
        event(
            db,
            &run.id,
            "commentary",
            "Checking",
            json!({"args":{"input":"ignored"}}),
        )
    })?;
    let delta = api::read(
        &app,
        "/api/snapshot",
        &format!(
            "{path}&cursor={cursor}&lists_after={cursor}&after_event={boundary}&run_deltas=true"
        ),
    )
    .await?;
    assert_eq!(delta["lists_after"], cursor);
    assert_eq!(delta["runs_after"], cursor);
    assert_eq!(delta["events_after"], boundary);
    assert_eq!(delta["threads"], json!([]));
    assert_eq!(delta["projects"], json!([]));
    assert_eq!(delta["events"][0]["text"], "Checking");
    assert_eq!(delta["events"][0]["data"], json!({}));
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
async fn changing_address_revokes_sessions_even_when_it_resolves_to_the_same_socket() -> Result<()>
{
    let (_tmp, app, _) = crate::tests::setup().await?;
    let mut phone = Phone::enable(&app).await?;
    phone.pair(&app).await?;
    let previous = local(&app, "remote.get", json!({})).await?;
    let next = local(&app,"remote.set",json!({"enabled":true,"bind_mode":"loopback","address":"127.0.0.1","port":previous["port"]})).await?;
    assert_eq!(previous["url"], next["url"]);
    assert_eq!(next["devices"], json!([]));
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

#[tokio::test]
async fn a_phone_cannot_start_a_new_turn_on_an_inactive_account_after_completion() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let args = json!({"thread":run.thread,"run":run.id,"revision":run.revision,
        "account":run.account,"text":"Next task","delivery":"after_turn"});
    app.transaction(|db| {
        db.execute("UPDATE runs SET status='completed' WHERE id=?", [&run.id])?;
        Ok(())
    })?;
    app.profiles.lock()["provider"]["account"] = json!("other");
    let request = json!({"id":uuid(),"cmd":"followup.queue","args":args});
    let error = api::action(&app, request).await.unwrap_err();
    assert!(error.to_string().contains("account changed"));
    assert_eq!(chats::result(&app.db.lock(), &run.thread)?["run"], run.id);
    Ok(())
}

#[tokio::test]
async fn phone_and_cli_show_delivery_without_copying_owner_metadata() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let args = json!({"thread":run.thread,"run":run.id,"revision":run.revision,
        "account":run.account,"text":"Next task","delivery":"after_turn"});
    let request = json!({"id":uuid(),"cmd":"followup.queue","args":args});
    let sent = api::action(&app, request).await?;
    let phone = api::read(&app, "/api/snapshot", &format!("thread={}", run.thread)).await?;
    assert_eq!(
        phone["followups"],
        json!([{"id":sent["id"],"run":run.id,
        "text":"Next task","status":"queued","delivery":"after_turn"}])
    );
    let result = chats::result(&app.db.lock(), &run.thread)?;
    assert_eq!(
        result["followups"],
        json!([{"id":sent["id"],"status":"queued","delivery":"after_turn"}])
    );
    Ok(())
}
