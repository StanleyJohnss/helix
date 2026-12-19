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
async fn command_cannot_reach_credentials_or_other_projects() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.dir.path().join("private.txt"), "synthetic")?;
    fs::write(f.root.join(".env"), "synthetic")?;
    symlink(f.dir.path().join("private.txt"), f.root.join("link"))?;
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":r#"
        printf 'ok' > allowed
        cat allowed
        test "$HOME" = "$PWD"
        test -z "${SSH_AUTH_SOCK:-}${CARGO_HOME:-}"
        for file in .env link ../../../private.txt; do
            if cat "$file" 2>/dev/null; then exit 21; fi
            if (printf danger > "$file") 2>/dev/null; then exit 22; fi
        done
    "#}),
        )
        .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["preview"], "ok");
    assert_eq!(
        fs::read_to_string(f.dir.path().join("private.txt"))?,
        "synthetic"
    );
    assert_eq!(fs::read_to_string(f.root.join(".env"))?, "synthetic");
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
async fn read_only_job_can_edit_notes_but_not_the_project() -> Result<()> {
    let mut f = Fixture::new()?;
    let notes = f.dir.path().canonicalize()?.join("working-memory/test");
    fs::create_dir_all(&notes)?;
    fs::write(f.root.join("existing"), "original")?;
    f.worker = f.worker.read_only().with_context_dir(&notes)?;
    let result = f
        .call(
            "log",
            json!({"op":"bash","command":r#"
        echo "work" > "$HELIX_CONTEXT_DIR/memory.md"
        if ln existing "$HELIX_CONTEXT_DIR/alias" 2>/dev/null; then
            echo changed > "$HELIX_CONTEXT_DIR/alias"
        fi
        echo bad > project-file
    "#}),
        )
        .await?;
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(fs::read_to_string(notes.join("memory.md"))?, "work\n");
    assert!(!f.root.join("project-file").exists());
    assert_eq!(fs::read_to_string(f.root.join("existing"))?, "original");
    Ok(())
}
