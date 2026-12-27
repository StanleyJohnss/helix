use anyhow::Result;
use helix_worker::Worker;
use serde_json::{Value, json};
use std::{
    fs,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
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
async fn empty_searches_and_differences_do_not_cut_off_inspection() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.root.join("a"), "alpha\n")?;
    fs::write(f.root.join("b"), "beta\n")?;
    let setup = f
        .call(
            "prepare",
            json!({"op":"bash","command":"git init -q; git add a b"}),
        )
        .await?;
    assert_eq!(setup["ok"], true, "{setup}");
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":r#"rg 'not;here|miss' a; grep "no match" b
git grep absent; diff a b; cat b; rg missing a 2>/dev/null | head -1 # nothing"#}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert!(
        result["preview"].as_str().unwrap().ends_with("beta\n"),
        "{result}"
    );
    Ok(())
}

#[tokio::test]
async fn early_head_is_not_a_failed_code_mode_command() -> Result<()> {
    let f = Fixture::new()?;
    let result = f
        .call(
            "log",
            json!({"op":"code","script":"return bash('yes sample | head -1; echo done')"}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert!(result["preview"].as_str().unwrap().contains("done"));
    Ok(())
}

#[tokio::test]
async fn inspection_cannot_mask_other_errors_or_change_shell_conditions() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.root.join("source"), "hello\n")?;
    for (i, (command, status)) in [
        ("grep '[' source; echo unexpected", 2),
        ("cat missing | grep pattern | head; echo unexpected", 1),
        ("git grep x; echo unexpected", 128),
        ("git diff --no-index source /dev/null; echo unexpected", 1),
        ("bash -c 'exit 141' | head; echo unexpected", 141),
        ("awk 'BEGIN {exit 141}' | head; echo unexpected", 141),
        ("bash -c 'exit 9' | grep pattern; echo unexpected", 1),
        (
            "if grep miss source; then echo unexpected; fi; grep miss source || exit 7",
            7,
        ),
        ("grep miss source < missing; echo unexpected", 1),
    ]
    .into_iter()
    .enumerate()
    {
        let result = f
            .call(&format!("check{i}"), json!({"op":"bash","command":command}))
            .await?;
        assert_eq!(result["exit_code"], status, "{command} {result}");
        assert_eq!(result["ok"], false);
        assert!(
            !result["preview"].as_str().unwrap().contains("unexpected"),
            "{command} {result}"
        );
    }
    Ok(())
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
async fn even_an_inheritable_control_descriptor_is_closed() -> Result<()> {
    let f = Fixture::new()?;
    let (control, _peer) = UnixStream::pair()?;
    // SAFETY: control stays open and F_DUPFD takes an integer lower bound.
    // Deliberately create a duplicate without close-on-exec.
    let fd = unsafe { libc::fcntl(control.as_raw_fd(), libc::F_DUPFD, 80) };
    assert!(fd >= 80);
    // SAFETY: the successful F_DUPFD returned a fresh fd with no other owner.
    let _inheritable = unsafe { OwnedFd::from_raw_fd(fd) };
    let command = format!("if (printf forged >&{fd}) 2>/dev/null; then exit 1; fi; printf closed");
    let result = f
        .call("log", json!({"op":"bash","command":command}))
        .await?;
    assert_eq!(result["preview"], "closed", "{result}");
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
async fn cancellation_drains_available_output_without_waiting_for_detached_writers() -> Result<()> {
    let f = Fixture::new()?;
    let token = CancellationToken::new();
    let log = f.dir.path().join("log");
    let args = json!({"op":"bash","command":r#"
        python3 -IS -c '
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
        // SAFETY: signal zero only probes the test child's existence.
        while unsafe { libc::kill(pid, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}
