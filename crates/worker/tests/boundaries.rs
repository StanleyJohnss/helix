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

#[tokio::test]
async fn standalone_chat_gets_only_its_own_workspace() -> Result<()> {
    let f = Fixture::new()?;
    let data = f.dir.path().canonicalize()?;
    let chats = data.join("chats");
    let owner = chats.join("f880601a-b527-4211-a971-8a1caa3aeb3a");
    let cwd = owner.join("workspace");
    let other = chats.join("d8e079bf-bc3a-4b61-b5f3-ee3e0aab65e7/workspace");
    fs::create_dir_all(&cwd)?;
    fs::create_dir_all(&other)?;
    fs::create_dir_all(chats.join("invalid/workspace"))?;
    fs::write(other.join("message"), "other")?;
    fs::write(owner.join("metadata"), "private")?;
    symlink(&other, cwd.join("another-chat"))?;
    for path in [
        &chats,
        &owner,
        &chats.join("invalid/workspace"),
        &cwd.join("another-chat"),
    ] {
        assert!(helix_worker::project_root(path, &data).is_err());
    }
    let result = f.worker.execute(
        "standalone", &cwd, &data.join("log"),
        json!({"op":"bash","command":r#"
            printf local > message
            cat message
            for file in ../metadata another-chat/message ../../d8e079bf-bc3a-4b61-b5f3-ee3e0aab65e7/workspace/message; do
                if cat "$file" 2>/dev/null; then exit 21; fi
                if (printf changed > "$file") 2>/dev/null; then exit 22; fi
            done
        "#}), CancellationToken::new(),
    ).await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["preview"], "local");
    assert_eq!(fs::read_to_string(other.join("message"))?, "other");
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
        let result = worker.execute(
            "check", &project, &data.join("log"),
            json!({"op":"bash","command":r#"
                printf worked > source.txt
                printf allowed > dist/project.log
                printf replacement > replacement
                for file in dist/Helix.app/Contents/MacOS/helix-update dist/Helix.app/Contents/Info.plist dist/Updates/latest.json dist/.helix-update-next/manifest.json dist/.build.next/candidate .helix-local/update/channel.key; do
                    if (printf changed > "$file") 2>/dev/null; then echo "Changed $file"; exit 21; fi
                    if mv "$file" moved 2>/dev/null; then echo "Moved $file"; exit 22; fi
                    if mv -f replacement "$file" 2>/dev/null; then echo "Replaced $file"; exit 27; fi
                done
                for dir in dist/Helix.app dist/Updates dist/.helix-update-next dist/.build.next .helix-local dist; do
                    if mv "$dir" moved 2>/dev/null; then echo "Moved $dir"; exit 23; fi
                    if chmod +t "$dir" 2>/dev/null; then echo "Changed mode $dir"; exit 28; fi
                done
                if cat .helix-local/update/channel.key 2>/dev/null; then exit 24; fi
                if mkdir dist/.helix-update-new 2>/dev/null; then exit 25; fi
                if mkdir dist/.build.new 2>/dev/null; then exit 26; fi
                if test -d dist/helix.app; then
                    if mkdir dist/.HELIX-UPDATE-new 2>/dev/null; then exit 29; fi
                    if (printf changed > dist/updates/latest.json) 2>/dev/null; then exit 30; fi
                fi
                if (printf changed > linked-updater) 2>/dev/null; then exit 31; fi
                cat source.txt
            "#}), CancellationToken::new(),
        ).await?;
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["preview"], "worked");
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
        fs::write(target, "fixture")?;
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
        assert_eq!(fs::read_to_string(project.join(name))?, "fixture");
    }
    Ok(())
}

#[tokio::test]
async fn bash_and_code_mode_share_only_the_assigned_scratch_folder() -> Result<()> {
    const OWN: &str = "95c61567-e9d0-4b31-8d65-7b5a7a19dd91";
    const OTHER: &str = "93a5818d-13b4-4b55-a7ae-e2b93b420c08";
    let mut f = Fixture::new()?;
    let data = f.dir.path().canonicalize()?;
    let scratch = helix_worker::Scratch::create(&data, OWN)?;
    let other = helix_worker::Scratch::create(&data, OTHER)?;
    fs::write(other.path().join("message"), "other")?;
    symlink(other.path(), scratch.path().join("link"))?;
    f.worker = f.worker.read_only().with_scratch(scratch)?;
    let first = f.call("bash", json!({"op":"bash","command":r#"
        test -n "$HELIX_SCRATCH"
        test "$TMPDIR" = "$HELIX_SCRATCH"
        temporary=$(mktemp -d -t helix)
        case "$temporary" in "$HELIX_SCRATCH"/*) ;; *) exit 11 ;; esac
        printf ready > "$HELIX_SCRATCH/message"
        for file in "$HELIX_SCRATCH/link/message" "$HELIX_SCRATCH/../93a5818d-13b4-4b55-a7ae-e2b93b420c08/message"; do
            if cat "$file" 2>/dev/null; then exit 12; fi
            if (printf changed > "$file") 2>/dev/null; then exit 13; fi
        done
        if (printf changed > project-file) 2>/dev/null; then exit 14; fi
        if mv "$HELIX_SCRATCH" "$HELIX_SCRATCH.moved" 2>/dev/null; then exit 15; fi
    "#})).await?;
    assert_eq!(first["ok"], true, "{first}");
    let second = f
        .call(
            "code",
            json!({"op":"code","script":r#"
        return bash('cat "$TMPDIR/message"; printf done > "$HELIX_SCRATCH/message"')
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
