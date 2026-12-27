//! Real repositories in temporary folders, a bare remote and a stand-in `gh`.
use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

struct World {
    tmp: tempfile::TempDir,
    tools: Tools,
}

impl World {
    async fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let world = Self {
            tools: Tools {
                gh: tmp.path().join("no-gh"),
                ..Default::default()
            },
            tmp,
        };
        fs::create_dir(world.dir())?;
        world.git(&["init", "-q", "-b", "main"])?;
        for (key, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            world.git(&["config", key, value])?;
        }
        Ok(world)
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("repo")
    }

    fn put(&self, name: &str, text: &str) -> Result<()> {
        Ok(fs::write(self.dir().join(name), text)?)
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        self.git_in(&self.dir(), args)
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> Result<String> {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()?;
        ensure!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
    }

    /// A bare remote named `origin`.
    fn remote(&self) -> Result<PathBuf> {
        let path = self.tmp.path().join("team/project.git");
        fs::create_dir_all(&path)?;
        self.git_in(&path, &["init", "-q", "--bare", "-b", "main"])?;
        self.git(&["remote", "add", "origin", path.to_str().unwrap()])?;
        Ok(path)
    }

    async fn act(&self, op: &str, a: Value) -> Result<Value> {
        act(&self.tools, op, &self.dir(), &a).await
    }

    async fn status(&self) -> Result<Value> {
        self.act("status", json!({})).await
    }

    async fn commit(&self, message: &str) -> Result<Value> {
        self.act("stage", json!({"all":true})).await?;
        let index = self.status().await?["index"].clone();
        self.act("commit", json!({"message":message,"index":index}))
            .await
    }

    async fn push(&self) -> Result<Value> {
        let shown = self.status().await?;
        self.act("push", push_args(&shown)).await
    }
}

fn push_args(shown: &Value) -> Value {
    json!({"branch":shown["branch"],"head":shown["head"],"remote":shown["push"]["remote"],
           "urls":shown["push"]["urls"]})
}

fn files(list: &Value) -> Vec<(&str, &str)> {
    let mut files: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|file| (s(&file["path"]), s(&file["status"])))
        .collect();
    files.sort();
    files
}

#[tokio::test]
async fn reading_leaves_the_index_alone() -> Result<()> {
    let world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    // A stale timestamp is what makes a plain `git status` rewrite the index.
    world.put("a.txt", "one\n")?;
    let index = world.dir().join(".git/index");
    let before = (fs::read(&index)?, fs::metadata(&index)?.modified()?);
    // Someone else holds the lock.
    fs::write(world.dir().join(".git/index.lock"), "")?;
    let shown = world.status().await?;
    assert_eq!(shown["unstaged"], json!([]));
    assert_eq!(
        before,
        (fs::read(&index)?, fs::metadata(&index)?.modified()?)
    );
    let error = world.act("stage", json!({"all":true})).await.unwrap_err();
    assert!(error.to_string().contains("index.lock"), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_commit_contains_what_was_on_screen() -> Result<()> {
    let world = World::new().await?;
    world.put("a.txt", "one\n")?;
    let shown = world.act("stage", json!({"all":true})).await?;
    // A task stages another version of the same file.
    world.put("a.txt", "two\n")?;
    world.git(&["add", "a.txt"])?;
    let args = json!({"message":"First","index":shown["index"]});
    let error = world.act("commit", args).await.unwrap_err();
    assert!(
        error.to_string().contains("staged files changed"),
        "{error}"
    );
    assert_eq!(world.status().await?["head"], Value::Null);
    assert!(world.commit("  \n").await.is_err());
    world.commit("First").await?;
    assert_eq!(world.git(&["show", "HEAD:a.txt"])?, "two");
    Ok(())
}

#[tokio::test]
async fn a_push_goes_to_the_branch_on_screen_and_never_forces() -> Result<()> {
    let world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    assert_eq!(world.status().await?["push"], Value::Null);
    let remote = world.remote()?;
    let shown = world.status().await?;
    assert_eq!(shown["push"]["published"], false);
    assert_eq!(shown["push"]["urls"], json!([remote]));
    let shown = world.push().await?;
    assert_eq!(shown["upstream"], "origin/main");
    assert_eq!(
        (&shown["push"]["ahead"], &shown["push"]["behind"]),
        (&json!(0), &json!(0))
    );

    // A branch that tracks origin/main is pushed under its own name.
    world.git(&[
        "checkout",
        "-q",
        "-b",
        "feature/x",
        "--track",
        "origin/main",
    ])?;
    world.put("a.txt", "two\n")?;
    let stale = world.status().await?;
    let shown = world.commit("Second").await?;
    assert_eq!(
        (&shown["upstream"], &shown["ahead"]),
        (&json!("origin/main"), &json!(1))
    );
    assert_eq!(shown["push"]["published"], false);
    let error = world.act("push", push_args(&stale)).await.unwrap_err();
    assert!(error.to_string().contains("changed"), "{error}");
    let main = world.git_in(&remote, &["rev-parse", "main"])?;
    let shown = world.push().await?;
    assert_eq!(shown["upstream"], "origin/main");
    assert_eq!(shown["push"]["ahead"], 0);
    assert_eq!(world.git_in(&remote, &["rev-parse", "main"])?, main);
    assert_eq!(
        world.git_in(&remote, &["rev-parse", "feature/x"])?,
        s(&shown["head"])
    );

    // Rewritten history is refused, even where the owner's settings force.
    world.git(&["config", "remote.origin.push", "+refs/heads/*:refs/heads/*"])?;
    world.git(&["commit", "-q", "--amend", "-m", "Rewritten"])?;
    let shown = world.status().await?;
    assert_eq!(
        (&shown["push"]["ahead"], &shown["push"]["behind"]),
        (&json!(1), &json!(1))
    );
    let kept = world.git_in(&remote, &["rev-parse", "feature/x"])?;
    assert!(
        world
            .push()
            .await
            .unwrap_err()
            .to_string()
            .contains("rejected")
    );
    assert_eq!(world.git_in(&remote, &["rev-parse", "feature/x"])?, kept);
    Ok(())
}

mod review;
mod worktrees;
