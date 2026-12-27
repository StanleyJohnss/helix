//! Git in the Changes panel. It runs the owner's `git` and `gh` with their
//! sign-in, in the project's own folder, and only when the interface asks.
//! Reading takes no index lock. Nothing here forces a push or merges.

use crate::*;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};

mod patch;
mod review;
pub(crate) mod stats;
pub(crate) mod worktree;

const READ: Duration = Duration::from_secs(30);
/// Commits run hooks and pushes send data. The interface waits as long.
const WRITE: Duration = Duration::from_secs(570);
const CREATE: Duration = Duration::from_secs(100);
const OUTPUT: usize = 16 * 1024 * 1024;
const LISTED: usize = 1000;

/// Commands that change something and must not be cut off by a normal exit.
static WRITING: AtomicUsize = AtomicUsize::new(0);
static WRITES_FINISHED: Notify = Notify::const_new();

fn writing() -> bool {
    WRITING.load(Ordering::Acquire) > 0
}

pub async fn settle() {
    while writing() {
        WRITES_FINISHED.notified().await;
    }
}

struct Writing;

impl Writing {
    fn start() -> Self {
        WRITING.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if WRITING.fetch_sub(1, Ordering::Release) == 1 {
            WRITES_FINISHED.notify_one();
        }
    }
}

struct Tools {
    git: PathBuf,
    gh: PathBuf,
    /// Ends running commands when the service stops.
    stop: CancellationToken,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            git: "git".into(),
            gh: "gh".into(),
            stop: CancellationToken::new(),
        }
    }
}

pub async fn command(app: &App, op: &str, a: &Value) -> Result<Value> {
    let tools = Tools {
        stop: app.shutdown.clone(),
        ..Default::default()
    };
    if op.starts_with("worktree_") {
        return worktree::command(app, &tools, op, a).await;
    }
    let (folder, _lease) = worktree::git_folder(&app.db.lock(), a)?;
    act(&tools, op, &folder, a).await
}

/// Only folders the owner added to the project.
fn folder(db: &Connection, a: &Value) -> Result<PathBuf> {
    let id = required(a, "project")?;
    let main =
        find(db, "SELECT path FROM projects WHERE id=?", [id])?.context("Unknown project")?;
    let Some(path) = a["folder"].as_str().filter(|path| *path != main) else {
        return Ok(main.into());
    };
    ensure!(
        find(
            db,
            "SELECT path FROM project_folders WHERE project=? AND path=?",
            [id, path]
        )?
        .is_some(),
        "Project folder changed"
    );
    Ok(path.into())
}

async fn act(tools: &Tools, op: &str, folder: &Path, a: &Value) -> Result<Value> {
    let Some(repo) = Repo::open(tools, folder).await? else {
        ensure!(op == "status", "This folder is not a Git repository");
        return Ok(json!({"repo":false}));
    };
    let edit = patch::Editing::begin(&repo.root, op)?;
    match op {
        "status" => {}
        "diff" => return repo.diff(a).await,
        "stage_hunk" | "unstage_hunk" | "discard_hunk" | "stage_lines" | "unstage_lines" => {
            repo.edit(op, a).await?;
        }
        "stage" | "unstage" => repo.stage(op == "stage", a).await?,
        "commit" => repo.commit(a).await?,
        "push" => repo.push(a).await?,
        "history" => return repo.history(a).await,
        "commit_diff" => return repo.commit_diff(a).await,
        "pr_list" => return Ok(Repo::gh_result(repo.open_pulls(a).await)),
        "pr_view" => return repo.view_pull(a).await,
        "pr" => return repo.pull_request().await,
        "pr_create" => return repo.create_pull_request(a).await,
        _ => bail!("Unknown Git command"),
    }
    drop(edit);
    let mut state = repo.state().await?;
    repo.add_counts(&mut state).await;
    Ok(state.view(&repo.root))
}

struct Finished {
    ok: bool,
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

impl Finished {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).trim_end().to_owned()
    }

    /// What the tool said, for the owner. Hooks print to either stream, and
    /// the reason is usually at the end.
    fn failure(&self) -> String {
        let text = [&self.err, &self.out]
            .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() {
            return "The command failed without a message".into();
        }
        let skip = text.chars().count().saturating_sub(1800);
        let end: String = text.chars().skip(skip).collect();
        if skip > 0 { format!("…{end}") } else { end }
    }

    fn check(self) -> Result<Self> {
        ensure!(self.ok, "{}", self.failure());
        Ok(self)
    }
}

/// Keeps draining past the limit so the command never blocks on a full pipe.
fn collect(mut pipe: impl AsyncRead + Unpin + Send + 'static) -> (Arc<Mutex<Vec<u8>>>, Task) {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let sink = bytes.clone();
    let task = tokio::spawn(async move {
        let mut part = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = pipe.read(&mut part).await {
            let mut sink = sink.lock();
            if sink.len() <= OUTPUT {
                sink.extend_from_slice(&part[..n]);
            }
        }
    });
    (bytes, task)
}

type Task = tokio::task::JoinHandle<()>;

async fn run(
    mut command: Command,
    input: Option<Vec<u8>>,
    limit: Duration,
    stop: &CancellationToken,
) -> Result<Finished> {
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = command.spawn()?;
    let group = child.id().context("The command has no process")? as i32;
    let (out, mut out_task) = collect(child.stdout.take().context("No output")?);
    let (err, mut err_task) = collect(child.stderr.take().context("No output")?);
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // A command that stops early closes the pipe. Its status tells why.
        tokio::spawn(async move { stdin.write_all(&input).await });
    }
    let status = tokio::select! {
        status = child.wait() => Some(status?),
        _ = tokio::time::sleep(limit) => None,
        _ = stop.cancelled() => None,
    };
    let status = match status {
        Some(status) => status,
        None => {
            // Let git remove its lock files before it is killed.
            // SAFETY: the child leads its own process group and is not reaped yet.
            unsafe { libc::kill(-group, libc::SIGTERM) };
            if tokio::time::timeout(Duration::from_secs(3), child.wait())
                .await
                .is_err()
            {
                // SAFETY: the timed-out wait has not reaped the group leader.
                unsafe { libc::kill(-group, libc::SIGKILL) };
                let _ = child.wait().await;
            }
            ensure!(!stop.is_cancelled(), "Helix Service stopped");
            bail!(
                "Stopped after {} seconds without finishing",
                limit.as_secs()
            );
        }
    };
    // A hook or SSH can leave a process behind that holds the pipes open.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tokio::join!(&mut out_task, &mut err_task);
    })
    .await;
    out_task.abort();
    err_task.abort();
    let (out, err) = (
        std::mem::take(&mut *out.lock()),
        std::mem::take(&mut *err.lock()),
    );
    ensure!(
        out.len() <= OUTPUT,
        "The repository has too many changes to list"
    );
    Ok(Finished {
        ok: status.success(),
        code: status.code(),
        out,
        err,
    })
}

struct Repo<'a> {
    tools: &'a Tools,
    root: PathBuf,
}

/// Where a push would go, as shown to the owner.
struct Target {
    remote: String,
    urls: Vec<String>,
    /// Commits not there yet and commits only there, as of the last fetch or
    /// push. None before the first push.
    counts: Option<(u64, u64)>,
}

#[derive(Default)]
struct State {
    /// None on a detached HEAD.
    branch: Option<String>,
    /// None before the first commit.
    head: Option<String>,
    upstream: Option<String>,
    counts: Option<(u64, u64)>,
    subject: String,
    staged: Vec<Value>,
    unstaged: Vec<Value>,
    index: String,
    target: Option<Target>,
    /// The branch is set to push to an address that is not a named remote.
    elsewhere: Option<String>,
}

impl State {
    fn view(&self, root: &Path) -> Value {
        let list = |files: &[Value]| files.iter().take(LISTED).cloned().collect::<Vec<_>>();
        let push = self.target.as_ref().map(|target| {
            json!({"remote":target.remote,"urls":target.urls,"published":target.counts.is_some(),
                   "ahead":target.counts.map(|c| c.0),"behind":target.counts.map(|c| c.1)})
        });
        json!({"repo":true,"root":root,"branch":self.branch,"head":self.head,
               "upstream":self.upstream,"ahead":self.counts.map(|c| c.0),
               "behind":self.counts.map(|c| c.1),"subject":self.subject,"index":self.index,
               "staged":list(&self.staged),"staged_count":self.staged.len(),
               "unstaged":list(&self.unstaged),"unstaged_count":self.unstaged.len(),
               "push":push,"elsewhere":self.elsewhere})
    }
}

fn status_name(code: u8) -> &'static str {
    match code {
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        b'T' => "type",
        _ => "modified",
    }
}

/// `git status --porcelain=v2 --branch -z`.
fn parse_status(bytes: &[u8]) -> Result<State> {
    let mut state = State::default();
    let mut index = String::new();
    let text = String::from_utf8_lossy(bytes);
    let mut records = text.split('\0');
    while let Some(record) = records.next() {
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        match kind {
            "#" => match rest.split_once(' ') {
                Some(("branch.oid", oid)) if oid != "(initial)" => state.head = Some(oid.into()),
                Some(("branch.head", name)) if name != "(detached)" => {
                    state.branch = Some(name.into());
                }
                Some(("branch.upstream", name)) => state.upstream = Some(name.into()),
                Some(("branch.ab", counts)) => {
                    state.counts = counts.split_once(' ').and_then(|(ahead, behind)| {
                        Some((ahead[1..].parse().ok()?, behind[1..].parse().ok()?))
                    });
                }
                _ => {}
            },
            "1" | "2" => {
                let fields = if kind == "1" { 8 } else { 9 };
                let parts: Vec<&str> = rest.splitn(fields, ' ').collect();
                ensure!(
                    parts.len() == fields && parts[0].len() == 2,
                    "Unexpected answer from git status"
                );
                let path = parts[fields - 1];
                let from = (kind == "2").then(|| records.next().unwrap_or_default());
                let codes = parts[0].as_bytes();
                for (code, list) in [
                    (codes[0], &mut state.staged),
                    (codes[1], &mut state.unstaged),
                ] {
                    if code != b'.' {
                        // Git reports the old name once, for the side that renamed.
                        let from = from.filter(|_| matches!(code, b'R' | b'C'));
                        list.push(json!({"path":path,"status":status_name(code),"from":from}));
                    }
                }
                if codes[0] != b'.' {
                    // Mode and content in the index, so a later edit is noticed.
                    index.push_str(&format!(
                        "{}\0{}\0{}\0{path}\0{}\0",
                        parts[0].split_at(1).0,
                        parts[3],
                        parts[6],
                        from.unwrap_or_default()
                    ));
                }
            }
            "u" => {
                let path = rest
                    .splitn(10, ' ')
                    .nth(9)
                    .context("Unexpected answer from git status")?;
                state
                    .unstaged
                    .push(json!({"path":path,"status":"conflict"}));
            }
            "?" => state
                .unstaged
                .push(json!({"path":rest,"status":"untracked"})),
            _ => {}
        }
    }
    state.index = digest(format!("{:?}{:?}{index}", state.branch, state.head));
    Ok(state)
}

/// A remote address without a password or token in it.
fn shown(address: &str) -> String {
    match url::Url::parse(address) {
        Ok(mut url) if matches!(url.scheme(), "http" | "https") => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.to_string()
        }
        _ => address.to_owned(),
    }
}

/// The account in `git@host:owner/name.git` or `https://host/owner/name`.
fn owner(address: &str) -> Option<&str> {
    let mut parts = address.trim_end_matches('/').rsplit(['/', ':']);
    parts.next()?;
    parts.next().filter(|part| !part.is_empty())
}

impl<'a> Repo<'a> {
    async fn open(tools: &'a Tools, folder: &Path) -> Result<Option<Self>> {
        ensure!(folder.is_dir(), "The project folder is unavailable");
        let mut repo = Self {
            tools,
            root: folder.to_owned(),
        };
        let mut command = repo.git(false, &["rev-parse", "--show-toplevel"]).await?;
        command.env("LC_ALL", "C");
        let found = run(command, None, READ, &tools.stop)
            .await
            .map_err(|error| match error.downcast_ref::<std::io::Error>() {
                Some(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    anyhow::anyhow!("Git is not installed")
                }
                _ => error,
            })?;
        if !found.ok && String::from_utf8_lossy(&found.err).contains("not a git repository") {
            return Ok(None);
        }
        // The final LF belongs to rev-parse. Any preceding whitespace belongs
        // to the directory and trimming it could redirect writes to a sibling.
        let root = String::from_utf8(found.check()?.out).context("Expected a UTF-8 Git root")?;
        repo.root = root.strip_suffix('\n').unwrap_or(&root).into();
        Ok(Some(repo))
    }

    async fn tool(&self, tool: &Path, args: &[&str]) -> Result<Command> {
        let mut command = helix_worker::user_command(&self.root, tool).await?;
        // Nobody can answer a prompt. The tool says what is missing instead.
        command
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env("CLICOLOR_FORCE", "0");
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_PREFIX",
            "GH_FORCE_TTY",
        ] {
            command.env_remove(name);
        }
        Ok(command)
    }

    async fn git(&self, write: bool, args: &[&str]) -> Result<Command> {
        let mut all = vec![];
        if !write {
            all.extend(["--no-optional-locks", "-c", "core.fsmonitor=false"]);
        }
        all.extend(args);
        self.tool(&self.tools.git, &all).await
    }

    async fn read(&self, args: &[&str]) -> Result<Finished> {
        run(self.git(false, args).await?, None, READ, &self.tools.stop).await
    }

    async fn write(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<()> {
        self.change(self.git(true, args).await?, input).await
    }

    async fn change(&self, command: Command, input: Option<Vec<u8>>) -> Result<()> {
        let _writing = Writing::start();
        run(command, input, WRITE, &self.tools.stop)
            .await?
            .check()?;
        Ok(())
    }

    async fn file_status(&self) -> Result<State> {
        let listed = self
            .read(&[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=normal",
            ])
            .await?
            .check()?;
        parse_status(&listed.out)
    }

    async fn state(&self) -> Result<State> {
        let mut state = self.file_status().await?;
        if state.head.is_some() {
            state.subject = self.read(&["log", "-1", "--format=%s"]).await?.text();
        }
        if let (Some(branch), Some(_)) = (&state.branch, &state.head) {
            match self.target(branch).await? {
                Ok(target) => state.target = target,
                Err(address) => state.elsewhere = Some(address),
            }
        }
        Ok(state)
    }

    /// Always the branch of the same name, so a branch made from
    /// `origin/main` is never pushed to `main`.
    async fn target(&self, branch: &str) -> Result<Result<Option<Target>, String>> {
        let remotes = self.read(&["remote"]).await?.check()?.text();
        let remotes: Vec<&str> = remotes.lines().collect();
        let configured = self
            .read(&[
                "for-each-ref",
                "--format=%(push:remotename)",
                &format!("refs/heads/{branch}"),
            ])
            .await?
            .text();
        // `gh pr checkout` sets an address for a fork without a remote. Another
        // remote would be the wrong place.
        if !matches!(configured.as_str(), "" | "." | "origin")
            && !remotes.contains(&configured.as_str())
        {
            return Ok(Err(shown(&configured)));
        }
        let Some(remote) = [configured.as_str(), "origin"]
            .into_iter()
            .find(|name| remotes.contains(name))
            .or_else(|| remotes.first().copied().filter(|_| remotes.len() == 1))
        else {
            return Ok(Ok(None));
        };
        let urls = self
            .read(&["remote", "get-url", "--push", "--all", remote])
            .await?
            .check()?;
        let counts = self
            .read(&[
                "rev-list",
                "--left-right",
                "--count",
                &format!("refs/heads/{branch}...refs/remotes/{remote}/{branch}"),
                "--",
            ])
            .await?;
        Ok(Ok(Some(Target {
            remote: remote.to_owned(),
            urls: urls.text().lines().map(shown).collect(),
            counts: counts
                .text()
                .split_once('\t')
                .and_then(|(ahead, behind)| Some((ahead.parse().ok()?, behind.parse().ok()?)))
                .filter(|_| counts.ok),
        })))
    }

    async fn stage(&self, add: bool, a: &Value) -> Result<()> {
        if a["all"] == true {
            // A path keeps `reset` from ending a merge in progress.
            let args: &[&str] = if add {
                &["add", "-A", "--", "."]
            } else {
                &["reset", "-q", "--", "."]
            };
            return self.write(args, None).await;
        }
        let paths = a["paths"]
            .as_array()
            .filter(|paths| !paths.is_empty())
            .context("Choose files")?
            .iter()
            .map(|path| {
                path.as_str()
                    .filter(|path| !path.is_empty() && !path.contains('\0'))
            })
            .collect::<Option<Vec<_>>>()
            .context("Invalid file path")?;
        let mut args = if add {
            vec!["add", "-A"]
        } else {
            vec!["reset", "-q"]
        };
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        let mut command = self.git(true, &args).await?;
        // Names, not patterns. Only here: hooks would inherit it.
        command.env("GIT_LITERAL_PATHSPECS", "1");
        self.change(command, Some(paths.join("\0").into_bytes()))
            .await
    }

    /// Commits the index the owner saw. `index` changes when a task stages
    /// something else or commits meanwhile.
    async fn commit(&self, a: &Value) -> Result<()> {
        let message = required(a, "message")?.trim();
        ensure!(!message.is_empty(), "Write a commit message");
        ensure!(message.len() <= 64 * 1024, "The commit message is too long");
        let state = self.state().await?;
        ensure!(
            state.index == required(a, "index")?,
            "The staged files changed. Check them and commit again"
        );
        self.write(&["commit", "--file=-"], Some(message.into()))
            .await
    }

    /// Pushes to the remote and branch that were on screen.
    async fn push(&self, a: &Value) -> Result<()> {
        let state = self.state().await?;
        let target = state
            .target
            .as_ref()
            .context("This branch has nowhere to push")?;
        let branch = state
            .branch
            .as_deref()
            .context("Check out a branch first")?;
        ensure!(
            branch == required(a, "branch")?
                && state.head.as_deref() == a["head"].as_str()
                && target.remote == required(a, "remote")?
                && json!(target.urls) == a["urls"],
            "The branch or its remote changed. Check them and push again"
        );
        let refs = format!("refs/heads/{branch}:refs/heads/{branch}");
        let mut args = vec!["push", "--no-force", "--no-follow-tags", "--no-progress"];
        // Leave an upstream the owner chose as it is.
        if state.upstream.is_none() {
            args.push("--set-upstream");
        }
        args.extend(["--", &target.remote, &refs]);
        self.write(&args, None).await
    }

    async fn gh(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<Finished> {
        self.gh_within(READ, args, input).await
    }

    async fn gh_within(
        &self,
        limit: Duration,
        args: &[&str],
        input: Option<Vec<u8>>,
    ) -> Result<Finished> {
        let command = self.tool(&self.tools.gh, args).await?;
        run(command, input, limit, &self.tools.stop).await
    }

    /// The repository `gh` opens pull requests in, including on a detached HEAD.
    async fn repository(&self) -> Result<Value> {
        let found = self
            .gh(
                &[
                    "repo",
                    "view",
                    "--json",
                    "nameWithOwner,url,defaultBranchRef",
                ],
                None,
            )
            .await?
            .check()?;
        let found: Value =
            serde_json::from_slice(&found.out).context("Unexpected answer from gh")?;
        let name = s(&found["nameWithOwner"]);
        let host = url::Url::parse(s(&found["url"]))
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .context("Unexpected answer from gh")?;
        Ok(
            json!({"name":name,"host":host,"id":format!("{host}/{name}"),
                   "default":found["defaultBranchRef"]["name"]}),
        )
    }

    /// The repository and this branch's name there.
    async fn base(&self, state: &State) -> Result<(Value, String)> {
        let branch = state
            .branch
            .as_deref()
            .context("Check out a branch first")?;
        let mut repo = self.repository().await?;
        let name = s(&repo["name"]);
        // From a fork, GitHub needs the account that holds the branch.
        let home = name.split('/').next().unwrap_or_default();
        let mut holder = home.to_owned();
        if let Some(address) = state.target.as_ref().and_then(|t| t.urls.first())
            && let Some(account) = owner(address).filter(|a| !a.eq_ignore_ascii_case(home))
        {
            // The address may still carry the name from before a transfer.
            let args = ["repo", "view", address, "--json", "nameWithOwner"];
            let found = self.gh(&args, None).await?;
            let current = serde_json::from_slice::<Value>(&found.out).unwrap_or_default();
            holder = s(&current["nameWithOwner"])
                .split_once('/')
                .map_or(account, |(account, _)| account)
                .to_owned();
        }
        let head = if holder.eq_ignore_ascii_case(home) {
            branch.to_owned()
        } else {
            format!("{holder}:{branch}")
        };
        repo["holder"] = json!(holder);
        Ok((repo, head))
    }

    async fn pull_request(&self) -> Result<Value> {
        let state = self.state().await?;
        Ok(Self::gh_result(self.read_pull_request(&state).await))
    }

    /// Problems with `gh` itself are part of the answer: the rest of the panel
    /// works without it.
    fn gh_result(reply: Result<Value>) -> Value {
        match reply {
            Ok(value) => value,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                json!({"installed":false})
            }
            Err(error) => json!({"installed":true,"error":clip(&error.to_string(), 1000)}),
        }
    }

    async fn read_pull_request(&self, state: &State) -> Result<Value> {
        let (repo, head) = self.base(state).await?;
        let id = s(&repo["id"]);
        // A number given to `gh pr view` is always a pull request, so a branch
        // named `123` has to be looked up by its name.
        let branch = head
            .rsplit_once(':')
            .map_or(head.as_str(), |(_, branch)| branch);
        let listed = self
            .gh(
                &[
                    "pr",
                    "list",
                    "--repo",
                    id,
                    "--head",
                    branch,
                    "--state",
                    "all",
                    "--json",
                    "number,state,headRepositoryOwner",
                ],
                None,
            )
            .await?
            .check()?;
        let listed: Vec<Value> =
            serde_json::from_slice(&listed.out).context("Unexpected answer from gh")?;
        let own: Vec<&Value> = listed
            .iter()
            .filter(|pr| {
                s(&pr["headRepositoryOwner"]["login"]).eq_ignore_ascii_case(s(&repo["holder"]))
            })
            .collect();
        // The open one, else the newest.
        let Some(number) = own
            .iter()
            .find(|pr| pr["state"] == "OPEN")
            .or(own.first())
            .map(|pr| pr["number"].to_string())
        else {
            return Ok(json!({"installed":true,"repo":repo,"head":head,"pr":null}));
        };
        let fields = "number,title,url,state,isDraft,baseRefName,reviewDecision,statusCheckRollup,reviews,comments";
        let found = self
            .gh(
                &["pr", "view", &number, "--repo", id, "--json", fields],
                None,
            )
            .await?;
        let pr: Value =
            serde_json::from_slice(&found.check()?.out).context("Unexpected answer from gh")?;
        let mut comments = vec![];
        let mut note = Value::Null;
        match self.threads(&repo, &pr["number"]).await {
            Ok(list) => comments.extend(list),
            Err(error) => {
                note = json!(format!(
                    "Comments on lines are missing: {}",
                    clip(&error.to_string(), 300)
                ));
            }
        }
        for (list, date) in [("reviews", "submittedAt"), ("comments", "createdAt")] {
            for item in pr[list].as_array().into_iter().flatten() {
                if !s(&item["body"]).trim().is_empty() {
                    comments.push(json!({"author":item["author"]["login"],"body":item["body"],
                                         "date":item[date],"url":item["url"],"state":item["state"]}));
                }
            }
        }
        let total = comments.len();
        comments.truncate(200);
        let checks: Vec<Value> = pr["statusCheckRollup"]
            .as_array()
            .into_iter()
            .flatten()
            .map(check)
            .collect();
        Ok(json!({"installed":true,"repo":repo,"head":head,"note":note,
                  "pr":{"number":pr["number"],"title":pr["title"],"url":pr["url"],
                        "state":pr["state"],"draft":pr["isDraft"],"base":pr["baseRefName"],
                        "decision":pr["reviewDecision"],"checks":checks,
                        "comments":comments,"comment_count":total}}))
    }

    /// Unresolved comments on lines. `gh pr view` does not return them.
    async fn threads(&self, repo: &Value, number: &Value) -> Result<Vec<Value>> {
        const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(last:100){nodes{isResolved isOutdated path line comments(first:30){nodes{author{login} body url createdAt}}}}}}}";
        let (owner, name) = s(&repo["name"])
            .split_once('/')
            .context("Unexpected repository name")?;
        let answer = self
            .gh(
                &[
                    "api",
                    "graphql",
                    "--hostname",
                    s(&repo["host"]),
                    "-f",
                    &format!("query={QUERY}"),
                    "-f",
                    &format!("owner={owner}"),
                    "-f",
                    &format!("name={name}"),
                    "-F",
                    &format!("number={number}"),
                ],
                None,
            )
            .await?
            .check()?;
        let answer: Value =
            serde_json::from_slice(&answer.out).context("Unexpected answer from gh")?;
        let threads = answer["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
            .as_array()
            .context("Unexpected answer from gh")?;
        Ok(threads
            .iter()
            .filter(|thread| thread["isResolved"] != true)
            .flat_map(|thread| {
                thread["comments"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| {
                        json!({"author":item["author"]["login"],"body":item["body"],
                               "date":item["createdAt"],"url":item["url"],"path":thread["path"],
                               "line":thread["line"],"outdated":thread["isOutdated"]})
                    })
            })
            .collect())
    }

    /// Opens a pull request between the repository and branches on screen.
    async fn create_pull_request(&self, a: &Value) -> Result<Value> {
        let title = required(a, "title")?.trim();
        ensure!(!title.is_empty(), "Write a title");
        let base = required(a, "base")?.trim();
        ensure!(!base.is_empty(), "Choose a base branch");
        let state = self.state().await?;
        let (repo, head) = self.base(&state).await?;
        ensure!(
            head == required(a, "head")? && repo["id"] == a["repo"],
            "The branch or repository changed. Check them and try again"
        );
        let mut args = vec![
            "pr".to_owned(),
            "create".into(),
            format!("--repo={}", s(&repo["id"])),
            format!("--head={head}"),
            format!("--base={base}"),
            format!("--title={title}"),
            "--body-file=-".into(),
        ];
        if a["draft"] == true {
            args.push("--draft".into());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let body = a["body"].as_str().unwrap_or_default();
        let made = {
            let _writing = Writing::start();
            self.gh_within(CREATE, &args, Some(body.into()))
                .await?
                .check()?
                .text()
        };
        Ok(json!({"url":made.lines().last()}))
    }
}

/// A check run or a commit status, as one of four states.
fn check(item: &Value) -> Value {
    let status = item["status"].as_str();
    let result = item["conclusion"]
        .as_str()
        .filter(|text| !text.is_empty())
        .or(item["state"].as_str())
        .unwrap_or_default();
    let state = if status.is_some_and(|status| status != "COMPLETED") {
        "pending"
    } else {
        match result {
            "SUCCESS" => "passed",
            "NEUTRAL" | "SKIPPED" => "skipped",
            "PENDING" | "EXPECTED" | "" => "pending",
            _ => "failed",
        }
    };
    let name = item["name"].as_str().or(item["context"].as_str());
    let url = item["detailsUrl"].as_str().or(item["targetUrl"].as_str());
    json!({"name":name,"workflow":item["workflowName"],"state":state,"url":url})
}

#[cfg(test)]
mod tests;
