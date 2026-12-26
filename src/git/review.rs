//! On-demand history and pull request review. Both return a single unified
//! diff and its files in patch order, ready for the same native viewer.
use super::*;

fn page(a: &Value) -> Result<(usize, usize)> {
    let field = |key: &str, default: usize| {
        if a[key].is_null() {
            Ok(default)
        } else {
            a[key].as_u64().map(|n| n as usize).context("Invalid page")
        }
    };
    let (offset, limit) = (field("offset", 0)?, field("limit", 30)?);
    ensure!(
        limit > 0
            && offset
                .checked_add(limit)
                .and_then(|n| n.checked_add(1))
                .is_some(),
        "Invalid page"
    );
    Ok((offset, limit))
}

fn commit_id(id: &str) -> Result<&str> {
    ensure!(
        matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Choose a commit from History"
    );
    Ok(id)
}

fn summary(pr: &Value) -> Value {
    json!({"number":pr["number"],"title":pr["title"],"url":pr["url"],"draft":pr["isDraft"],
           "base":pr["baseRefName"],"branch":pr["headRefName"],"head":pr["headRefOid"],
           "author":pr["author"]["login"]})
}

impl Repo<'_> {
    pub(super) async fn history(&self, a: &Value) -> Result<Value> {
        let (offset, limit) = page(a)?;
        // Following pages stay anchored even when a commit arrives in between.
        let tip = if a["head"].is_null() {
            let tip = self
                .read(&["rev-parse", "--quiet", "--verify", "HEAD"])
                .await?;
            if !tip.ok && tip.err.is_empty() {
                return Ok(json!({"head":null,"commits":[],"more":false}));
            }
            tip.check()?.text()
        } else {
            required(a, "head")?.to_owned()
        };
        let log = self
            .read(&[
                "log",
                "--no-show-signature",
                "--no-color",
                "--no-notes",
                "-z",
                "--format=%H%x00%h%x00%an%x00%at%x00%s",
                "--encoding=UTF-8",
                &format!("--skip={offset}"),
                &format!("--max-count={}", limit + 1),
                commit_id(&tip)?,
                "--",
            ])
            .await?
            .check()?;
        let text = String::from_utf8_lossy(&log.out);
        let mut fields = text.split_terminator('\0');
        let mut commits = Vec::new();
        while let Some(sha) = fields.next() {
            let mut take = || fields.next().context("Unexpected answer from git log");
            commits.push(json!({"sha":sha,"short":take()?,"author":take()?,
                "time":take()?.parse::<i64>()?,"subject":take()?}));
        }
        let more = commits.len() > limit;
        commits.truncate(limit);
        Ok(json!({"head":tip,"commits":commits,"more":more}))
    }

    pub(super) async fn commit_diff(&self, a: &Value) -> Result<Value> {
        let id = commit_id(required(a, "sha")?)?;
        let object = format!("{id}^{{commit}}");
        let mut args = patch::diff_args("show");
        // Show a merge against its first parent. Combined diffs have a
        // different row format and can hide changes introduced by the merge.
        args.extend([
            "--format=",
            "--no-notes",
            "--no-show-signature",
            "--root",
            "--diff-merges=first-parent",
            "--find-renames",
            &object,
            "--",
        ]);
        let patch = self.read(&args).await?.check()?.out;
        let files = self.patch_files(&patch).await?;
        Ok(json!({"patch":String::from_utf8_lossy(&patch),"files":files}))
    }

    pub(super) async fn open_pulls(&self, a: &Value) -> Result<Value> {
        let (offset, limit) = page(a)?;
        let repo = self.repository().await?;
        let result = self
            .gh(
                &[
                    "pr",
                    "list",
                    "--repo",
                    s(&repo["id"]),
                    "--state",
                    "open",
                    "--limit",
                    &(offset + limit + 1).to_string(),
                    "--json",
                    "number,title,url,isDraft,baseRefName,headRefName,headRefOid,author",
                ],
                None,
            )
            .await?
            .check()?;
        let items: Vec<Value> =
            serde_json::from_slice(&result.out).context("Unexpected answer from gh")?;
        let more = items.len() > offset + limit;
        let prs: Vec<_> = items.iter().skip(offset).take(limit).map(summary).collect();
        Ok(json!({"installed":true,"repo":repo["id"],"prs":prs,"more":more}))
    }

    pub(super) async fn view_pull(&self, a: &Value) -> Result<Value> {
        let number = a["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("Select a pull request")?;
        let head = required(a, "head")?;
        let repo = self.repository().await?;
        let id = required(a, "repo")?;
        ensure!(
            repo["id"] == id,
            "The repository changed. Refresh Pull Requests"
        );
        // Check the head after fetching the patch. Don't show a new version
        // under the checks and description of a different commit.
        let diff = self
            .gh(
                &[
                    "pr",
                    "diff",
                    &number.to_string(),
                    "--repo",
                    id,
                    "--color",
                    "never",
                ],
                None,
            )
            .await
            .and_then(Finished::check);
        let details = self.gh(&[
            "pr","view",&number.to_string(),"--repo",id,"--json",
            "number,title,url,isDraft,baseRefName,headRefName,headRefOid,author,body,reviewDecision,statusCheckRollup,files",
        ],None).await?.check()?;
        let full: Value =
            serde_json::from_slice(&details.out).context("Unexpected answer from gh")?;
        ensure!(
            full["number"] == number && full["headRefOid"] == head,
            "This pull request changed. Refresh Pull Requests"
        );
        let mut pr = summary(&full);
        pr["body"] = full["body"].clone();
        pr["decision"] = full["reviewDecision"].clone();
        pr["checks"] = Value::Array(
            full["statusCheckRollup"]
                .as_array()
                .into_iter()
                .flatten()
                .map(check)
                .collect(),
        );
        let preview: Result<_> = async {
            let patch = diff?.out;
            let files = self.patch_files(&patch).await?;
            Ok((patch, files))
        }
        .await;
        match preview {
            Ok((patch, files)) => {
                Ok(json!({"pr":pr,"patch":String::from_utf8_lossy(&patch),"files":files}))
            }
            // GitHub can refuse a large diff while still serving its file list.
            Err(error) => Ok(json!({"pr":pr,"patch":"","files":full["files"],
                "note":format!("The diff is unavailable. {}",clip(&error.to_string(),1000))})),
        }
    }

    /// Let Git decode paths with spaces, tabs, escaped UTF-8 and literal
    /// " b/" sequences. --numstat alone never applies the patch.
    async fn names(&self, patch: &[u8], reverse: bool) -> Result<Vec<String>> {
        let mut args = vec!["apply", "--numstat", "-z"];
        if reverse {
            args.push("--reverse");
        }
        let output = run(
            self.git(false, &args).await?,
            Some(patch.to_vec()),
            READ,
            &self.tools.stop,
        )
        .await?
        .check()?;
        let text = String::from_utf8_lossy(&output.out);
        text.split_terminator('\0')
            .map(|line| {
                line.splitn(3, '\t')
                    .nth(2)
                    .map(str::to_owned)
                    .context("Unexpected Git file name")
            })
            .collect()
    }

    async fn patch_files(&self, patch: &[u8]) -> Result<Vec<Value>> {
        if patch.is_empty() {
            return Ok(Vec::new());
        }
        let paths = self.names(patch, false).await?;
        let renamed = patch
            .split(|b| *b == b'\n')
            .any(|line| line.starts_with(b"rename from ") || line.starts_with(b"copy from "));
        if !renamed {
            return Ok(paths.into_iter().map(|path| json!({"path":path})).collect());
        }
        // Git walks the patches backwards for a reverse apply.
        let from = self.names(patch, true).await?;
        ensure!(from.len() == paths.len(), "Unexpected file list from Git");
        Ok(paths
            .into_iter()
            .zip(from.into_iter().rev())
            .map(|(path, old)| json!({"path":path,"from":(old!=path).then_some(old)}))
            .collect())
    }
}
