use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{
    FAMILY_BLOCK, Memory, ReadPlan, ReadResult,
    archive::{Excerpt, directory, private_file},
    evidence,
};

const NOTE_BYTES: usize = 64 * 1024;
const SELECTION_BYTES: usize = 256 * 1024;
const MATERIAL_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub note: String,
    pub hidden: BTreeSet<String>,
    pub evidence: Vec<Excerpt>,
    // Pairs of (history block seq, cumulative UTF-8 byte count).
    // Keep placement private, including in the model's history and checkout.
    #[serde(skip)]
    anchors: Vec<(i64, usize)>,
}

impl State {
    pub(super) fn fragments(&self) -> Result<Vec<(i64, Value)>> {
        let mut parts = Vec::with_capacity(self.anchors.len());
        let mut start = 0;
        for &(seq, end) in &self.anchors {
            let label = if start == 0 {
                "Working memory"
            } else {
                "Working memory continued"
            };
            parts.push((
                seq,
                evidence(label, &json!({"note": &self.note[start..end]}))?,
            ));
            start = end;
        }
        Ok(parts)
    }
}

#[derive(Default)]
pub(super) struct Revision {
    pub number: i64,
    parent: i64,
    pub state: State,
    pub unavailable: Vec<Excerpt>,
    // A high-water mark, not a reference to a block that must still exist.
    snapshot_after: Option<i64>,
}

/// One operation's selection. A revision may be reused after rewind, so
/// compare the ordered ranges as well as the revision before using the bytes.
#[derive(Default)]
pub struct Excerpts {
    pub(crate) images: RefCell<super::archive::images::ImageReads>,
    pending: RefCell<Option<SelectionRead<ReadPlan>>>,
    ready: RefCell<Option<SelectionRead<PreparedExcerpt>>>,
}

struct PreparedExcerpt {
    read: ReadResult,
    bytes: usize,
}

struct SelectionRead<T> {
    revision: i64,
    evidence: Vec<Excerpt>,
    reads: Vec<Result<T>>,
}

impl Excerpts {
    pub fn pending(&self) -> bool {
        self.pending.borrow().is_some() || self.images.borrow().pending()
    }

    pub fn read(mut self, cancelled: impl Fn() -> bool) -> Result<Self> {
        self.images.get_mut().read(&cancelled)?;
        if let Some(plan) = self.pending.take() {
            let mut reads = Vec::with_capacity(plan.reads.len());
            let mut total = 0;
            for read in plan.reads {
                ensure!(!cancelled(), "Cancelled");
                reads.push(read.and_then(|plan| {
                    let read = plan.execute(&cancelled)?;
                    let bytes = read.encoded_len()?;
                    total += bytes;
                    Ok(PreparedExcerpt { read, bytes })
                }));
                // Keep the first overflowing item so the committing pass
                // still checks access and reports the original size error.
                if total > MATERIAL_BYTES {
                    break;
                }
            }
            ensure!(!cancelled(), "Cancelled");
            *self.ready.get_mut() = Some(SelectionRead {
                revision: plan.revision,
                evidence: plan.evidence,
                reads,
            });
        }
        Ok(self)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    base: i64,
    hidden: Value,
    evidence: Vec<Excerpt>,
}

fn summary(count: usize) -> Value {
    json!({"count":count,"edit_with":"memory"})
}

/// A missing provider counter is unknown. Cached input is already counted
/// in input tokens and must not be subtracted from window occupancy.
pub fn request_budget(
    context_window: Option<u64>,
    input: Option<u64>,
    cached: Option<u64>,
    output: Option<u64>,
    reserve: u64,
) -> Value {
    let remaining = context_window
        .zip(input)
        .map(|(size, used)| size.saturating_sub(used));
    let cache_share = input
        .zip(cached)
        .filter(|(total, cached)| *total > 0 && cached <= total)
        .map(|(total, cached)| cached as f64 / total as f64);
    json!({
        "input_tokens":input,"cached_tokens":cached,"cache_share":cache_share,
        "output_tokens":output,"context_window":context_window,
        "remaining":remaining,"reserve":context_window.map(|_|reserve),
        "near_limit":remaining.map(|tokens|tokens<=reserve)
    })
}

/// A request that does not fit, in the caller's unit of size.
pub struct Oversize {
    /// The revision that the request was built from.
    pub base: i64,
    /// Its whole size, including what is not history.
    pub size: u64,
    /// What it can have at most, and what to aim for.
    pub limit: u64,
    pub target: u64,
}

#[derive(Debug, PartialEq)]
pub enum Fit {
    /// A new revision leaves out older work. `previous` brings it back.
    Compacted { revision: i64, previous: i64 },
    /// Memory changed since the request was built.
    Stale,
    /// Nothing is left to leave out.
    Exhausted,
    /// What must stay is too large by itself.
    Protected(u64),
}

/// Dedicated, disposable work area. Neither the database nor archive is mounted.
pub struct Checkout {
    _lease: std::fs::File,
    temp: TempDir,
    plan: CheckoutPlan,
    abbreviated: bool,
}

/// Owned snapshot of the revision checked out inside the run transaction.
pub struct CheckoutPlan {
    root: std::path::PathBuf,
    project: String,
    thread: String,
    run: String,
    original: Revision,
}

pub struct CheckoutEdit {
    plan: CheckoutPlan,
    state: State,
}

impl CheckoutEdit {
    pub fn needs_excerpts(&self) -> bool {
        !self.state.evidence.is_empty() && self.state != self.plan.original.state
    }

    pub fn edits_note(&self) -> bool {
        self.state.note != self.plan.original.state.note
    }
}

impl Checkout {
    /// Whether the command wrote another note. `apply` reports unreadable files.
    pub fn edits_note(&self) -> bool {
        let mut note = Vec::new();
        private_file(&self.path().join("memory.md"))
            .and_then(|file| Ok(file.take(NOTE_BYTES as u64 + 1).read_to_end(&mut note)?))
            .is_ok_and(|_| note != self.plan.original.state.note.as_bytes())
    }

    pub fn path(&self) -> &Path {
        self.temp.path()
    }
}

// The implicit cache boundary ends at the last tool response. Only a Helix
// reading can follow results within the same archived exchange. Keep it a
// separate text part so the original JSON and any image parts stay intact.
fn attach_meter(block: &mut Vec<Value>) {
    let [.., result, observation] = block.as_mut_slice() else {
        return;
    };
    if result["type"] != "function_call_output"
        || observation["role"] != "assistant"
        || observation
            .as_object()
            .is_none_or(|fields| fields.len() != 2)
    {
        return;
    }
    let Some(text) = observation["content"].as_str() else {
        return;
    };
    let reading = json!({"type":"input_text","text":format!("\n{text}")});
    match &mut result["output"] {
        Value::String(raw) => {
            let mut part = json!({"type":"input_text"});
            part["text"] = Value::String(std::mem::take(raw));
            result["output"] = Value::Array(vec![part, reading]);
        }
        Value::Array(parts) => parts.push(reading),
        _ => return,
    }
    block.pop();
}

impl Memory<'_> {
    pub(super) fn current(&self) -> Result<Revision> {
        self.version(None)
    }

    pub(super) fn version(&self, revision: Option<i64>) -> Result<Revision> {
        if revision == Some(0) {
            return Ok(Revision::default());
        }
        let row = self
            .db
            .query_row(
                "SELECT revision,parent,state,coalesce(through_revision,0),note_anchors,snapshot_after
                 FROM memory_revisions LEFT JOIN memory_scope_limits USING(project,thread)
                 WHERE project=?1 AND thread=?2 AND (?3 IS NULL OR revision=?3)
                 ORDER BY revision DESC LIMIT 1",
                params![self.project, self.thread, revision],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((number, parent, state, boundary, anchors, snapshot_after)) = row else {
            ensure!(revision.is_none(), "Unknown revision.");
            return Ok(Revision::default());
        };
        let mut state: State = serde_json::from_str(&state)?;
        if let Some(raw) = anchors {
            state.anchors = self.note_anchors(&raw, &state.note)?;
        }
        let mut unavailable = vec![];
        if !state.evidence.is_empty() {
            // Keep historical pointers visible without auto-selecting a source
            // after ownership changes. Fresh edits still validate every link.
            let mut allowed = self.db.prepare(
                &format!("SELECT EXISTS(SELECT 1 FROM memory_blocks b
                 WHERE project=?1 AND (thread=?2 OR {FAMILY_BLOCK} OR (shared=1 AND ?5)) AND id=?4)"),
            )?;
            for item in std::mem::take(&mut state.evidence) {
                if allowed.query_row(
                    params![
                        self.project,
                        self.thread,
                        self.family()?,
                        item.id,
                        number > boundary
                    ],
                    |r| r.get::<_, bool>(0),
                )? {
                    state.evidence.push(item);
                } else {
                    unavailable.push(item);
                }
            }
        }
        Ok(Revision {
            number,
            parent,
            state,
            unavailable,
            snapshot_after,
        })
    }

    // A rewind can move individual blocks to a different chat. When boundaries
    // are missing, include the whole note with the revision snapshot.
    fn note_anchors(&self, raw: &str, note: &str) -> Result<Vec<(i64, usize)>> {
        let Ok(anchors) = serde_json::from_str::<Vec<(i64, usize)>>(raw) else {
            return Ok(vec![]);
        };
        let mut previous = (0, 0);
        for &(seq, end) in &anchors {
            if seq <= previous.0 || end <= previous.1 || !note.is_char_boundary(end) {
                return Ok(vec![]);
            }
            previous = (seq, end);
        }
        if previous.1 != note.len() {
            return Ok(vec![]);
        }
        let count: usize = self.db.query_row(
            "SELECT count(*) FROM memory_blocks WHERE project=? AND thread=? AND kind<>'file'
             AND seq IN (SELECT json_extract(value,'$[0]') FROM json_each(?))",
            params![self.project, self.thread, raw],
            |row| row.get(0),
        )?;
        Ok(if count == anchors.len() {
            anchors
        } else {
            vec![]
        })
    }

    fn selection_ready(&self, revision: i64, state: &State) -> Result<bool> {
        ensure!(state.evidence.len() <= 64, "Select up to 64 excerpts.");
        let Some(excerpts) = self.excerpts else {
            return Ok(true);
        };
        if state.evidence.is_empty() {
            return Ok(true);
        }
        if excerpts
            .ready
            .borrow()
            .as_ref()
            .is_some_and(|ready| ready.revision == revision && ready.evidence == state.evidence)
        {
            return Ok(true);
        }
        excerpts.ready.take();
        excerpts.pending.replace(Some(SelectionRead {
            revision,
            evidence: state.evidence.clone(),
            reads: self.prepare_excerpts(&state.evidence),
        }));
        Ok(false)
    }

    pub fn prepare_checkout_excerpts(&self, edit: &CheckoutEdit) -> Result<()> {
        self.selection_ready(edit.plan.original.number, &edit.state)?;
        Ok(())
    }

    /// Manual saves and compaction retain the current selection. Undo
    /// restores the parent, but the edit still compares against the current revision.
    pub fn prepare_note_excerpts(&self, undo: bool) -> Result<()> {
        let current = self.current()?;
        let state = if undo {
            self.version(Some(current.parent))?.state
        } else {
            current.state
        };
        self.selection_ready(current.number, &state)?;
        Ok(())
    }

    /// Changing a version always requires live, valid references. If a previously
    /// selected source was later deleted, replay marks that excerpt unavailable.
    fn material(&self, state: &State, editing: bool) -> Result<Vec<Value>> {
        let mut selected = Vec::new();
        let mut total = 0;
        let mut reads = self
            .excerpts
            .and_then(|batch| batch.ready.take())
            .map(|batch| batch.reads.into_iter());
        let measure = |value: Value| -> Result<_> {
            let bytes = serde_json::to_vec(&value)?.len();
            Ok((value, bytes))
        };
        for excerpt in &state.evidence {
            let result = match &mut reads {
                Some(reads) => reads
                    .next()
                    .context("Missing excerpt.")?
                    .and_then(|item| Ok((item.read.finish(self)?, item.bytes))),
                None => self.read_excerpt(excerpt).and_then(measure),
            };
            let (value, bytes) = match result {
                Ok(value) => value,
                Err(error) if editing => return Err(error),
                Err(_) => measure(json!({"id":excerpt.id,"unavailable":true}))?,
            };
            total += bytes;
            ensure!(
                total <= MATERIAL_BYTES,
                "Selected material exceeds 128 KiB."
            );
            selected.push(value);
        }
        Ok(selected)
    }

    /// Attachment recovery only inspects the replayed user messages. Selected
    /// excerpts are assistant text and cannot contain native attachments.
    pub fn replay_items(&self) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        self.each_block(&self.current()?.state.hidden, |_, _, mut block| {
            items.append(&mut block);
        })?;
        Ok(items)
    }

    /// Return the Responses input, preserving protocol ordering and opaque items.
    /// Editing a block changes the next input. No policy silently drops old work.
    pub fn input(&self) -> Result<Vec<Value>> {
        self.input_after(|| Ok(true))?
            .context("Read selected excerpts before replay.")
    }

    /// Admit new inbox items only when we can finish replay in this transaction.
    /// Intake appends blocks and never edits the selected memory revision.
    pub fn input_after(
        &self,
        receive: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<Vec<Value>>> {
        let rev = self.current()?;
        let excerpts = self.selection_ready(rev.number, &rev.state)?;
        let images = self.images_ready(&rev.state.hidden)?;
        if !excerpts || !images || !receive()? {
            return Ok(None);
        }
        self.project_input(rev, true).map(Some)
    }

    /// Compare anchored notes with the previous single trailing snapshot.
    pub fn input_with_anchors(&self, anchored: bool) -> Result<Vec<Value>> {
        self.selected_input(self.current()?, anchored)
    }

    /// Apply a saved selection to the current history without writing a revision.
    pub fn input_at_revision(&self, revision: i64) -> Result<Vec<Value>> {
        self.selected_input(self.version(Some(revision))?, true)
    }

    fn selected_input(&self, rev: Revision, anchored: bool) -> Result<Vec<Value>> {
        ensure!(
            self.selection_ready(rev.number, &rev.state)?,
            "Read selected excerpts before replay."
        );
        self.project_input(rev, anchored)
    }

    fn project_input(&self, rev: Revision, anchored: bool) -> Result<Vec<Value>> {
        let mut parts = if anchored {
            rev.state.fragments()?
        } else {
            vec![]
        };
        if (parts.is_empty() && !rev.state.note.is_empty())
            || !rev.state.evidence.is_empty()
            || !rev.unavailable.is_empty()
        {
            let mut sources = self.material(&rev.state, false)?;
            sources.extend(
                rev.unavailable
                    .iter()
                    .map(|item| json!({"id":item.id,"unavailable":true})),
            );
            let mut data = json!({"revision":rev.number,"sources":sources});
            if parts.is_empty() {
                data["note"] = Value::String(rev.state.note);
            }
            // Pin the position only. A revoked or damaged source changes
            // the message and invalidates reuse of its previous contents.
            let after = rev.snapshot_after.filter(|_| anchored).unwrap_or(i64::MAX);
            parts.push((after, evidence("Working memory", &data)?));
        }
        let mut items = vec![];
        let mut parts = parts.into_iter().peekable();
        // Hidden exchanges leave gaps in seq. Insert after the original
        // boundary even if that exchange is not part of this replay.
        self.each_block(&rev.state.hidden, |seq, _, mut block| {
            while let Some((_, message)) = parts.next_if(|(after, _)| *after < seq) {
                items.push(message);
            }
            if self.tool_meter {
                attach_meter(&mut block);
            }
            items.append(&mut block);
        })?;
        items.extend(parts.map(|(_, message)| message));
        Ok(items)
    }

    pub(super) fn change(&self, args: &Value) -> Result<Value> {
        let current = self.current()?;
        if let Some(base) = optional(args, "base") {
            ensure!(
                base.as_i64() == Some(current.number),
                "Memory changed. Reopen the index first."
            );
        }
        let operation = args["op"].as_str().context("Choose a memory operation.")?;
        let keys: &[&str] = match operation {
            "edit" => &["note", "hide", "show", "evidence", "keep_screen_groups"],
            "compact" => &["note", "keep", "evidence"],
            "restore" => &["revision"],
            "undo" => &[],
            _ => bail!("Unknown edit."),
        };
        ensure!(
            args.as_object()
                .is_some_and(|object| object
                    .keys()
                    .all(|name| matches!(name.as_str(), "op" | "base")
                        || keys.contains(&name.as_str()))),
            "Unexpected field in memory edit. Check the tool's help."
        );
        let mut screens = None;
        let mut parent = current.number;
        let mut source = None;
        let mut unavailable = current.unavailable.clone();
        let mut state = current.state.clone();
        match operation {
            "edit" | "compact" => {
                if operation == "compact" {
                    // Compact whole exchanges once. Keeping a turn must keep
                    // every result in it, as it did before output selection.
                    state.hidden = self
                        .hideable()?
                        .into_iter()
                        .filter(|(_, payload)| payload.exchange.is_none())
                        .map(|(id, _)| id)
                        .collect();
                    for id in ids(args, "keep")? {
                        ensure!(
                            state.hidden.remove(&id),
                            "Choose an eligible ID from the memory index."
                        );
                    }
                } else if let Some(keep) = optional(args, "keep_screen_groups") {
                    ensure!(
                        ["hide", "show", "note", "evidence"]
                            .iter()
                            .all(|key| optional(args, key).is_none()),
                        "Use keep_screen_groups in a separate edit from hide, show, note or evidence."
                    );
                    let keep = keep
                        .as_u64()
                        .context("Use a nonnegative integer for keep_screen_groups.")?;
                    screens = Some(self.hide_older_screens(&mut state.hidden, keep)?);
                } else {
                    let hide = ids(args, "hide")?;
                    let show = ids(args, "show")?;
                    ensure!(hide.is_disjoint(&show), "Choose one action per block.");
                    state.evidence.retain(|x| !hide.contains(&x.id));
                    state.hidden.extend(hide);
                    state.hidden.retain(|id| !show.contains(id));
                    if !show.is_empty() {
                        let eligible = self.hideable()?;
                        for id in show {
                            let payload = eligible.get(&id).context("Unknown payload.")?;
                            if let Some(owner) = &payload.exchange {
                                ensure!(
                                    !state.hidden.contains(owner),
                                    "Exchange {owner} is hidden. Show it to restore this output or recall the source separately."
                                );
                            }
                        }
                    }
                }
                if let Some(note) = optional(args, "note") {
                    state.note = note
                        .as_str()
                        .context("Write the note as text.")?
                        .to_string();
                }
                if let Some(selected) = optional(args, "evidence") {
                    state.evidence = serde_json::from_value(selected.clone())?;
                }
            }
            "undo" | "restore" => {
                let number = if operation == "undo" {
                    ensure!(current.number > 0, "There is no earlier revision.");
                    current.parent
                } else {
                    args["revision"]
                        .as_i64()
                        .context("Specify a revision to restore.")?
                };
                // A rewind can leave the earlier revision in the other chat.
                let restored = self.version(Some(number)).with_context(|| {
                    format!(
                        "Revision {number} is not in this chat. Set the note or evidence instead."
                    )
                })?;
                unavailable = restored.unavailable;
                if operation == "undo" {
                    parent = restored.parent;
                }
                source = Some(restored.number);
                state = restored.state;
            }
            _ => bail!("Unknown edit."),
        }
        let mut result = if screens == Some((0, 0)) {
            // A redundant trim must not take the place of the last edit in undo.
            json!({"changed":false, "revision":current.number, "prefix_changed":false})
        } else {
            self.commit(&current, operation, parent, source, state)?
        };
        if let Some((groups, images)) = screens {
            result["hidden_screen_groups"] = json!(groups);
            result["hidden_screen_images"] = json!(images);
        }
        if !unavailable.is_empty() {
            result["unavailable"] = json!(unavailable);
        }
        Ok(result)
    }

    pub fn revision(&self) -> Result<i64> {
        Ok(self.db.query_row(
            "SELECT coalesce(max(revision),0) FROM memory_revisions WHERE project=? AND thread=?",
            [self.project, self.thread],
            |r| r.get(0),
        )?)
    }

    /// Last resort for a request that does not fit. Leave out the oldest
    /// exchanges, attached files and job output. This only adds to what is
    /// already hidden. User messages, the note and selected sources stay.
    pub fn fit(&self, request: &Oversize, size: impl Fn(&[Value]) -> u64) -> Result<Fit> {
        let base = self.current()?;
        if base.number != request.base {
            return Ok(Fit::Stale);
        }
        let mut removable = BTreeMap::<String, Vec<String>>::new();
        for (block, id) in self.removable()? {
            if !base.state.hidden.contains(&id) {
                removable.entry(block).or_default().push(id);
            }
        }
        if removable.is_empty() {
            return Ok(Fit::Exhausted);
        }
        let mut hidden = base.state.hidden.clone();
        let mut blocks = Vec::new();
        self.each_block(&hidden, |_, id, items| {
            if removable.contains_key(id) {
                blocks.push((id.to_owned(), size(&items)));
            }
        })?;
        hidden.extend(removable.values().flatten().cloned());
        let mut reduced = BTreeMap::new();
        self.each_block(&hidden, |_, id, items| {
            if removable.contains_key(id) {
                reduced.insert(id.to_owned(), size(&items));
            }
        })?;
        for (id, size) in &mut blocks {
            *size = size.saturating_sub(reduced.get(id).copied().unwrap_or(0));
        }
        let saved: u64 = blocks.iter().map(|(_, size)| size).sum();
        let mut total = request.size.saturating_sub(saved);
        if total > request.limit {
            return Ok(Fit::Protected(total));
        }
        // Bring back the newest work without a gap. Up to the last exchange it may
        // use the whole limit, as Astra is most likely to need it.
        let mut room = request.limit.max(request.target);
        for (id, size) in blocks.iter().rev() {
            total += size;
            if total > room {
                break;
            }
            if removable[id].contains(id) {
                room = request.target;
            }
            for id in &removable[id] {
                hidden.remove(id);
            }
        }
        if hidden == base.state.hidden {
            return Ok(Fit::Exhausted);
        }
        let state = State {
            hidden,
            ..base.state.clone()
        };
        // The note and sources are as before, so an excerpt that is gone by
        // now must not stand in the way.
        self.save_revision(&base, "auto", base.number, None, &state)?;
        Ok(Fit::Compacted {
            revision: base.number + 1,
            previous: base.number,
        })
    }

    fn commit(
        &self,
        base: &Revision,
        operation: &str,
        parent: i64,
        restored_from: Option<i64>,
        mut state: State,
    ) -> Result<Value> {
        ensure!(state.note.len() <= NOTE_BYTES, "Notes must fit in 64 KiB.");
        ensure!(
            self.selection_ready(base.number, &state)?,
            "Memory changed. Reopen the index first."
        );
        // After a rewind, saved revisions may hide outputs that stayed in the
        // other chat. Keep those IDs, so that undoing the rewind hides them again.
        let eligible = self.hideable()?;
        ensure!(
            restored_from.is_some()
                || (state.hidden.difference(&base.state.hidden))
                    .all(|id| eligible.contains_key(id)),
            "Only exchanges, tool results, job output and upload bodies in this thread can be hidden."
        );
        self.material(&state, true)?;
        if restored_from.is_none() && state.note != base.state.note {
            // Rewrites replace the old fragments. A strict append preserves
            // all earlier boundaries, folding edits at the same step together.
            if !state.note.starts_with(&base.state.note) {
                state.anchors.clear();
            }
            if !state.note.is_empty() {
                let tail: Option<i64> = self.db.query_row(
                    "SELECT max(seq) FROM memory_blocks WHERE project=? AND thread=? AND kind<>'file'",
                    [self.project, self.thread], |row| row.get(0),
                )?;
                if let Some(seq) = tail {
                    if state.anchors.last().is_some_and(|a| a.0 == seq)
                        || state.anchors.len() >= 128
                    {
                        state.anchors.pop();
                    }
                    state.anchors.push((seq, state.note.len()));
                }
            }
        }
        self.save_revision(base, operation, parent, restored_from, &state)
    }

    fn save_revision(
        &self,
        base: &Revision,
        operation: &str,
        parent: i64,
        restored_from: Option<i64>,
        state: &State,
    ) -> Result<Value> {
        let number = base.number + 1;
        self.db
            .execute(
                "INSERT INTO memory_revisions
             (project,thread,revision,run,operation,parent,restored_from,state,note_anchors,snapshot_after)
             VALUES (?,?,?,?,?,?,?,?,?,(SELECT coalesce(max(seq),0) FROM memory_blocks))",
                params![
                    self.project,
                    self.thread,
                    number,
                    self.run,
                    operation,
                    parent,
                    restored_from,
                    serde_json::to_string(state)?,
                    (!state.anchors.is_empty())
                        .then(|| serde_json::to_string(&state.anchors))
                        .transpose()?
                ],
            )
            .context("Could not save this revision. Refresh the memory index.")?;
        Ok(json!({
            "changed":true,"revision":number,"previous":base.number,"restored_from":restored_from,
            "hidden_count":state.hidden.len(),"excerpt_count":state.evidence.len(),
            "prefix_changed":state.hidden!=base.state.hidden
        }))
    }

    /// Save notes the user wrote over `from`. Compare the words, because a
    /// version number returns after a rewind, and a newer version may only have
    /// hidden sources. Other notes win, and the reply holds them instead.
    pub fn write_note(&self, from: &str, note: &str) -> Result<Value> {
        let current = self.current()?;
        // Also a repeated save whose first reply was lost.
        if note == current.state.note {
            return Ok(json!({"changed":false,"revision":current.number}));
        }
        if from != current.state.note {
            return Ok(json!({"conflict":current.state.note,"revision":current.number}));
        }
        let state = State {
            note: note.into(),
            ..current.state.clone()
        };
        self.commit(&current, "user", current.number, None, state)
    }

    /// Whether the user saved or took back an edit of the notes at this time, in
    /// Unix seconds, or later.
    pub fn edited_since(&self, time: i64) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_revisions m
             WHERE project=?1 AND thread=?2 AND changed>=?3 AND (operation='user'
               OR operation='undo' AND EXISTS(SELECT 1 FROM memory_revisions u
                 WHERE u.project=m.project AND u.thread=m.thread
                   AND u.revision=m.revision-1 AND u.operation='user')))",
            params![self.project, self.thread, time],
            |row| row.get(0),
        )?)
    }

    /// Take back the user's latest edit while nothing has been saved after it.
    pub fn undo_note(&self, base: i64) -> Result<Value> {
        ensure!(
            self.note(base)?.1 == "user",
            "Only an edit you made can be undone here."
        );
        self.change(&json!({"op":"undo","base":base}))
    }

    pub(super) fn history(&self, args: &Value) -> Result<Value> {
        if let Some(revision) = optional(args, "revision") {
            let r = self.version(Some(revision.as_i64().context("Invalid revision.")?))?;
            return Ok(json!({"revision":r.number,"state":r.state,"unavailable":r.unavailable}));
        }
        let before = args["before"].as_i64().unwrap_or(i64::MAX);
        let mut statement = self.db.prepare(
            "SELECT revision,run,changed,operation,parent,restored_from,
                    json_array_length(state,'$.hidden'),json_array_length(state,'$.evidence')
             FROM memory_revisions WHERE project=? AND thread=? AND revision<?
             ORDER BY revision DESC LIMIT 32",
        )?;
        let revisions = statement
            .query_map(params![self.project, self.thread, before], |r| {
                Ok(json!({
                    "revision":r.get::<_,i64>(0)?,"run":r.get::<_,String>(1)?,
                    "changed":r.get::<_,i64>(2)?,"operation":r.get::<_,String>(3)?,
                    "parent":r.get::<_,i64>(4)?,"restored_from":r.get::<_,Option<i64>>(5)?,
                    "hidden_count":r.get::<_,u64>(6)?,"excerpt_count":r.get::<_,u64>(7)?
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next = revisions
            .last()
            .and_then(|r| r["revision"].as_i64())
            .filter(|n| *n > 1);
        Ok(json!({"revisions":revisions,"next":next}))
    }

    /// The inspector only needs the note, even for revisions hiding thousands
    /// of exchanges. Do not load or transmit the selection or its excerpts.
    pub fn note(&self, revision: i64) -> Result<(String, String)> {
        self.db
            .query_row(
                "SELECT json_extract(state,'$.note'),operation FROM memory_revisions
             WHERE project=? AND thread=? AND revision=?",
                params![self.project, self.thread, revision],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("This memory version is no longer available.")
    }

    /// Counts stored payload bytes, not a token estimate or provider quota.
    pub fn stats(&self) -> Result<Value> {
        let rev = self.current()?;
        let mut result = self.db.query_row(
            &format!(
                "SELECT count(*),coalesce(sum(bytes),0),coalesce(sum(redacted),0)
             FROM memory_blocks b WHERE project=?1 AND (thread=?2 OR shared=1 OR {FAMILY_BLOCK})"
            ),
            params![self.project, self.thread, self.family()?],
            |r| {
                Ok(json!({
                    "blocks":r.get::<_,u64>(0)?,"archive_bytes":r.get::<_,u64>(1)?,
                    "redacted_blocks":r.get::<_,u64>(2)?,"hidden_count":rev.state.hidden.len(),
                    "revision":rev.number,"note_bytes":rev.state.note.len()
                }))
            },
        )?;
        let (original, active): (u64, u64) = self.db.query_row(
            "WITH hidden AS MATERIALIZED (SELECT value FROM json_each(?3)),
             blocks AS (
                 SELECT coalesce(v.original_bytes,length(cast(b.items AS blob))) AS size,
                        b.kind='exchange' AND b.id IN hidden AS omitted, v.slots
                 FROM memory_blocks b LEFT JOIN memory_views v ON b.id=v.owner
                 WHERE b.project=?1 AND b.thread=?2 AND b.kind<>'file'
             )
             SELECT coalesce(sum(size),0),coalesce(sum(CASE WHEN omitted THEN 0 ELSE size
                - coalesce((SELECT sum(json_extract(value,'$.saved')) FROM json_each(slots)
                            WHERE key IN hidden),0) END),0)
             FROM blocks",
            params![
                self.project,
                self.thread,
                serde_json::to_string(&rev.state.hidden)?
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        result["history_bytes"] = json!(active);
        result["history_bytes_before_edits"] = json!(original);
        Ok(result)
    }

    pub fn budget(
        &self,
        context_window: u64,
        last_input_tokens: u64,
        reserve: u64,
    ) -> Result<Value> {
        let mut state = self.stats()?;
        state["last_request"] = request_budget(
            Some(context_window),
            Some(last_input_tokens),
            None,
            None,
            reserve,
        );
        Ok(state)
    }

    pub fn plan_checkout(&self) -> Result<CheckoutPlan> {
        Ok(CheckoutPlan {
            root: self.root.to_owned(),
            project: self.project.into(),
            thread: self.thread.into(),
            run: self.run.into(),
            original: self.current()?,
        })
    }

    pub fn checkout(&self) -> Result<Checkout> {
        self.plan_checkout()?.create()
    }

    pub fn apply(&self, checkout: &Checkout) -> Result<Value> {
        self.apply_files(&checkout.plan, checkout.read()?)
    }

    pub fn apply_checkout(&self, edit: CheckoutEdit) -> Result<Value> {
        self.apply_files(&edit.plan, edit.state)
    }

    fn apply_files(&self, checkout: &CheckoutPlan, state: State) -> Result<Value> {
        ensure!(
            checkout.project == self.project
                && checkout.thread == self.thread
                && checkout.run == self.run,
            "This checkout belongs to a different run."
        );
        if state == checkout.original.state {
            return Ok(json!({"changed":false}));
        }
        let current = self.current()?;
        ensure!(
            current.number == checkout.original.number && current.state == checkout.original.state,
            "Memory changed. Reopen before applying edits."
        );
        self.commit(
            &checkout.original,
            "files",
            checkout.original.number,
            None,
            state,
        )
    }
}

impl CheckoutPlan {
    /// Materialize the files on a blocking worker without a database connection.
    pub fn create(self) -> Result<Checkout> {
        let original = &self.original;
        let mut selection = Selection {
            base: original.number,
            hidden: json!(original.state.hidden),
            evidence: original.state.evidence.clone(),
        };
        let mut encoded = serde_json::to_vec_pretty(&selection)?;
        let abbreviated = encoded.len() > SELECTION_BYTES;
        if abbreviated {
            // A long hide list must never prevent commands from starting.
            selection.hidden = summary(original.state.hidden.len());
            encoded = serde_json::to_vec_pretty(&selection)?;
        }
        let temp = TempDir::new_in(directory(&self.root, "working-memory")?)?;
        for (name, bytes) in [
            ("memory.md", original.state.note.as_bytes()),
            ("context.json", encoded.as_slice()),
        ] {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(temp.path().join(name))?
                .write_all(bytes)?;
        }
        let lease = std::fs::File::open(temp.path())?;
        lease.try_lock()?;
        Ok(Checkout {
            _lease: lease,
            temp,
            plan: self,
            abbreviated,
        })
    }
}

impl Checkout {
    /// Read and discard the work area before committing any edits.
    pub fn finish(self) -> Result<CheckoutEdit> {
        let state = self.read()?;
        Ok(CheckoutEdit {
            plan: self.plan,
            state,
        })
    }

    fn read(&self) -> Result<State> {
        ensure!(
            self.path().symlink_metadata()?.is_dir(),
            "Invalid checkout directory."
        );
        let read = |name: &str, max: usize| -> Result<String> {
            let mut value = String::new();
            private_file(&self.path().join(name))?
                .take(max as u64 + 1)
                .read_to_string(&mut value)?;
            ensure!(
                value.len() <= max,
                "Edited memory file exceeds its size limit."
            );
            Ok(value)
        };
        let selection: Selection = serde_json::from_str(&read("context.json", SELECTION_BYTES)?)?;
        ensure!(
            selection.base == self.plan.original.number,
            "Do not change the revision number."
        );
        let hidden = if self.abbreviated {
            ensure!(
                selection.hidden == summary(self.plan.original.state.hidden.len()),
                "Use the memory tool to edit the full list of hidden IDs."
            );
            self.plan.original.state.hidden.clone()
        } else {
            serde_json::from_value(selection.hidden).context("Expected a list of hidden IDs.")?
        };
        let state = State {
            note: read("memory.md", NOTE_BYTES)?,
            hidden,
            evidence: selection.evidence,
            anchors: self.plan.original.state.anchors.clone(),
        };
        Ok(state)
    }
}

fn optional<'a>(args: &'a Value, name: &str) -> Option<&'a Value> {
    args.get(name).filter(|v| !v.is_null())
}

pub(super) fn ids(args: &Value, name: &str) -> Result<BTreeSet<String>> {
    optional(args, name)
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map(Option::unwrap_or_default)
        .context("Expected a list of eligible IDs.")
}
