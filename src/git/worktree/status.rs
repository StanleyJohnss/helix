//! Worktree state is local. No fetch or GitHub request is needed to view it.
use super::*;

pub(super) async fn one(app: &App, tools: &Tools, tree: Tree) -> Result<Value> {
    let row = describe(app, tools, &tree).await?;
    Ok(json!({"repo":true, "worktree":row}))
}

pub(super) async fn list(
    app: &App,
    tools: &Tools,
    repo: Option<&Repo<'_>>,
    project: &str,
    branches_only: bool,
) -> Result<Value> {
    let mut branches = vec![];
    let mut current = None;
    if let Some(repo) = repo {
        let names = repo
            .read(&[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads",
                "refs/remotes",
            ])
            .await?
            .check()?
            .text();
        branches = names
            .lines()
            .filter(|s| !s.ends_with("/HEAD"))
            .map(str::to_owned)
            .collect();
        let head = repo
            .read(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .await?;
        if head.ok {
            current = Some(head.text());
        }
    }
    if branches_only {
        return Ok(json!({"repo":repo.is_some(),"branches":branches,"current":current}));
    }
    let ids = rows(
        &app.db.lock(),
        "SELECT json_quote(id) FROM chat_worktrees WHERE project=? ORDER BY rowid DESC",
        [project],
    )?;
    let mut worktrees = vec![];
    for id in ids {
        let tree = Tree::find(&app.db.lock(), "id", s(&id))?;
        if let Some(tree) = tree {
            worktrees.push(describe(app, tools, &tree).await?);
        }
    }
    Ok(json!({"repo":repo.is_some(),"branches":branches,"current":current,"worktrees":worktrees}))
}

pub(super) async fn describe(app: &App, tools: &Tools, tree: &Tree) -> Result<Value> {
    let mut row = tree.row();
    let (active, draft) = {
        let db = app.db.lock();
        (
            tree.busy(app, &db)?,
            tree.thread.is_some()
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?)",
                    [&tree.thread],
                    |r| r.get::<_, bool>(0),
                )?,
        )
    };
    row["active"] = json!(active);
    row["draft"] = json!(draft);
    row["removable"] = json!(false);
    if matches!(tree.phase.as_str(), "adding" | "removing") {
        row["reason"] = json!("A worktree operation is in progress.");
        return Ok(row);
    }
    let state = if tree.path.try_exists()? {
        inspect(tools, tree).await
    } else {
        // Nothing on disk is removed when explicitly forgetting a missing
        // checkout. A branch or a worktree moved by hand stays in Git.
        Ok(json!({"missing":true,"removable":true,
            "error":"The worktree is no longer at this path. Removing it here only clears the chat binding."}))
    };
    match state {
        Ok(state) => {
            if tree.phase == "interrupted" && state["missing"] != true {
                // A crash can land between Git's success and the SQLite commit.
                // Recover only the checkout whose two Git links still agree.
                let identity = tree.identity()?;
                app.transaction(|db| {
                    db.execute(
                        "UPDATE chat_worktrees SET phase='ready',identity=? WHERE id=? AND phase='interrupted'",
                        params![identity,tree.id],
                    )?;
                    tree.touch(db)
                })?;
                row["phase"] = json!("ready");
            }
            for (name, value) in state.as_object().context("Invalid worktree status")? {
                row[name] = value.clone();
            }
        }
        Err(err) => {
            row["error"] = json!(format!("{err:#}"));
            row["reason"] = row["error"].clone();
        }
    }
    if active {
        row["removable"] = json!(false);
        row["reason"] = json!("Finish the chat's active work before removing its worktree.");
    }
    Ok(row)
}

pub(super) async fn inspect(tools: &Tools, tree: &Tree) -> Result<Value> {
    tree.identity()?;
    let repo = Repo {
        tools,
        root: tree.path.clone(),
    };
    let listing = repo
        .read(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
            "--ignored=matching",
            "--ignore-submodules=none",
        ])
        .await?
        .check()?;
    let state = parse_status(&listing.out)?;
    let dirty = !state.staged.is_empty() || !state.unstaged.is_empty();
    let ignored = listing
        .out
        .split(|&b| b == 0)
        .any(|line| line.starts_with(b"! "));
    let head = state.head.context("The worktree has no commit")?;
    let base = tree.base_ref.as_deref().unwrap_or(&tree.base_sha);
    let range = format!("{base}..{head}");
    let count = repo.read(&["rev-list", "--count", &range, "--"]).await?;
    let ahead = if count.ok {
        count.text().parse::<u64>()?
    } else {
        // Even after a base branch disappears, the original commit still
        // names the starting point. The worktree branch is never deleted.
        repo.read(&[
            "rev-list",
            "--count",
            &format!("{}..{head}", tree.base_sha),
            "--",
        ])
        .await?
        .check()?
        .text()
        .parse::<u64>()?
    };
    let merged = ahead == 0;
    let pushed = !repo
        .read(&[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            &format!("--contains={head}"),
            "refs/remotes",
        ])
        .await?
        .check()?
        .out
        .is_empty();
    let reason = if state.branch.as_deref() != Some(tree.branch.as_str()) {
        Some(format!(
            "Switch back to {} before removing this worktree.",
            tree.branch
        ))
    } else if dirty {
        Some(
            "Commit or move all changes, including untracked files, before removing this worktree."
                .into(),
        )
    } else if ignored {
        Some("This worktree contains ignored files. Move or remove them before removing it.".into())
    } else if !pushed && !merged {
        Some("Push or merge this branch before removing its worktree.".into())
    } else {
        None
    };
    Ok(
        json!({"head":head,"branch":state.branch,"created_branch":tree.branch,
              "ahead":ahead,"pushed":pushed,"merged":merged,"dirty":dirty,"ignored":ignored,
              "removable":reason.is_none(),"reason":reason}),
    )
}

/// Git's own clean check ignores assume-unchanged and skip-worktree edits.
/// Check the actual files against a fresh index only on removal. Check
/// deletions separately with the real index so sparse paths may stay absent.
pub(super) async fn check_hidden_edits(repo: &Repo<'_>, head: &str) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    for operation in [
        &["read-tree", head][..],
        &[
            "diff",
            "--quiet",
            "--no-ext-diff",
            "--diff-filter=d",
            "--ignore-submodules=none",
            "--",
        ],
    ] {
        let mut args = vec![
            "-c",
            "core.sparseCheckout=false",
            "-c",
            "core.ignoreStat=false",
        ];
        args.extend_from_slice(operation);
        let mut command = repo.git(false, &args).await?;
        command.env("GIT_INDEX_FILE", &index);
        let result = run(command, None, WRITE, &repo.tools.stop).await?;
        ensure!(
            result.ok,
            "Git could not verify that all tracked files are clean. Check for edits hidden by assume-unchanged or skip-worktree."
        );
    }
    // A clean filter or an editor can create files during the diff. Do not
    // apply ignore rules here: Git's own worktree removal skips ignored files.
    // ls-files --deleted honors skip-worktree, but not assume-unchanged.
    let extra = repo
        .read(&[
            "ls-files",
            "--deleted",
            "--others",
            "--directory",
            "--no-empty-directory",
            "-z",
        ])
        .await?
        .check()?;
    ensure!(
        extra.out.is_empty(),
        "Check for deleted, untracked or ignored files before removing this worktree."
    );
    Ok(())
}
