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

    fn fake_gh(&mut self, script: &str) -> Result<PathBuf> {
        let path = self.tmp.path().join("gh");
        let log = self.tmp.path().join("gh.log");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nLOG='{}'\nprintf '%s\\n' \"$*\" >> \"$LOG\"\n{script}\n",
                log.display()
            ),
        )?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        self.tools.gh = path;
        Ok(log)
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
async fn a_plain_folder_is_not_a_repository() -> Result<()> {
    let world = World::new().await?;
    let plain = world.tmp.path().join("plain");
    fs::create_dir(&plain)?;
    let shown = act(&world.tools, "status", &plain, &json!({})).await?;
    assert_eq!(shown, json!({"repo":false}));
    assert!(
        act(&world.tools, "commit", &plain, &json!({}))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn files_move_between_the_index_and_the_folder() -> Result<()> {
    let world = World::new().await?;
    // Before the first commit, and with names that look like patterns.
    world.put("a b.txt", "one\n")?;
    world.put("*.txt", "star\n")?;
    let shown = world.act("stage", json!({"paths":["*.txt"]})).await?;
    assert_eq!(files(&shown["staged"]), [("*.txt", "added")]);
    assert_eq!(files(&shown["unstaged"]), [("a b.txt", "untracked")]);
    assert_eq!(shown["head"], Value::Null);
    let shown = world.act("unstage", json!({"paths":["*.txt"]})).await?;
    assert_eq!(shown["staged"], json!([]));

    let shown = world.commit("#12 keeps its number").await?;
    assert_eq!(
        (&shown["staged_count"], &shown["unstaged_count"]),
        (&json!(0), &json!(0))
    );
    assert_eq!(
        world.git(&["log", "-1", "--format=%B"])?,
        "#12 keeps its number"
    );

    // One file on both sides, a rename and a deletion.
    world.put("a b.txt", "two\n")?;
    world.act("stage", json!({"paths":["a b.txt"]})).await?;
    world.put("a b.txt", "three\n")?;
    world.git(&["mv", "*.txt", "название.txt"])?;
    let shown = world.status().await?;
    assert_eq!(
        files(&shown["staged"]),
        [("a b.txt", "modified"), ("название.txt", "renamed")]
    );
    assert_eq!(files(&shown["unstaged"]), [("a b.txt", "modified")]);
    let renamed = shown["staged"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["status"] == "renamed");
    assert_eq!(renamed.unwrap()["from"], "*.txt");
    let shown = world
        .act("unstage", json!({"paths":["название.txt","*.txt"]}))
        .await?;
    assert_eq!(
        files(&shown["unstaged"]),
        [
            ("*.txt", "deleted"),
            ("a b.txt", "modified"),
            ("название.txt", "untracked")
        ]
    );
    assert!(
        world
            .act("stage", json!({"paths":["../outside"]}))
            .await
            .is_err()
    );
    Ok(())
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
async fn a_hook_can_refuse_and_its_words_are_shown() -> Result<()> {
    let world = World::new().await?;
    let hook = world.dir().join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap())?;
    world.put("bad.py", "x\n")?;
    world.act("stage", json!({"paths":["bad.py"]})).await?;
    // Patterns in a hook mean what they mean in a terminal.
    fs::write(
        &hook,
        "#!/bin/sh\ntest -z \"$(git diff --cached --name-only -- '*.py')\" || { echo no python; exit 1; }\n",
    )?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    let error = world.commit("First").await.unwrap_err();
    assert!(error.to_string().contains("no python"), "{error}");
    // The hook also leaves a process behind that keeps the output open.
    fs::write(
        &hook,
        "#!/bin/sh\nsleep 20 &\necho 'Run the formatter first'\nexit 1\n",
    )?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    world.put("a.txt", "one\n")?;
    let started = std::time::Instant::now();
    let error = world.commit("First").await.unwrap_err();
    assert!(
        error.to_string().contains("Run the formatter first"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    Ok(())
}

#[tokio::test]
async fn unstaging_everything_keeps_a_merge() -> Result<()> {
    let world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    world.git(&["checkout", "-q", "-b", "side"])?;
    world.put("a.txt", "side\n")?;
    world.put("b.txt", "side\n")?;
    world.commit("Side").await?;
    world.git(&["checkout", "-q", "main"])?;
    world.put("a.txt", "main\n")?;
    world.commit("Main").await?;
    assert!(world.git(&["merge", "side"]).is_err());
    let shown = world.status().await?;
    assert_eq!(files(&shown["unstaged"]), [("a.txt", "conflict")]);
    assert_eq!(files(&shown["staged"]), [("b.txt", "added")]);
    let args = json!({"message":"Merge","index":shown["index"]});
    assert!(world.act("commit", args).await.is_err());
    world.act("unstage", json!({"all":true})).await?;
    assert!(world.dir().join(".git/MERGE_HEAD").exists());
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

#[tokio::test]
async fn a_detached_head_has_nowhere_to_push() -> Result<()> {
    let world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    world.remote()?;
    world.git(&["checkout", "-q", "--detach"])?;
    let shown = world.status().await?;
    assert_eq!(
        (&shown["branch"], &shown["push"]),
        (&Value::Null, &Value::Null)
    );
    assert!(world.act("push", json!({})).await.is_err());

    // `gh pr checkout` of a fork without a remote.
    world.git(&["checkout", "-q", "-b", "patch"])?;
    let fork = "https://me:token@github.com/someone/project.git";
    world.git(&["config", "branch.patch.remote", fork])?;
    world.git(&["config", "branch.patch.pushRemote", fork])?;
    let shown = world.status().await?;
    assert_eq!(shown["push"], Value::Null);
    assert_eq!(shown["elsewhere"], "https://github.com/someone/project.git");
    Ok(())
}

#[tokio::test]
async fn pull_requests_need_gh_and_say_so() -> Result<()> {
    let mut world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    assert_eq!(
        world.act("pr", json!({})).await?,
        json!({"installed":false})
    );
    world
        .fake_gh("echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4")?;
    let shown = world.act("pr", json!({})).await?;
    assert_eq!(shown["installed"], true);
    assert!(s(&shown["error"]).contains("gh auth login"), "{shown}");
    Ok(())
}

const REPO: &str = r#"case "$1 $2" in
"repo view") case "$3" in *Someone*) echo '{"nameWithOwner":"Renamed/project"}'; exit;; esac
echo '{"nameWithOwner":"Team/project","url":"https://github.com/Team/project","defaultBranchRef":{"name":"main"}}'; exit;;
esac
"#;

#[tokio::test]
async fn a_pull_request_is_created_as_shown() -> Result<()> {
    let mut world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    world.remote()?;
    world.git(&["checkout", "-q", "-b", "feature/x"])?;
    world.push().await?;
    let log = world.fake_gh(&format!(
        r#"{REPO}case "$1 $2" in
"pr list") echo '[{{"number":3,"state":"OPEN","headRepositoryOwner":{{"login":"stranger"}}}}]';;
"pr create") cat >> "$LOG"; echo https://github.com/Team/project/pull/7;;
esac"#
    ))?;
    let shown = world.act("pr", json!({})).await?;
    assert_eq!(shown["pr"], Value::Null);
    assert_eq!(shown["repo"]["id"], "github.com/Team/project");
    assert_eq!(shown["repo"]["default"], "main");
    let mut args = json!({"title":"--web","body":"Line one\nLine two","base":"main","draft":true,
                          "head":shown["head"],"repo":shown["repo"]["id"]});
    let made = world.act("pr_create", args.clone()).await?;
    assert_eq!(made["url"], "https://github.com/Team/project/pull/7");
    let calls = fs::read_to_string(&log)?;
    assert!(
        calls.contains(
            "pr create --repo=github.com/Team/project --head=feature/x --base=main --title=--web --body-file=- --draft\nLine one\nLine two"
        ),
        "{calls}"
    );
    args["repo"] = json!("github.com/other/project");
    assert!(world.act("pr_create", args).await.is_err());
    assert_eq!(fs::read_to_string(&log)?.matches("pr create").count(), 1);

    // A branch in a fork carries the account that holds it.
    world.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "git@github.com:Someone/project.git",
    ])?;
    assert_eq!(
        world.act("pr", json!({})).await?["head"],
        "Renamed:feature/x"
    );
    Ok(())
}

#[tokio::test]
async fn checks_and_open_comments_are_listed() -> Result<()> {
    let mut world = World::new().await?;
    world.put("a.txt", "one\n")?;
    world.commit("First").await?;
    let script = format!(
        r#"{REPO}case "$1 $2" in
"pr list") echo '[{{"number":9,"state":"CLOSED","headRepositoryOwner":{{"login":"team"}}}},{{"number":7,"state":"OPEN","headRepositoryOwner":{{"login":"Team"}}}}]';;
"pr view") [ "$3" = 7 ] || exit 1; cat <<'J'
{{"number":7,"title":"Add x","url":"https://github.com/Team/project/pull/7","state":"OPEN","isDraft":false,
"baseRefName":"main","reviewDecision":"CHANGES_REQUESTED",
"statusCheckRollup":[
{{"name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://ci/1"}},
{{"name":"lint","status":"IN_PROGRESS","conclusion":""}},
{{"name":"docs","status":"COMPLETED","conclusion":"SKIPPED"}},
{{"context":"deploy","state":"SUCCESS","targetUrl":"https://ci/2"}}],
"reviews":[{{"author":{{"login":"ann"}},"body":"","state":"APPROVED"}},
{{"author":{{"login":"bob"}},"body":"Needs a test","state":"CHANGES_REQUESTED","submittedAt":"2026-12-01T10:00:00Z"}}],
"comments":[{{"author":{{"login":"cat"}},"body":"Nice","createdAt":"2026-12-02T10:00:00Z","url":"https://c/1"}}]}}
J
;;
"api graphql") THREADS;;
esac"#
    );
    let threads = r#"cat <<'J'
{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
{"isResolved":true,"path":"a.txt","line":1,"comments":{"nodes":[{"author":{"login":"ann"},"body":"Done"}]}},
{"isResolved":false,"isOutdated":false,"path":"a.txt","line":4,"comments":{"nodes":[{"author":null,"body":"Rename this","url":"https://c/2","createdAt":"2026-12-01T10:00:00Z"}]}}]}}}}}
J"#;
    world.fake_gh(&script.replace("THREADS", &format!("{threads}\n")))?;
    let shown = world.act("pr", json!({})).await?;
    let pr = &shown["pr"];
    let states: Vec<_> = pr["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| (s(&check["name"]), s(&check["state"])))
        .collect();
    assert_eq!(
        states,
        [
            ("test", "failed"),
            ("lint", "pending"),
            ("docs", "skipped"),
            ("deploy", "passed")
        ]
    );
    let bodies: Vec<_> = pr["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (s(&c["body"]), c["path"].as_str(), c["line"].as_u64()))
        .collect();
    assert_eq!(
        bodies,
        [
            ("Rename this", Some("a.txt"), Some(4)),
            ("Needs a test", None, None),
            ("Nice", None, None)
        ]
    );

    // Without the line comments, the rest still shows.
    world.fake_gh(&script.replace("THREADS", "echo 'HTTP 502' >&2; exit 1"))?;
    let shown = world.act("pr", json!({})).await?;
    assert_eq!(shown["pr"]["comments"].as_array().unwrap().len(), 2);
    assert!(s(&shown["note"]).contains("HTTP 502"), "{shown}");
    Ok(())
}

#[tokio::test]
async fn stopping_the_service_ends_git_cleanly() -> Result<()> {
    let world = World::new().await?;
    let hook = world.dir().join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap())?;
    fs::write(&hook, "#!/bin/sh\ntouch started\nsleep 30\n")?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    world.put("a.txt", "one\n")?;
    let shown = world.act("stage", json!({"all":true})).await?;
    let stop = async {
        while !world.dir().join("started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(writing());
        world.tools.stop.cancel();
    };
    let args = json!({"message":"First","index":shown["index"]});
    let (done, ()) = tokio::join!(world.act("commit", args), stop);
    assert!(done.unwrap_err().to_string().contains("stopped"));
    assert!(!world.dir().join(".git/index.lock").exists());
    Ok(())
}

#[test]
fn addresses_are_shown_without_secrets() {
    assert_eq!(
        shown("https://me:token@github.com/team/project.git"),
        "https://github.com/team/project.git"
    );
    assert_eq!(
        shown("git@github.com:team/project.git"),
        "git@github.com:team/project.git"
    );
    assert_eq!(owner("git@github.com:team/project.git"), Some("team"));
    assert_eq!(owner("https://github.com/team/project/"), Some("team"));
}

#[tokio::test]
async fn protected_mode_and_other_folders_are_refused() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let project =
        commands::handle(&app, "project.create", &json!({"name":"Tests"}), &uuid()).await?;
    let ask = |op: &'static str, a: Value| {
        let app = app.clone();
        async move { commands::handle(&app, op, &a, &uuid()).await }
    };
    let id = &project["id"];
    assert_eq!(
        ask("git.status", json!({"project":id})).await?["repo"],
        false
    );
    assert!(
        ask("git.status", json!({"project":id,"folder":"/tmp"}))
            .await
            .is_err()
    );
    app.db
        .lock()
        .execute("UPDATE service_settings SET protected=1", [])?;
    assert_eq!(
        ask("git.status", json!({"project":id})).await?,
        json!({"protected":true})
    );
    let error = ask("git.stage", json!({"project":id,"all":true}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Protected Mode"), "{error}");
    Ok(())
}

mod review;
mod worktrees;
