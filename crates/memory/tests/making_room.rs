use anyhow::Result;
use helix_memory::{Fit, Memory, Oversize, init};
use rusqlite::Connection;
use serde_json::json;

#[test]
fn making_room_only_adds_to_what_is_hidden_and_can_be_undone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    let size = |items: &[serde_json::Value]| items.len() as u64 * 10;
    let try_fit = |base, size_now, limit, target| {
        let request = Oversize {
            base,
            size: size_now,
            limit,
            target,
        };
        m.fit(&request, size)
    };
    m.user("goal", "Keep this rule.")?;
    assert_eq!(try_fit(0, 10, 5, 5)?, Fit::Exhausted);
    let mut steps = Vec::new();
    for step in ["one", "two", "three", "four"] {
        let call =
            json!({"type":"function_call","name":"workspace","call_id":step,"arguments":"{}"});
        let text = format!("{step} ").repeat(200);
        let result = json!({"type":"function_call_output","call_id":step,"output":text});
        steps.push(m.exchange(step, &[call], &[result])?);
    }
    m.user("steer", "And this one.")?;
    // Astra has hidden one result of the newest step and written a note.
    let plan = m.command(json!({"op":"plan"}))?;
    let hidden = &plan["outputs"][0]["id"];
    m.command(json!({"op":"edit","hide":[hidden],"note":"Remember"}))?;
    let before = m.input()?;
    assert_eq!(before.len(), 11);

    // Two messages, a note and 50 for tools leave room for two steps.
    assert_eq!(try_fit(0, 160, 120, 120)?, Fit::Stale);
    assert_eq!(try_fit(1, 160, 70, 60)?, Fit::Protected(80));
    let found = try_fit(1, 160, 130, 120)?;
    assert_eq!(
        found,
        Fit::Compacted {
            revision: 2,
            previous: 1
        }
    );
    let after = m.input()?;
    assert_eq!(after[0], before[0]);
    // The result stays hidden in the step that stays.
    assert_eq!(after[1..6], before[5..10]);
    let note = after[6]["content"].as_str().unwrap();
    assert!(note.contains("Remember"));
    m.user("later", "New")?;
    m.command(json!({"op":"restore","revision":1}))?;
    let restored = m.input()?;
    assert_eq!(restored[..10], before[..10]);
    assert_eq!(restored[10]["content"], "New");

    // The newest step may use the limit when it is over the target.
    assert_eq!(m.revision()?, 3);
    let found = try_fit(3, 170, 110, 10)?;
    assert!(matches!(found, Fit::Compacted { .. }));
    assert!(m.input()?.contains(&before[7]));
    assert_eq!(
        try_fit(4, 110, 95, 10)?,
        Fit::Compacted {
            revision: 5,
            previous: 4
        }
    );
    assert_eq!(try_fit(5, 90, 90, 10)?, Fit::Exhausted);
    Ok(())
}
