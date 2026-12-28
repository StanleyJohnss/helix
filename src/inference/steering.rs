//! Bridge the durable inbox to one in-flight Responses stream. The server
//! cannot own an attachment. Its held copy stays in SQLite's custody until
//! the corresponding user item and preceding output commit together.
use super::*;
use helix_provider::Steer;
use tokio::sync::oneshot;

pub(super) struct Offer {
    id: String,
    intake: uploads::Intake,
    ack: Option<oneshot::Sender<bool>>,
    revoke: CancellationToken,
}

pub(super) struct Delivery<'a> {
    app: &'a App,
    run: &'a Run,
    turn: &'a str,
    pub listening: bool,
    pub offered: Option<Offer>,
    committed: usize,
}

impl<'a> Delivery<'a> {
    pub fn new(app: &'a App, run: &'a Run, turn: &'a str) -> Self {
        Self {
            app,
            run,
            turn,
            listening: false,
            offered: None,
            committed: 0,
        }
    }

    /// Wait without polling during a long response. Register before checking
    /// the database so a commit between the read and the await cannot be lost.
    pub async fn offer(
        app: &App,
        r: &Run,
        base: i64,
        generation: u64,
        tx: &mpsc::Sender<Steer>,
        cancel: &CancellationToken,
    ) -> Result<Offer> {
        let mut intake = uploads::Intake::default();
        loop {
            let changed = app.followup_changed.notified();
            let prepared = app.transaction(|db| {
                r.check_effect(db)?;
                let Some(message) = followups::next_steer(db, &r.id)? else {
                    return Ok(None);
                };
                // An automatic successor inherits the active request. Leave
                // this message queued if the next request needs fresh context.
                if generation != app.instruction_writer.generation()
                    || base != r.history(db, &app.root).revision()?
                {
                    return Ok(None);
                }
                ensure!(
                    message["account"] == r.account && message["revision"] == r.revision,
                    "Stale follow-up"
                );
                let id = required(&message, "id")?.to_owned();
                let source = format!("followup:{id}");
                if !intake.ready_for(db, &r.id, Some(&source))? {
                    return Ok(Some(None));
                }
                let item = uploads::for_steer(&mut intake, db, &r.id, &source, &message)?;
                db.execute(
                    "UPDATE inbox SET payload=json_set(payload,'$.status','steering')
                    WHERE run=? AND source=?",
                    params![r.id, source],
                )?;
                Ok(Some(Some((id, item))))
            })?;
            match prepared {
                None => changed.await,
                Some(None) => {
                    let root = app.root.clone();
                    let stop = cancel.child_token();
                    let _stop = stop.clone().drop_guard();
                    intake =
                        tokio::task::spawn_blocking(move || intake.read(&root, &stop)).await??;
                }
                Some(Some((id, item))) => {
                    let (ack, accepted) = oneshot::channel();
                    let revoke = CancellationToken::new();
                    let offer = Offer {
                        id: id.clone(),
                        intake,
                        ack: Some(ack),
                        revoke: revoke.clone(),
                    };
                    // One candidate per response. A closed stream takes the
                    // normal local path in settle, even if this send raced it.
                    let _ = tx.try_send(Steer {
                        id,
                        input: vec![item],
                        revoke,
                        accepted,
                    });
                    return Ok(offer);
                }
            }
        }
    }

    fn transition(&self, from: &str, to: &str) -> Result<bool> {
        let Some(offer) = &self.offered else {
            return Ok(false);
        };
        self.app.transaction(|db| {
            Ok(db.execute(
                "UPDATE inbox SET payload=json_set(payload,'$.status',?1)
                WHERE run=?2 AND source=?3 AND consumed=0 AND json_extract(payload,'$.status')=?4
                AND json_extract(payload,'$.revision')=?5",
                params![
                    to,
                    self.run.id,
                    format!("followup:{}", offer.id),
                    from,
                    self.run.revision
                ],
            )? == 1)
        })
    }

    fn release(&mut self) -> Result<()> {
        if let Some(offer) = &self.offered {
            if !self.transition("steering", "queued")? {
                self.transition("accepted", "queued")?;
            }
            offer.revoke.cancel();
            self.offered = None;
        }
        Ok(())
    }

    pub fn event(&mut self, stream: &mut Stream, event: &Value) -> Result<()> {
        let kind = s(&event["type"]);
        match kind {
            "response.created" => {
                self.listening = self.offered.is_none() && event["helix_steer"] == true
            }
            "response.steer.accepted" | "response.steer.failed"
                if self
                    .offered
                    .as_ref()
                    .is_some_and(|o| event["helix_id"] == o.id) =>
            {
                if kind == "response.steer.failed" {
                    self.release()?;
                } else {
                    // Editing or withdrawing before this write wins. The
                    // provider must drop that continuation, even if it arrived.
                    let won = self.transition("steering", "accepted")?;
                    if let Some(ack) = self.offered.as_mut().and_then(|o| o.ack.take()) {
                        let _ = ack.send(won);
                    }
                    if !won {
                        self.release()?;
                    }
                }
            }
            "helix.steered" | "helix.partial" => {
                stream.flush(self.app, self.run, self.turn)?;
                self.commit(event)?;
                stream.reset_items();
            }
            "helix.replay" => {
                self.listening = false;
                self.release()?;
                stream.flush(self.app, self.run, self.turn)?;
                stream.reset_items();
                self.app
                    .transaction(|db| self.detach_tail(db, self.committed, false))?;
            }
            _ => stream.receive(self.app, self.run, self.turn, event)?,
        }
        Ok(())
    }

    /// The successor starts at the first index after the completed prefix.
    /// Keep any visible unfinished tail in the transcript under a distinct
    /// source so that the next result cannot overwrite it or inherit its time.
    fn detach_tail(&self, db: &Connection, first: usize, steered: bool) -> Result<()> {
        let run = &self.run.id;
        let turn = self.turn;
        if steered {
            db.execute(
                "UPDATE events SET text=(SELECT text FROM live_events WHERE id=events.id),
                 kind=CASE WHEN kind='assistant' THEN 'commentary' ELSE kind END,
                 data=json_object('steered',json('true'))
                 WHERE run=? AND source LIKE ? AND json_extract(data,'$.streaming')=1",
                params![run, format!("{turn}:%")],
            )?;
        }
        interrupt(db, Some(run), Some(turn))?;
        db.execute(
            "UPDATE events SET source=?1||source WHERE run=?2 AND source LIKE ?3
             AND CAST(substr(source,length(?4)+2) AS INTEGER)>=?5",
            params![
                format!("fragment:{}:", uuid()),
                run,
                format!("{turn}:%"),
                turn,
                first
            ],
        )?;
        Ok(())
    }

    fn commit(&mut self, event: &Value) -> Result<()> {
        let output = event["output"]
            .as_array()
            .context("Missing partial output")?;
        ensure!(
            event["index"] == self.committed,
            "Out of order continuation"
        );
        let (app, r, turn) = (self.app, self.run, self.turn);
        let applied = event["type"] == "helix.steered";
        app.transaction(|db| {
            r.check_effect(db)?;
            if !output.is_empty() {
                record_at(db, r, turn, event, false, self.committed)?;
                let key = format!("{turn}:partial:{}", self.committed);
                r.history(db, &app.root).exchange(&key, output, &[])?;
            }
            if applied {
                self.detach_tail(db, self.committed + output.len(), true)?;
                let offer = self.offered.as_mut().context("Missing steer")?;
                ensure!(event["helix_id"] == offer.id, "Unexpected steer");
                let row = one(db, "SELECT json_object('source',source,'data',json(payload))
                    FROM inbox WHERE run=? AND source=? AND consumed=0 AND json_extract(payload,'$.status')='accepted'",
                    params![r.id, format!("followup:{}", offer.id)])?;
                followups::include(app, db, r, &row, &mut offer.intake)?;
                runtime::reset_repetitions(db, &r.id)?;
            }
            Ok(())
        })?;
        self.committed += output.len();
        if applied {
            self.offered = None;
        }
        Ok(())
    }

    pub fn settle(&mut self, result: &mut Result<Value>) -> Result<()> {
        if let Ok(response) = result {
            if self.committed > 0 {
                let output = response["output"]
                    .as_array_mut()
                    .context("Missing successor output")?;
                ensure!(
                    output.len() >= self.committed,
                    "Missing continuation prefix"
                );
                output.drain(..self.committed);
                response["helix_offset"] = json!(self.committed);
            }
            if let Some(offer) = &self.offered
                && response["helix_steers"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|i| i["id"] == offer.id && i["pending"] == true)
                })
            {
                // The user item stays locked until the calls and results
                // form one complete exchange. The next intake archives it.
                return Ok(());
            }
        }
        self.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn edits_before_an_offer_keep_the_followup_for_fresh_context() -> Result<()> {
        for command in ["instructions.set", "memory.edit"] {
            let (_tmp, app, r) = crate::tests::setup().await?;
            let (tx, mut rx) = mpsc::channel(1);
            let cancel = CancellationToken::new();
            let candidate = Delivery::offer(&app, &r, 0, 0, &tx, &cancel);
            tokio::pin!(candidate);
            assert!(futures_util::poll!(&mut candidate).is_pending());
            let edit = if command == "memory.edit" {
                json!({"thread":r.thread,"run":r.id,"base":"","note":"Use metric units."})
            } else {
                json!({"text":"Use metric units."})
            };
            commands::handle(&app, command, &edit, &uuid()).await?;
            let message = json!({"run":r.id,"revision":r.revision,"account":r.account,"text":"Apply that correction."});
            commands::handle(&app, "followup.queue", &message, &uuid()).await?;
            assert!(
                futures_util::poll!(&mut candidate).is_pending(),
                "{command}"
            );
            assert!(rx.try_recv().is_err());
            app.transaction(|db| {
                runtime::receive(&app, db, &r)?;
                let input = request(&r, db, &app)?["input"].to_string();
                assert!(input.contains("Use metric units."));
                assert_eq!(input.matches("Apply that correction.").count(), 1);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn accepted_steer_archives_the_exact_offer_once_at_the_response_boundary() -> Result<()> {
        for applied in [true, false] {
            let (_tmp, app, r) = crate::tests::setup().await?;
            let file = r.cwd.join("report.txt");
            std::fs::write(&file, "Original attachment")?;
            let mut args = json!({"run":r.id,"revision":r.revision,"account":r.account,"text":"Wait for later","delivery":"after_turn"});
            commands::handle(&app, "followup.queue", &args, &uuid()).await?;
            let (tx, mut rx) = mpsc::channel(1);
            let cancel = CancellationToken::new();
            let candidate = Delivery::offer(&app, &r, 0, 0, &tx, &cancel);
            tokio::pin!(candidate);
            assert!(futures_util::poll!(&mut candidate).is_pending());
            assert!(rx.try_recv().is_err());
            let id = uuid();
            args["delivery"] = json!("next_safe");
            args["text"] = json!("New direction");
            args["files"] = json!([file]);
            args["context"] = json!([{"path":file,"quote":"Original selection"}]);
            commands::handle(&app, "followup.queue", &args, &id).await?;
            std::fs::remove_file(file)?;
            let mut delivery = Delivery::new(&app, &r, "turn");
            delivery.offered = Some(candidate.await?);
            let steer = rx.try_recv()?;
            assert_eq!(steer.id, id);
            let user = &steer.input[0];
            assert!(user.to_string().contains("Original attachment"));
            assert!(user.to_string().contains("Original selection"));
            let mut stream = Stream::default();
            delivery.event(
                &mut stream,
                &json!({"type":"response.steer.accepted","helix_id":id}),
            )?;
            assert!(steer.accepted.await?);
            args["id"] = json!(id);
            assert!(
                commands::handle(&app, "followup.retract", &args, &uuid())
                    .await
                    .is_err()
            );
            let first = json!({"type":"message","phase":"commentary","role":"assistant","content":[{"type":"output_text","text":"First"}]});
            let last = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"Last"}]});
            if applied {
                delivery.event(
                    &mut stream,
                    &json!({"type":"response.output_text.delta","output_index":0,"delta":"Fi"}),
                )?;
                delivery.event(
                    &mut stream,
                    &json!({"type":"response.output_text.delta","output_index":1,"delta":"Unfinished"}),
                )?;
                delivery.event(
                    &mut stream,
                    &json!({"type":"helix.steered","helix_id":id,"index":0,"output":[first]}),
                )?;
                delivery.event(
                    &mut stream,
                    &json!({"type":"response.output_text.delta","output_index":1,"delta":"La"}),
                )?;
                stream.flush(&app, &r, "turn")?;
                let mut response = Ok(json!({"output":[first,last]}));
                delivery.settle(&mut response)?;
                let response = response?;
                app.transaction(|db| {
                    record(db, &r, "turn", &response, false)?;
                    r.history(db, &app.root).exchange(
                        "turn",
                        response["output"].as_array().unwrap(),
                        &[],
                    )?;
                    let events = rows(
                        db,
                        "SELECT json_quote(text) FROM events WHERE run=?
                        AND (source LIKE '%turn:%' OR source LIKE 'followup:%') ORDER BY id",
                        [&r.id],
                    )?;
                    assert_eq!(events, ["First", "Unfinished", "New direction", "Last"]);
                    Ok(())
                })?;
            } else {
                delivery.event(
                    &mut stream,
                    &json!({"type":"response.steer.failed","helix_id":id}),
                )?;
                assert!(followups::pending_safe(&app.db.lock(), &r.id)?);
            }
            app.transaction(|db| {
                for _ in 0..2 {
                    runtime::receive(&app, db, &r)?;
                    let replay = r.history(db, &app.root).replay_items()?;
                    assert_eq!(replay.iter().filter(|item| *item == user).count(), 1);
                    if applied {
                        assert!(replay.ends_with(&[first.clone(), user.clone(), last.clone()]));
                    }
                }
                assert_eq!(followups::list(db, Some(&r.thread))?.len(), 1);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_edit_that_wins_the_acknowledgement_race_rejects_the_stale_successor() -> Result<()>
    {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let id = uuid();
        let mut args = json!({"run":r.id,"account":r.account,"revision":r.revision,"text":"Old"});
        commands::handle(&app, "followup.queue", &args, &id).await?;
        let (tx, mut rx) = mpsc::channel(1);
        let mut delivery = Delivery::new(&app, &r, "turn");
        delivery.offered =
            Some(Delivery::offer(&app, &r, 0, 0, &tx, &CancellationToken::new()).await?);
        let steer = rx.try_recv()?;
        args["id"] = json!(id);
        args["text"] = json!("Corrected");
        commands::handle(&app, "followup.edit", &args, &uuid()).await?;
        delivery.event(
            &mut Stream::default(),
            &json!({"type":"response.steer.accepted","helix_id":id}),
        )?;
        assert!(!steer.accepted.await?);
        assert!(steer.revoke.is_cancelled());
        app.transaction(|db| {
            runtime::receive(&app, db, &r)?;
            let replay = r.history(db, &app.root).replay_items()?;
            assert_eq!(replay.last().unwrap()["content"], "Corrected");
            assert!(!replay.iter().any(|item| item["content"] == "Old"));
            Ok(())
        })
    }
}
