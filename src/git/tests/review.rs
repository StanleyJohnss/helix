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
