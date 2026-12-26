use anyhow::Result;
use helix_worker::Worker;
use serde_json::{Value, json};
use std::{
    fs,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{fs::symlink, net::UnixStream},
    },
    path::PathBuf,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    worker: Worker,
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = dir.path().canonicalize()?;
        let root = store.join("projects/test/workspace");
        fs::create_dir_all(&root)?;
        Ok(Self {
            dir,
            root,
            worker: Worker::with_private_root(&store)?,
        })
    }

    async fn call(&self, id: &str, args: Value) -> Result<Value> {
        self.worker
            .execute(
                id,
                &self.root,
                &self.dir.path().join(id),
                args,
                CancellationToken::new(),
            )
            .await
    }

    async fn wait_for(&self, name: &str) -> Result<()> {
        let path = self.root.join(name);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }
}

#[tokio::test]
async fn bash_uses_user_environment_and_project_files() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.root.join(".env"), "token=example\n")?;
    fs::hard_link(f.root.join(".env"), f.root.join("link"))?;
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":r#"
        test "$HOME" != "$PWD"
        test -n "$PATH"
        mkdir archive
        printf 'password=sample\n' >> link
        cat .env > archive/report
        cat archive/report
    "#}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["preview"], "token=example\npassword=sample\n");
    Ok(())
}

#[tokio::test]
async fn code_mode_follows_http_redirects_and_keeps_query_parameters() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut f = Fixture::new()?;
    f.worker = f.worker.with_sandbox(Some(helix_worker::Sandbox {
        network: true,
        fetch: false,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/start?year=2026", listener.local_addr()?);
    let server = tokio::spawn(async move {
        for (path, reply) in [
            (
                "/start?year=2026",
                "302 Found\r\nLocation: /report?id=7\r\nContent-Length: 0\r\n\r\n",
            ),
            ("/report?id=7", "200 OK\r\nContent-Length: 6\r\n\r\nreport"),
        ] {
            let mut socket = BufReader::new(listener.accept().await?.0);
            let mut line = String::new();
            socket.read_line(&mut line).await?;
            assert_eq!(line.split_ascii_whitespace().nth(1), Some(path));
            while line != "\r\n" {
                line.clear();
                anyhow::ensure!(socket.read_line(&mut line).await? > 0);
            }
            socket
                .get_mut()
                .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                .await?;
        }
        Ok::<_, anyhow::Error>(())
    });
    let result = f
        .call(
            "log",
            json!({"op":"code","timeout_secs":10,
        "script":format!(r#"return bash("curl -fsSL '{url}' -o report && cat report")"#)}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    server.await??;
    assert_eq!(result["preview"], "report\n");
    Ok(())
}

#[tokio::test]
async fn wait_for_external_file_then_open_the_image_in_scratch() -> Result<()> {
    let mut f = Fixture::new()?;
    let data = f.dir.path().canonicalize()?;
    let scratch = helix_worker::Scratch::create(&data, "fc854ddb-f7d3-4021-9ae7-0d97a2dd0e45")?;
    let file = scratch.path().join("plots/result.png");
    f.worker = f.worker.with_scratch(scratch)?;
    let relative = PathBuf::from("../../..").join(file.strip_prefix(&data)?);
    let wait = f.call(
        "wait",
        json!({"op":"wait_file", "path":relative, "timeout_secs":5}),
    );
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut wait)
            .await
            .is_err()
    );
    fs::create_dir(file.parent().unwrap())?;
    image::RgbImage::new(2, 1).save(&file)?;
    let done = wait.await?;
    assert_eq!(done["ok"], true, "{done}");
    for (id, path, needs_scratch) in [
        ("absolute", file.to_str().unwrap(), false),
        ("temporary", "$HELIX_SCRATCH/plots/result.png", true),
    ] {
        let request = json!({"op":"image", "path":path});
        assert_eq!(helix_worker::needs_scratch(&request), needs_scratch);
        let image = f.call(id, request).await?;
        assert_eq!(image["mime_type"], "image/png", "{image}");
        assert_eq!(fs::read(f.dir.path().join(id))?, fs::read(&file)?);
    }
    Ok(())
}

#[tokio::test]
async fn even_an_inheritable_control_descriptor_is_closed() -> Result<()> {
    let f = Fixture::new()?;
    let (control, _peer) = UnixStream::pair()?;
    // F_DUPFD deliberately creates a new descriptor without close-on-exec.
    let fd = unsafe { libc::fcntl(control.as_raw_fd(), libc::F_DUPFD, 80) };
    assert!(fd >= 80);
    let _inheritable = unsafe { OwnedFd::from_raw_fd(fd) };
    let command = format!("if (printf forged >&{fd}) 2>/dev/null; then exit 1; fi; printf closed");
    let result = f
        .call("log", json!({"op":"bash","command":command}))
        .await?;
    assert_eq!(result["preview"], "closed", "{result}");
    Ok(())
}

#[tokio::test]
async fn code_mode_stops_screen_sequence_when_focus_is_refused() -> Result<()> {
    #[derive(Default)]
    struct Mac(Vec<String>);
    impl helix_worker::CodeTools for Mac {
        fn call<'a>(
            &'a mut self,
            name: String,
            args: Value,
            _: &'a CancellationToken,
        ) -> std::pin::Pin<Box<dyn Future<Output = helix_worker::ToolReply> + Send + 'a>> {
            assert_eq!(name, "screen");
            let action = args["action"].as_str().unwrap();
            self.0.push(action.to_owned());
            let result = match action {
                "status" => json!({"ok":true,"bundle":"example.editor"}),
                "focus" => {
                    json!({"ok":false,"error":"Focus declined","foreground_bundle":"example.editor"})
                }
                _ => json!({"ok":true}),
            };
            Box::pin(async move {
                helix_worker::ToolReply {
                    operation_id: "fixture".into(),
                    result: Ok(result),
                }
            })
        }
    }
    let f = Fixture::new()?;
    let mut mac = Mac::default();
    let script = r#"
        const step = action => screen({surface:"mac", bundle:"example.browser", action});
        print(step("status").bundle);
        try { step("focus") } catch (error) {
            print(error.operation_id, error.result.foreground_bundle);
            throw error;
        }
        step("inspect");
        step("click");
    "#;
    let result = f
        .worker
        .execute_with_tools(
            "code",
            &f.root,
            &f.dir.path().join("log"),
            json!({"op":"code","script":script}),
            CancellationToken::new(),
            Some(&mut mac),
        )
        .await?;
    assert_eq!(mac.0, ["status", "focus"]);
    assert_eq!(result["ok"], false, "{result}");
    let output = result["preview"].as_str().unwrap();
    assert!(
        output.contains("example.editor\nfixture example.editor")
            && output.contains("Focus declined"),
        "{result}"
    );
    Ok(())
}

#[tokio::test]
async fn code_mode_can_wait_between_observations_and_still_stop() -> Result<()> {
    let f = Fixture::new()?;
    let token = CancellationToken::new();
    let log = f.dir.path().join("log");
    let script = r#"
        print(Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1));
        bash('echo ready > ready');
        sleep(60000);
        print("unexpected resume");
    "#;
    let args = json!({"op":"code","script":script});
    let job = f.worker.execute("code", &f.root, &log, args, token.clone());
    tokio::pin!(job);
    tokio::select! {
        done = &mut job => anyhow::bail!("Script exited early: {done:?}"),
        ready = f.wait_for("ready") => ready?,
    }
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), job).await??;
    assert_eq!(result["stop_reason"], "cancelled", "{result}");
    assert_eq!(result["preview"], "timed-out\n", "{result}");
    Ok(())
}

#[tokio::test]
async fn code_mode_prints_text_cut_inside_a_character() -> Result<()> {
    let f = Fixture::new()?;
    let script = "print('x\u{1f600}y'.slice(0, 2)); print('after')";
    let result = f.call("log", json!({"op":"code","script":script})).await?;
    assert_eq!(result["ok"], true, "{result}");
    let output = result["preview"].as_str().unwrap();
    assert!(
        output.starts_with('x') && output.ends_with("\nafter\n"),
        "{result}"
    );
    Ok(())
}

#[tokio::test]
async fn code_mode_stops_after_failed_check() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.root.join("example"), "v1\n")?;
    let result = f
        .call(
            "log",
            json!({"op":"code","script":r#"
        patch("--- a/example\n+++ b/example\n@@ -1 +1 @@\n-v1\n+v2\n");
        print(bash("cat example").trim());
        bash("exit 23");
        bash("touch should-not-exist");
    "#}),
        )
        .await?;
    assert_eq!(result["ok"], false);
    assert_eq!(
        fs::read_to_string(f.root.join("example"))?,
        "v2\n",
        "{result}"
    );
    assert!(
        result["preview"].as_str().unwrap().contains("23"),
        "{result}"
    );
    assert!(!f.root.join("should-not-exist").exists());
    Ok(())
}

#[tokio::test]
async fn shell_can_handle_a_requested_signal_before_cleanup() -> Result<()> {
    let f = Fixture::new()?;
    let args = json!({
        "op":"bash", "interactive":true, "timeout_secs":10,
        "command":"trap 'echo graceful; exit 42' TERM; echo listening > ready; read input"
    });
    let request = async {
        f.wait_for("ready").await?;
        f.worker.control("shell", json!({"signal":"TERM"})).await
    };
    let (result, _) = tokio::try_join!(f.call("shell", args), request)?;
    assert_eq!(result["exit_code"], 42, "{result}");
    assert_eq!(result["preview"], "graceful\n");
    Ok(())
}

#[tokio::test]
async fn null_options_are_omitted_from_workspace_calls() -> Result<()> {
    let f = Fixture::new()?;
    let command = json!({
        "op":"bash","interactive":true,"command":"echo ready > ready; cat",
        "timeout_secs":null,"stdin":null
    });
    let input = async {
        f.wait_for("ready").await?;
        f.worker
            .control("shell", json!({"signal":null,"stdin":"done","eof":true}))
            .await
    };
    let (result, _) = tokio::try_join!(f.call("shell", command), input)?;
    assert_eq!(result["preview"], "done");
    Ok(())
}

#[tokio::test]
async fn cancellation_drains_available_output_without_waiting_for_detached_writers() -> Result<()> {
    let f = Fixture::new()?;
    let token = CancellationToken::new();
    let log = f.dir.path().join("log");
    let args = json!({"op":"bash","command":r#"
        /usr/bin/python3 -IS -c '
import os, time
os.setsid()
os.write(1, b"available")
with open("ready", "w") as f:
    f.write("ready")
deadline = time.monotonic() + 10
while os.path.exists("ready") and time.monotonic() < deadline:
    time.sleep(0.02)
'
    "#});
    let job = f
        .worker
        .execute("shell", &f.root, &log, args, token.clone());
    tokio::pin!(job);
    tokio::select! {
        done = &mut job => anyhow::bail!("Writer exited early: {done:?}"),
        ready = f.wait_for("ready") => ready?,
    }
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), &mut job).await;
    fs::remove_file(f.root.join("ready"))?;
    let result = result??;
    assert_eq!(result["stop_reason"], "cancelled");
    assert_eq!(result["preview"], "available");
    assert_eq!(fs::read(&log)?, b"available");
    Ok(())
}

#[tokio::test]
async fn cancelled_interactive_job_cannot_continue_in_background() -> Result<()> {
    let f = Fixture::new()?;
    let token = CancellationToken::new();
    let worker = f.worker.clone();
    let cwd = f.root.clone();
    let output = f.dir.path().join("log");
    let child_cancel = token.clone();
    let child = tokio::spawn(async move {
        worker.execute("active", &cwd, &output, json!({
            "op":"bash","interactive":true,
            "command":r#"echo ready > ready; read -r text; echo "$text"; sleep 60 & echo "$!" > pid; wait"#,
            "timeout_secs":15
        }), child_cancel).await
    });
    f.wait_for("ready").await?;
    f.worker
        .control("active", json!({"stdin":"hello\n","eof":true}))
        .await?;
    f.wait_for("pid").await?;
    let pid = fs::read_to_string(f.root.join("pid"))?
        .trim()
        .parse::<i32>()?;
    token.cancel();
    let result = child.await??;
    assert_eq!(result["stop_reason"], "cancelled", "{result}");
    assert_eq!(result["preview"], "hello\n");
    assert!(
        f.worker
            .control("active", json!({"signal":"KILL"}))
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn code_mode_can_patch_linked_files_and_edit_notes() -> Result<()> {
    let mut f = Fixture::new()?;
    let notes = f.dir.path().canonicalize()?.join("working-memory/test");
    fs::create_dir_all(&notes)?;
    fs::write(f.root.join("existing"), "original\n")?;
    fs::hard_link(f.root.join("existing"), f.root.join("hard"))?;
    symlink("hard", f.root.join("alias"))?;
    f.worker = f.worker.with_context_dir(&notes)?;
    let result = f
        .call(
            "log",
            json!({"op":"code","script":r#"
        bash('if echo work > "$HELIX_CONTEXT_DIR/memory.md" 2>/dev/null; then echo notes-open; fi');
        patch("--- a/alias\n+++ b/alias\n@@ -1 +1 @@\n-original\n+edited\n");
    "#}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert!(!notes.join("memory.md").exists(), "{result}");
    assert!(f.root.join("alias").is_symlink());
    assert_eq!(fs::read_to_string(f.root.join("hard"))?, "edited\n");
    assert_eq!(fs::read_to_string(f.root.join("existing"))?, "original\n");
    Ok(())
}

#[tokio::test]
async fn standalone_chat_starts_in_its_workspace_and_not_the_store() -> Result<()> {
    let f = Fixture::new()?;
    let data = f.dir.path().canonicalize()?;
    let chats = data.join("chats");
    let owner = chats.join("f880601a-b527-4211-a971-8a1caa3aeb3a");
    let cwd = owner.join("workspace");
    fs::create_dir_all(&cwd)?;
    fs::create_dir_all(chats.join("invalid/workspace"))?;
    for path in [&data, &chats, &owner, &chats.join("invalid/workspace")] {
        assert!(helix_worker::project_root(path, &data).is_err());
    }
    let result = f
        .worker
        .execute(
            "standalone",
            &cwd,
            &data.join("log"),
            json!({"op":"bash","command":"printf local > message"}),
            CancellationToken::new(),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(fs::read_to_string(cwd.join("message"))?, "local");
    Ok(())
}

// Run this one test in a temporary copy of the test executable so current_exe()
// has the same layout as the packaged service. No path override in production.
#[tokio::test]
async fn project_containing_helix_protects_its_installation() -> Result<()> {
    let running = std::env::current_exe()?.canonicalize()?;
    if running
        .file_name()
        .is_some_and(|n| n == "worker-fixture-host")
    {
        let project = std::env::current_dir()?.canonicalize()?;
        let data = project.parent().unwrap().join("private");
        assert!(project.starts_with("/private/tmp"));
        assert_eq!(
            running,
            project.join("dist/Helix.app/Contents/MacOS/worker-fixture-host")
        );
        let worker = Worker::with_private_root(&data)?;
        let result = worker
            .execute(
                "check",
                &project,
                &data.join("log"),
                json!({"op":"bash","command":"printf worked > source.txt"}),
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(result["ok"], true, "{result}");
        let patch = worker.execute(
            "edit", &project, &data.join("patch"),
            json!({"op":"patch","patch":"--- a/linked-updater\n+++ b/linked-updater\n@@ -1 +1 @@\n-fixture\n+edited\n"}), CancellationToken::new(),
        ).await?;
        assert_eq!(patch["ok"], false, "{patch}");
        assert!(
            patch["preview"]
                .as_str()
                .unwrap()
                .contains("outside the app")
        );
        let wait = worker
            .execute(
                "wait",
                &project,
                &data.join("wait"),
                json!({"op":"wait_file","path":project.join("linked-updater"),"timeout_secs":3}),
                CancellationToken::new(),
            )
            .await?;
        assert!(
            wait["preview"]
                .as_str()
                .unwrap()
                .contains("outside the app")
        );
        for blocked in [
            "dist/Helix.app",
            "dist/Updates",
            "dist/.helix-update-next",
            "dist/.build.next",
            ".helix-local/update",
        ] {
            assert!(
                helix_worker::project_root(&project.join(blocked), &data).is_err(),
                "{blocked}"
            );
        }
        return Ok(());
    }

    let temp = tempfile::tempdir_in("/private/tmp")?;
    let project = temp.path().join("Project Folder");
    let bin = project.join("dist/Helix.app/Contents/MacOS");
    fs::create_dir_all(&bin)?;
    fs::create_dir(temp.path().join("private"))?;
    let fixture = bin.join("worker-fixture-host");
    fs::copy(running, &fixture)?;
    fs::copy(env!("CARGO_BIN_EXE_helix-worker"), bin.join("helix-worker"))?;
    let protected = [
        "dist/Helix.app/Contents/MacOS/helix-update",
        "dist/Helix.app/Contents/Info.plist",
        "dist/Updates/latest.json",
        "dist/.helix-update-next/manifest.json",
        "dist/.build.next/candidate",
        ".helix-local/update/channel.key",
    ];
    for name in protected {
        let target = project.join(name);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(target, "fixture\n")?;
    }
    symlink(bin.join("helix-update"), project.join("linked-updater"))?;
    let child = tokio::process::Command::new(fixture)
        .args([
            "--exact",
            "project_containing_helix_protects_its_installation",
        ])
        .current_dir(&project)
        .output()
        .await?;
    assert!(
        child.status.success(),
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert_eq!(fs::read_to_string(project.join("source.txt"))?, "worked");
    for name in protected {
        assert_eq!(fs::read_to_string(project.join(name))?, "fixture\n");
    }
    Ok(())
}

#[tokio::test]
async fn bash_and_code_mode_share_the_assigned_scratch_folder() -> Result<()> {
    const OWN: &str = "95c61567-e9d0-4b31-8d65-7b5a7a19dd91";
    const OTHER: &str = "93a5818d-13b4-4b55-a7ae-e2b93b420c08";
    let mut f = Fixture::new()?;
    let data = f.dir.path().canonicalize()?.join(".helix");
    fs::create_dir(&data)?;
    let scratch = helix_worker::Scratch::create(&data, OWN)?;
    let other = helix_worker::Scratch::create(&data, OTHER)?;
    fs::write(other.path().join("message"), "other")?;
    f.worker = f.worker.with_scratch(scratch)?;
    let first = f
        .call(
            "bash",
            json!({"op":"bash","command":r#"
        test -n "$HELIX_SCRATCH"
        test -n "$TMPDIR"
        /usr/bin/python3 -IS -c '
import os, socket, tempfile
with tempfile.TemporaryDirectory(dir=os.environ["TMPDIR"]) as directory:
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(os.path.join(directory, "build.sock"))
'
        printf ready > "$HELIX_SCRATCH/message"
    "#}),
        )
        .await?;
    assert_eq!(first["ok"], true, "{first}");
    let second = f
        .call(
            "code",
            json!({"op":"code","script":r#"
        return bash('test "$TMPDIR" != "$HELIX_SCRATCH"; cat "$HELIX_SCRATCH/message"; printf done > "$HELIX_SCRATCH/message"')
    "#}),
        )
        .await?;
    assert_eq!(second["preview"], "ready\n", "{second}");
    assert_eq!(
        fs::read_to_string(data.join("scratch").join(OWN).join("message"))?,
        "done"
    );
    assert_eq!(fs::read_to_string(other.path().join("message"))?, "other");
    assert!(fs::read_dir(&f.root)?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn sandboxed_jobs_cannot_reach_the_network_or_files_outside_the_project() -> Result<()> {
    let f = Fixture::new()?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let outside = tempfile::tempdir()?;
    let secret = outside.path().canonicalize()?.join("secret");
    fs::write(&secret, "private")?;
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":format!(r#"
        if /usr/bin/curl -s -m 2 http://127.0.0.1:{port}/ ; then echo net-open; else echo net-blocked; fi
        if cat '{secret}' 2>/dev/null; then echo read-open; else echo read-blocked; fi
        if {{ echo x > '{secret}.copy'; }} 2>/dev/null; then echo write-open; else echo write-blocked; fi
        if test -n "$GITHUB_TOKEN$OPENAI_API_KEY"; then echo env-open; else echo env-clean; fi
        echo ok > inside && cat inside
    "#, secret = secret.display())}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["preview"], "net-blocked\nread-blocked\nwrite-blocked\nenv-clean\nok\n",
        "{result}"
    );
    assert!(!outside.path().join("secret.copy").exists());
    Ok(())
}

#[tokio::test]
async fn unconfined_workers_keep_full_access_when_the_owner_turns_the_sandbox_off() -> Result<()> {
    let mut f = Fixture::new()?;
    f.worker = f.worker.with_sandbox(None);
    let outside = tempfile::tempdir()?;
    let file = outside.path().canonicalize()?.join("note");
    fs::write(&file, "visible")?;
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":format!("cat '{}'", file.display())}),
        )
        .await?;
    assert_eq!(result["preview"], "visible", "{result}");
    Ok(())
}

#[tokio::test]
async fn patch_rejects_symlinks_that_leave_the_project() -> Result<()> {
    let f = Fixture::new()?;
    let outside = f.dir.path().canonicalize()?.join("outside-target");
    fs::write(&outside, "original\n")?;
    let outside_dir = f.dir.path().canonicalize()?.join("outside-dir");
    fs::create_dir(&outside_dir)?;
    fs::write(outside_dir.join("file"), "original\n")?;
    symlink(&outside, f.root.join("escape"))?;
    symlink(&outside_dir, f.root.join("dir"))?;
    for name in ["escape", "dir/file"] {
        let text = format!("--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-original\n+edited\n");
        let result = f
            .call(
                &name.replace('/', "-"),
                json!({"op":"code","script":format!("patch({text:?});")}),
            )
            .await?;
        assert_eq!(result["ok"], false, "{name}: {result}");
    }
    assert_eq!(fs::read_to_string(&outside)?, "original\n");
    assert_eq!(fs::read_to_string(outside_dir.join("file"))?, "original\n");
    Ok(())
}

#[tokio::test]
async fn sandboxed_jobs_use_a_store_in_application_support_but_not_its_database() -> Result<()> {
    // The installed service keeps chat workspaces under Application Support,
    // which the sandbox otherwise denies as a secret folder.
    let support = std::env::home_dir()
        .expect("home")
        .join("Library/Application Support");
    let dir = tempfile::Builder::new()
        .prefix("helix-sandbox-test-")
        .tempdir_in(&support)?;
    let store = dir.path().canonicalize()?;
    let root = store.join("chats/f880601a-b527-4211-a971-8a1caa3aeb3a/workspace");
    fs::create_dir_all(&root)?;
    let database = store.join("helix.db");
    fs::write(&database, "private")?;
    let worker = Worker::with_private_root(&store)?;
    let result = worker
        .execute(
            "log",
            &root,
            &store.join("log"),
            json!({"op":"bash","command":format!(r#"
        echo ok > inside && cat inside
        if cat '{db}' 2>/dev/null; then echo db-open; else echo db-blocked; fi
        if ln '{db}' linked 2>/dev/null && cat linked 2>/dev/null; then echo link-open; else echo link-blocked; fi
    "#, db = database.display())}),
            CancellationToken::new(),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["preview"], "ok\ndb-blocked\nlink-blocked\n",
        "{result}"
    );
    Ok(())
}

#[tokio::test]
async fn fetch_checks_sources_and_ignores_project_cargo_config() -> Result<()> {
    let f = Fixture::new()?;
    let manifest = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::write(f.root.join("Cargo.toml"), manifest)?;
    fs::create_dir_all(f.root.join("src"))?;
    fs::write(f.root.join("src/lib.rs"), "")?;
    // A project config could name programs to run; cargo must not read it.
    fs::create_dir_all(f.root.join(".cargo"))?;
    fs::write(f.root.join(".cargo/config.toml"), "this is [not toml")?;
    let result = f
        .call("fetch-unasked", json!({"op":"fetch","tool":"cargo"}))
        .await;
    assert!(result.is_err(), "a download without an approved state ran");
    let graph = helix_worker::fetch_plan(&f.root, false)?.digest;
    let result = f
        .call("fetch", json!({"op":"fetch","tool":"cargo","graph":graph}))
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert!(f.root.join("Cargo.lock").is_file(), "lock file copied back");

    // A git source could carry data out; it is refused before any request.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    fs::write(
        f.root.join("Cargo.toml"),
        format!(
            "{manifest}[dependencies]\nleak = {{ git = \"http://127.0.0.1:{port}/secret\" }}\n"
        ),
    )?;
    let refused = f
        .call(
            "fetch-git",
            json!({"op":"fetch","tool":"cargo","graph":graph}),
        )
        .await;
    assert!(refused.unwrap_err().to_string().contains("git"));
    assert!(
        listener.accept().is_err(),
        "fetch reached the local listener"
    );
    let refused = f
        .call("fetch-npm", json!({"op":"fetch","tool":"npm"}))
        .await;
    assert!(refused.is_err());
    Ok(())
}

#[tokio::test]
async fn a_failed_patch_shows_the_current_lines_and_changes_nothing() -> Result<()> {
    let f = Fixture::new()?;
    let file = f.root.join("list.txt");
    let original = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    fs::write(&file, original)?;
    let patch = |hunks: &str| json!({"op":"patch","patch":format!("--- a/list.txt\n+++ b/list.txt\n{hunks}")});
    let first = "@@ -1 +1 @@\n-one\n+ONE\n";
    for (id, hunks, expected) in [
        (
            "shifted",
            format!("{first}@@ -5 +5 @@\n-six\n+SIX\n"),
            vec![
                "Hunk 2",
                "line 5",
                "\"six\\n\"",
                "5: five",
                "6: six",
                "Read this part",
            ],
        ),
        (
            "beyond",
            "@@ -40 +40 @@\n-six\n+SIX\n".into(),
            vec!["Hunk 1", "8 lines"],
        ),
        (
            "malformed",
            "@@ nonsense @@\n-six\n+SIX\n".into(),
            vec!["Invalid unified diff"],
        ),
    ] {
        let result = f.call(id, patch(&hunks)).await?;
        assert_eq!(result["ok"], false, "{result}");
        let text = result["preview"].as_str().unwrap();
        for part in expected {
            assert!(text.contains(part), "{part} missing from {text}");
        }
        assert!(text.len() < 4096);
        assert_eq!(fs::read_to_string(&file)?, original);
    }
    let fixed = f
        .call("fixed", patch(&format!("{first}@@ -6 +6 @@\n-six\n+SIX\n")))
        .await?;
    assert_eq!(fixed["ok"], true, "{fixed}");
    assert_eq!(
        fs::read_to_string(&file)?,
        original.replace("one", "ONE").replace("six", "SIX")
    );
    Ok(())
}
