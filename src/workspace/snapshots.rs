use super::*;

pub(super) struct Snapshot {
    pub id: String,
    pub tree: String,
    pub head: Option<String>,
    pub skipped: Vec<String>,
    pub ignored: Vec<String>,
    /// Only a baseline can leave out paths that Helix could not read.
    pub gap: Option<Gap>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Gap {
    pub paths: Vec<PathBuf>,
    /// When the baseline was made, in milliseconds.
    pub at: i64,
    /// One of the paths was missing at some time since. A restore or a
    /// command can create it again without the files that left it.
    #[serde(default)]
    pub moved: bool,
}

pub(super) struct Version<'a> {
    pub kind: &'a str,
    pub fork: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub label: Option<&'a str>,
    pub metadata: &'a Value,
}

impl Workspace<'_> {
    pub(super) fn snapshot(&self, id: &str) -> Result<Snapshot> {
        let row = one(
            &self.app.db.lock(),
            "SELECT json_array(tree,head,json(skipped),json(ignored),json(iif(kind='baseline',metadata->'$.unreadable',NULL))) FROM workspace_snapshots WHERE id=? AND project=?",
            params![id, self.project],
        ).context("Unknown snapshot in this project")?;
        Ok(Snapshot {
            id: id.to_owned(),
            tree: s(&row[0]).to_owned(),
            head: row[1].as_str().map(str::to_owned),
            skipped: serde_json::from_value(row[2].clone())?,
            ignored: serde_json::from_value(row[3].clone())?,
            // The model may have used this key for something else.
            gap: serde_json::from_value(row[4].clone()).ok(),
        })
    }

    /// Whether files may have left the unreadable paths of a baseline.
    /// `remember` keeps the answer, only for the project folder itself.
    pub(super) fn moved(&self, root: &Path, id: &str, gap: &Gap, remember: bool) -> Result<bool> {
        if gap.moved {
            return Ok(true);
        }
        let moved = gap.paths.iter().any(|path| {
            root.join(path).symlink_metadata().is_err_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                )
            })
        });
        if moved && remember {
            self.app.db.lock().execute(
                "UPDATE workspace_snapshots
                 SET metadata=json_set(metadata,'$.unreadable.moved',json('true')) WHERE id=?",
                [id],
            )?;
        }
        Ok(moved)
    }

    pub(super) fn latest(&self, fork: Option<&str>) -> Result<Option<String>> {
        let db = self.app.db.lock();
        if fork.is_none()
            && let Some(head) = find(
                &db,
                "SELECT workspace_head FROM runs WHERE id=? AND workspace_head IS NOT NULL",
                [&self.run.root_run],
            )?
        {
            return Ok(Some(head));
        }
        let latest = find(
            &db,
            "SELECT id FROM workspace_snapshots WHERE project=? AND fork IS ? AND kind<>'safety' ORDER BY rowid DESC LIMIT 1",
            params![self.project, fork],
        )?;
        if latest.is_none()
            && let Some(id) = fork
        {
            return find(
                &db,
                "SELECT base_snapshot FROM workspace_forks WHERE project=? AND id=? AND discarded IS NULL",
                params![self.project, id],
            );
        }
        Ok(latest)
    }

    pub(super) fn save(&self, image: &Capture, version: Version<'_>) -> Result<Value> {
        let Version {
            kind,
            fork,
            parent,
            label,
            metadata,
        } = version;
        let before = parent.map(|id| self.snapshot(id)).transpose()?;
        let parent_tree = before.as_ref().map(|s| s.tree.as_str());
        let stats = if parent_tree == Some(image.tree.as_str()) {
            json!({"changed_files":0,"insertions":0,"deletions":0})
        } else {
            self.git.diff(parent_tree, &image.tree, &[], false)?
        };
        let ignored = self.git.omissions(image, parent_tree)?;
        let id = uuid();
        // Publish a durable root before the row that makes it discoverable.
        self.git.keep(&id, &image.tree)?;
        let saved = self.app.transaction(|db| {
            db.execute(
                "INSERT INTO workspace_snapshots(id,project,run,fork,parent,kind,label,created,tree,head,metadata,skipped,ignored,changed_files,insertions,deletions,result_revision)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id,self.project,self.run.id,fork,parent,kind,label,now(),image.tree,image.head,
                    metadata.to_string(),serde_json::to_string(&image.skipped_large_files)?,serde_json::to_string(&ignored)?,
                    stats["changed_files"].as_i64(),stats["insertions"].as_i64(),stats["deletions"].as_i64(),self.run.revision],
            )?;
            if fork.is_none() && (kind == "manual" || (kind == "baseline" && self.run.parent.is_none())) {
                self.set_head(db, &id)?;
            }
            Ok(json!({"id":id,"parent":parent,"fork":fork,"changed_files":stats["changed_files"],
                "insertions":stats["insertions"],"deletions":stats["deletions"],
                "skipped_large_files":image.skipped_large_files}))
        });
        if saved.is_err() {
            let _ = self.git.forget(&id);
        }
        saved
    }

    pub(super) fn set_head(&self, db: &Connection, id: &str) -> Result<()> {
        db.execute(
            "UPDATE runs SET workspace_head=? WHERE id=?",
            params![id, self.run.root_run],
        )?;
        db.execute(
            "DELETE FROM workspace_edits WHERE owner=? AND safety<>?",
            params![self.run.root_run, edits::TURN],
        )?;
        Ok(())
    }

    pub(super) fn baseline(&self) -> Result<()> {
        if baseline_id(&self.app.db.lock(), &self.run.id)?.is_some() {
            return Ok(());
        }
        let owner = Run::get(&self.app.db.lock(), &self.run.id)?;
        let fork = owner.fork.as_deref();
        if let Some(id) = fork {
            self.fork(id)?;
        }
        // The command that follows may be the one that repairs access.
        let image = self.git.capture_readable(&owner.cwd)?;
        let parent = self.latest(fork)?;
        let gaps = image.gaps.iter().flatten().map(|p| p.to_string_lossy());
        let gaps: Vec<_> = gaps.collect();
        let metadata = if gaps.is_empty() {
            Value::Null
        } else {
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
            json!({"unreadable":{"paths":gaps,"at":at.as_millis() as i64}})
        };
        self.save(
            &image,
            Version {
                kind: "baseline",
                fork,
                parent: parent.as_deref(),
                label: None,
                metadata: &metadata,
            },
        )?;
        Ok(())
    }

    pub(super) fn create_snapshot(&self, a: &Value) -> Result<Value> {
        let fork = optional(a, "fork")?.or(self.run.fork.as_deref());
        let target = fork.map(|id| self.fork(id)).transpose()?;
        let path = target.as_ref().map_or(self.main(), |f| &f.path);
        let parent = match optional(a, "parent")? {
            Some(id) => Some(id.to_owned()),
            None => self.latest(fork)?,
        };
        let label = optional(a, "label")?;
        let image = self.git.capture(path)?;
        self.current()?;
        self.save(
            &image,
            Version {
                kind: "manual",
                fork,
                parent: parent.as_deref(),
                label,
                metadata: &a["metadata"],
            },
        )
    }

    pub(super) fn snapshots(&self, a: &Value) -> Result<Value> {
        let format = optional(a, "format")?.unwrap_or("json");
        ensure!(matches!(format, "tree" | "json"), "Use format tree or json");
        let fork = optional(a, "fork")?;
        let db = self.app.db.lock();
        let mut nodes = rows(&db,
            "SELECT json_object('id',id,'parent',parent,'fork',fork,'run',run,'kind',kind,
                'label',label,'created',created,'head',head,'pinned',json(iif(pinned,'true','false')),
                'changed_files',changed_files,'insertions',insertions,'deletions',deletions,
                'skipped_large_files',json(skipped),'metadata',json(iif(?1,metadata,'null')))
             FROM workspace_snapshots WHERE project=?2 AND (?3 IS NULL OR fork=?3) ORDER BY rowid",
            params![a["metadata"]==true,self.project,fork])?;
        let baseline = baseline_id(&db, &self.run.id)?;
        drop(db);
        if a["metadata"] != true {
            for node in &mut nodes {
                node.as_object_mut()
                    .context("Invalid workspace snapshot row")?
                    .remove("metadata");
            }
        }
        if format == "json" {
            return Ok(json!({"baseline":baseline,"snapshots":nodes}));
        }
        // Depth-first rows keep JSON depth constant. A long experiment
        // chain must fit through the same JSON decoder as a single version.
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        let mut pending = vec![];
        let mut seen = BTreeSet::new();
        for (i, node) in nodes.iter().enumerate() {
            let parent = s(&node["parent"]);
            if seen.contains(parent) {
                children.entry(parent.to_owned()).or_default().push(i);
            } else {
                pending.push((i, 0));
            }
            seen.insert(s(&node["id"]).to_owned());
        }
        pending.reverse();
        let mut tree = Vec::with_capacity(nodes.len());
        while let Some((index, depth)) = pending.pop() {
            let mut node = nodes[index].take();
            let branch = children.remove(s(&node["id"])).unwrap_or_default();
            node["depth"] = json!(depth);
            node["children"] =
                Value::Array(branch.iter().map(|i| nodes[*i]["id"].clone()).collect());
            pending.extend(branch.into_iter().rev().map(|i| (i, depth + 1)));
            tree.push(node);
        }
        let mut result = json!({"baseline":baseline});
        result["tree"] = Value::Array(tree);
        Ok(result)
    }

    pub(super) fn update_snapshot(&self, a: &Value) -> Result<Value> {
        let id = required(a, "id")?;
        self.app.transaction(|db| {
            self.run.check(db)?;
            let mut metadata = one(
                db,
                "SELECT metadata FROM workspace_snapshots WHERE id=? AND project=?",
                params![id, self.project],
            )
            .context("Unknown snapshot in this project")?;
            let baseline = find(
                db,
                "SELECT id FROM workspace_snapshots WHERE id=? AND kind='baseline'",
                [id],
            )?
            .is_some();
            if a["action"] == "pin" {
                let pinned = a["pinned"]
                    .as_bool()
                    .context("Set pinned to true or false")?;
                db.execute(
                    "UPDATE workspace_snapshots SET pinned=? WHERE id=?",
                    params![pinned, id],
                )?;
                return Ok(json!({"id":id,"pinned":pinned}));
            }
            let value = a.get("metadata").context("Missing metadata")?;
            // Restores depend on this record.
            let gap = metadata
                .get("unreadable")
                .filter(|gap| baseline && serde_json::from_value::<Gap>((*gap).clone()).is_ok())
                .cloned();
            ensure!(
                gap.is_none() || value.is_object(),
                "Use an object. This baseline records unreadable paths."
            );
            if let (Some(old), Some(new)) = (metadata.as_object_mut(), value.as_object()) {
                old.extend(new.clone());
            } else {
                metadata = value.clone();
            }
            if let Some(gap) = gap {
                metadata["unreadable"] = gap;
            }
            db.execute(
                "UPDATE workspace_snapshots SET metadata=? WHERE id=?",
                params![metadata.to_string(), id],
            )?;
            Ok(json!({"id":id,"metadata":metadata}))
        })
    }
}
