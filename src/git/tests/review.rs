//! Exercise the patch against Git itself. Whitespace and the last newline matter.
use super::*;

impl World {
    async fn diff(&self, path: &str, staged: bool) -> Result<Value> {
        self.act("diff", json!({"path":path,"staged":staged})).await
    }

    fn index_text(&self, path: &str) -> Result<String> {
        let out = std::process::Command::new("git")
            .current_dir(self.dir())
            .args(["show", &format!(":{path}")])
            .output()?;
        ensure!(out.status.success(), "Missing index entry");
        Ok(String::from_utf8(out.stdout)?)
    }
}

fn hunk(diff: &Value, ordinal: usize) -> Value {
    json!({"path":diff["path"],"revision":diff["revision"],"hunk":ordinal})
}

fn lines(diff: &Value, changes: &[&str]) -> Value {
    let lines: Vec<_> = s(&diff["patch"])
        .split('\n')
        .enumerate()
        .filter_map(|(n, row)| changes.contains(&row).then_some(n))
        .collect();
    assert_eq!(lines.len(), changes.len(), "{diff}");
    json!({"path":diff["path"],"revision":diff["revision"],"lines":lines})
}

#[tokio::test]
async fn each_hunk_uses_its_own_coordinates_and_discard_keeps_the_index() -> Result<()> {
    let world = World::new().await?;
    let path = "планы *.rs";
    let original = "first\n1\n2\n3\n4\n5\n6\n7\n8\n9\nlast";
    let second = original.replace("last", "конец");
    let both = second.replace("first", "новая\nстрока\nплюс");
    world.put(path, original)?;
    world.put("планы A.rs", "don't change\n")?;
    world.commit("Base").await?;
    world.put(path, &both)?;
    world.put("планы A.rs", "unstaged\n")?;
    let diff = world.diff(path, false).await?;
    assert_eq!(s(&diff["patch"]).matches("\n@@ ").count(), 2);
    assert_eq!(diff["actionable"], true);
    let shown = world.act("stage_hunk", hunk(&diff, 1)).await?;
    assert_eq!(files(&shown["staged"]), [(path, "modified")]);
    assert_eq!(world.index_text(path)?, second);
    let diff = world.diff(path, false).await?;
    world.act("discard_hunk", hunk(&diff, 0)).await?;
    assert_eq!(fs::read_to_string(world.dir().join(path))?, second);
    assert_eq!(world.index_text(path)?, second);
    let staged = world.diff(path, true).await?;
    world.act("unstage_hunk", hunk(&staged, 0)).await?;
    assert_eq!(world.index_text(path)?, original);
    assert_eq!(fs::read_to_string(world.dir().join(path))?, second);
    assert_eq!(world.index_text("планы A.rs")?, "don't change\n");
    Ok(())
}

#[tokio::test]
async fn partial_lines_keep_unselected_changes_and_the_last_newline() -> Result<()> {
    let world = World::new().await?;
    let path = "схема\tA";
    let old = "first\nold\nstay\n1\n2\n3\n4\n5\n6\n7\n8\n9\nlast\n";
    let new = "first\nnew\nextra\nstay\n1\n2\n3\n4\n5\n6\n7\n8\n9\nфинал";
    world.put(path, old)?;
    world.commit("Base").await?;
    world.put(path, new)?;
    let diff = world.diff(path, false).await?;
    let selection = lines(&diff, &["-old", "+new", "-last", "+финал"]);
    world.act("stage_lines", selection).await?;
    assert_eq!(world.index_text(path)?, new.replace("extra\n", ""));
    assert_eq!(fs::read_to_string(world.dir().join(path))?, new);
    let staged = world.diff(path, true).await?;
    world
        .act("unstage_lines", lines(&staged, &["-last", "+финал"]))
        .await?;
    assert_eq!(world.index_text(path)?, old.replace("old", "new"));
    assert_eq!(fs::read_to_string(world.dir().join(path))?, new);
    Ok(())
}

#[tokio::test]
async fn a_partial_add_or_delete_keeps_the_file_until_the_last_line() -> Result<()> {
    let world = World::new().await?;
    let path = "new файл.txt";
    world.put(path, "one\ntwo\nthree")?;
    let diff = world.diff(path, false).await?;
    world
        .act("stage_lines", lines(&diff, &["+one", "+three"]))
        .await?;
    assert_eq!(world.index_text(path)?, "one\nthree");
    let staged = world.diff(path, true).await?;
    world
        .act("unstage_lines", lines(&staged, &["+three"]))
        .await?;
    assert_eq!(world.index_text(path)?, "one\n");
    world.commit("Add all").await?;
    fs::remove_file(world.dir().join(path))?;
    let diff = world.diff(path, false).await?;
    world.act("stage_lines", lines(&diff, &["-two"])).await?;
    assert_eq!(world.index_text(path)?, "one\nthree");
    let diff = world.diff(path, false).await?;
    world.act("stage_hunk", hunk(&diff, 0)).await?;
    assert_eq!(world.git(&["ls-files", "--", path])?, "");
    let diff = world.diff(path, true).await?;
    world
        .act("unstage_lines", lines(&diff, &["-one", "-three"]))
        .await?;
    assert_eq!(world.index_text(path)?, "one\nthree");
    assert!(!world.dir().join(path).exists());
    Ok(())
}

#[tokio::test]
async fn an_old_or_malformed_selection_cannot_change_the_folder_or_index() -> Result<()> {
    let world = World::new().await?;
    let path = "file.txt";
    world.put(path, "one\ntwo\n")?;
    world.commit("Base").await?;
    world.put(path, "before\ntwo\n")?;
    let before = world.diff(path, false).await?;
    let edit = hunk(&before, 0);
    world.put(path, "after\ntwo\n")?;
    for op in ["discard_hunk", "stage_hunk"] {
        assert!(world.act(op, edit.clone()).await.is_err());
    }
    let current = world.diff(path, false).await?;
    let mut selected = lines(&current, &["+after"]);
    selected["lines"].as_array_mut().unwrap().push(json!(0));
    assert!(world.act("stage_lines", selected).await.is_err());
    assert!(world.act("stage_hunk", hunk(&current, 1)).await.is_err());
    assert!(world.act("unstage_hunk", hunk(&current, 0)).await.is_err());
    assert_eq!(world.index_text(path)?, "one\ntwo\n");
    assert_eq!(fs::read_to_string(world.dir().join(path))?, "after\ntwo\n");
    Ok(())
}

#[tokio::test]
async fn a_binary_or_renamed_file_is_reviewed_as_a_whole() -> Result<()> {
    let world = World::new().await?;
    world.put("data", "old\0binary")?;
    world.put("a", "line\n")?;
    world.commit("Base").await?;
    world.put("data", "new\0binary")?;
    world.git(&["mv", "a", "b"])?;
    let diff = world.diff("data", false).await?;
    assert_eq!(diff["binary"], true);
    assert_eq!(diff["actionable"], false);
    assert!(world.act("discard_hunk", hunk(&diff, 0)).await.is_err());
    assert_eq!(fs::read_to_string(world.dir().join("data"))?, "new\0binary");
    let rename = world.diff("b", true).await?;
    assert_eq!(rename["from"], "a");
    assert_eq!(rename["actionable"], false);
    assert!(s(&rename["patch"]).contains("rename from a"));
    Ok(())
}

#[tokio::test]
async fn history_keeps_its_tip_and_maps_renames_to_the_right_patch() -> Result<()> {
    let world = World::new().await?;
    assert_eq!(world.act("history", json!({})).await?["commits"], json!([]));
    world.put("файл\tA", "one\ntwo\n")?;
    world.put("a.bin", "one\0")?;
    let first = world.commit("Начало").await?;
    world.git(&["mv", "файл\tA", "имя новое"])?;
    world.put("a.bin", "two\0")?;
    let second = world.commit("Rename").await?;
    let page = world.act("history", json!({"limit":1})).await?;
    assert_eq!(page["head"], second["head"]);
    assert_eq!(page["commits"][0]["sha"], page["head"]);
    assert_eq!(page["commits"][0]["author"], "Fixture");
    assert_eq!(page["more"], true);
    world.put("a.bin", "three\0")?;
    world.commit("New work").await?;
    let next = world
        .act("history", json!({"limit":1,"offset":1,"head":page["head"]}))
        .await?;
    assert_eq!(next["commits"][0]["sha"], first["head"]);
    assert_eq!(next["commits"][0]["subject"], "Начало");
    assert_eq!(next["more"], false);
    let changes = world
        .act("commit_diff", json!({"sha":page["head"]}))
        .await?;
    assert_eq!(changes["files"][0]["path"], "a.bin");
    assert_eq!(changes["files"][0]["from"], Value::Null);
    assert_eq!(changes["files"][1]["from"], "файл\tA");
    assert_eq!(changes["files"][1]["path"], "имя новое");
    assert!(s(&changes["patch"]).contains("rename to имя новое"));
    let root = world
        .act("commit_diff", json!({"sha":first["head"]}))
        .await?;
    assert!(s(&root["patch"]).contains("+two"));
    assert!(
        world
            .act("commit_diff", json!({"sha":"--all"}))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_pull_review_belongs_to_the_chosen_repository_and_revision() -> Result<()> {
    let mut world = World::new().await?;
    world.put("a", "one\n")?;
    world.commit("Base").await?;
    world.put("a", "two\n")?;
    world.put("b", "three\n")?;
    world.git(&["add", "--all"])?;
    assert_eq!(
        world.act("pr_list", json!({})).await?,
        json!({"installed":false})
    );
    let script = r#"case "$1 $2" in
"pr list") echo '[{"number":7,"title":"Review this","headRefOid":"first","headRefName":"topic","author":{"login":"bob"}},{"number":3}]';;
"pr diff") [ "$3" = 7 ] || exit 1; git diff --cached;;
"pr view") [ "$3" = 7 ] || exit 1; cat <<'J'
{"number":7,"title":"Review this","body":"A description","headRefOid":"first","baseRefName":"main","headRefName":"topic","files":[{"path":"b"},{"path":"a"}],"statusCheckRollup":[{"name":"test","status":"COMPLETED","conclusion":"SUCCESS"}]}
J
;;
*) exit 1;;
esac"#;
    let log = world.fake_gh(&format!("{REPO}{script}"))?;
    world.status().await?;
    world.diff("a", true).await?;
    world.act("history", json!({})).await?;
    assert!(!log.exists(), "Local review must not run gh");
    let list = world.act("pr_list", json!({"limit":1})).await?;
    assert_eq!(list["prs"].as_array().unwrap().len(), 1);
    assert_eq!(list["more"], true);
    assert_eq!(list["prs"][0]["author"], "bob");
    let mut query = json!({"number":7,"repo":list["repo"],"head":list["prs"][0]["head"]});
    let view = world.act("pr_view", query.clone()).await?;
    assert_eq!(view["pr"]["body"], "A description");
    assert_eq!(view["pr"]["checks"][0]["state"], "passed");
    assert_eq!(view["files"], json!([{"path":"a"},{"path":"b"}]));
    assert!(s(&view["patch"]).contains("+three"));
    query["repo"] = json!("github.com/Somewhere/else");
    assert!(world.act("pr_view", query.clone()).await.is_err());
    assert_eq!(fs::read_to_string(&log)?.matches("pr diff").count(), 1);
    query["repo"] = list["repo"].clone();
    query["head"] = json!("stale");
    assert!(world.act("pr_view", query).await.is_err());
    Ok(())
}

#[tokio::test]
async fn repository_names_that_end_in_whitespace_stay_distinct() -> Result<()> {
    let world = World::new().await?;
    let selected = world.tmp.path().join("repo ");
    fs::create_dir(&selected)?;
    world.git_in(&selected, &["init", "-q", "-b", "main"])?;
    world.put("change", "untouched\n")?;
    fs::write(selected.join("change"), "selected\n")?;
    let status = act(
        &world.tools,
        "stage",
        &selected,
        &json!({"paths":["change"]}),
    )
    .await?;
    assert_eq!(status["root"], json!(selected.canonicalize()?));
    assert_eq!(world.git_in(&selected, &["show", ":change"])?, "selected");
    assert_eq!(world.git(&["ls-files"])?, "");
    Ok(())
}

#[tokio::test]
async fn new_files_with_literal_names_and_conversion_warnings_are_actionable() -> Result<()> {
    let world = World::new().await?;
    world.put(".gitattributes", "*.txt text eol=lf\n")?;
    world.commit("Normalize text").await?;
    for (name, contents, index) in [
        ("new.txt", "hello\r\n", "hello\n"),
        ("-", "literal /./-\n", "literal /./-\n"),
        ("  ", "space\n", "space\n"),
    ] {
        world.put(name, contents)?;
        let diff = world.diff(name, false).await?;
        world.act("stage_hunk", hunk(&diff, 0)).await?;
        assert_eq!(world.index_text(name)?, index);
        assert_eq!(fs::read_to_string(world.dir().join(name))?, contents);
    }
    Ok(())
}

#[tokio::test]
async fn reviewing_a_copy_does_not_include_its_sources_pending_edits() -> Result<()> {
    let world = World::new().await?;
    world.git(&["config", "status.renames", "copies"])?;
    let base = "ordinary line\n".repeat(15);
    world.put("source", &base)?;
    world.commit("Original").await?;
    world.put("copy", &base)?;
    let staged = format!("{base}only in the index\n");
    world.put("source", &staged)?;
    world.git(&["add", "source", "copy"])?;
    world.put("source", "separate edit\n")?;
    let diff = world.diff("copy", true).await?;
    assert_eq!(diff["from"], "source");
    assert!(!s(&diff["patch"]).contains("only in the index"));
    world.act("unstage", json!({"paths":["copy"]})).await?;
    assert_eq!(world.index_text("source")?, staged);
    Ok(())
}

#[tokio::test]
async fn discard_uses_worktree_coordinates_after_an_unselected_insertion() -> Result<()> {
    let world = World::new().await?;
    let block = "prefix\nA\nB\nC\nold\nD\nE\nF\nsuffix\n";
    let changed = block.replace("old", "new");
    let added = "extra\n".repeat(9);
    world.put("file", &block.repeat(3))?;
    world.commit("Base").await?;
    world.put("file", &format!("{added}{block}{changed}{changed}"))?;
    let diff = world.diff("file", false).await?;
    world.act("discard_hunk", hunk(&diff, 2)).await?;
    assert_eq!(
        fs::read_to_string(world.dir().join("file"))?,
        format!("{added}{block}{changed}{block}")
    );
    assert_eq!(world.index_text("file")?, block.repeat(3));
    Ok(())
}

#[tokio::test]
async fn overlapping_discard_cannot_drift_to_the_next_matching_hunk() -> Result<()> {
    let world = World::new().await?;
    let other = World::new().await?;
    let block = "prefix\nA\nB\nC\nold\nD\nE\nF\nsuffix\n";
    let changed = block.replace("old", "new");
    world.put("file", &block.repeat(2))?;
    world.commit("Base").await?;
    world.put("file", &changed.repeat(2))?;
    world.put("another", "data")?;
    other.put("another", "data")?;
    let selection = hunk(&world.diff("file", false).await?, 0);

    // Stop the first request after it verified the revision. Without exclusion
    // both requests pass verification and Git applies the second one at an offset.
    let wrapper = world.tmp.path().join("pause-git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
case " $* " in
  *' apply '*)
    dir=${0%/*}
    touch "$dir/ready"
    while [ ! -e "$dir/go" ]; do sleep 0.02; done;;
esac
exec git "$@"
"#,
    )?;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))?;
    let paused = Tools {
        git: wrapper,
        ..Default::default()
    };
    let dir = world.dir();
    let first = act(&paused, "discard_hunk", &dir, &selection);
    let others = async {
        let outcome = tokio::time::timeout(Duration::from_secs(30), async {
            while !world.tmp.path().join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let args = json!({"paths":["another"]});
            let duplicate = world.act("discard_hunk", selection.clone()).await;
            let stage = world.act("stage", args.clone()).await;
            let independent = other.act("stage", args).await;
            (duplicate, stage, independent)
        })
        .await;
        fs::write(world.tmp.path().join("go"), "")?;
        outcome.map_err(anyhow::Error::from)
    };
    let (result, others) = tokio::join!(first, others);
    result?;
    let (duplicate, stage, independent) = others?;
    independent?;
    assert_eq!(
        fs::read_to_string(dir.join("file"))?,
        format!("{block}{changed}")
    );
    assert!(duplicate.is_err());
    assert!(stage.is_err());
    world.act("stage", json!({"paths":["another"]})).await?;
    Ok(())
}
