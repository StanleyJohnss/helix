//! Service boundaries for saved sources, attachments and working copies.
use super::*;
use std::{fs, os::unix::fs::symlink};

#[tokio::test]
async fn a_source_id_does_not_grant_access_to_another_projects_memory() -> Result<()> {
    let (_tmp, app, r) = tests::setup().await?;
    let project =
        commands::handle(&app, "project.create", &json!({"name":"Other"}), &uuid()).await?;
    let db = app.db.lock();
    let foreign = helix_memory::Memory::new(
        &db,
        &app.root,
        required(&project, "id")?,
        "other",
        "other-run",
    )
    .user("first", "Other project notes")?;
    let memory = r.history(&db, &app.root);
    for op in ["read", "bytes", "recall", "image"] {
        assert!(
            memory.prepare_read(&json!({"op":op,"id":foreign})).is_err(),
            "{op}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_link_cannot_redirect_a_project_working_copy() -> Result<()> {
    let (_tmp, app, _run) = tests::setup().await?;
    let folder = tempfile::tempdir()?;
    let original = folder.path().canonicalize()?;
    let project = commands::handle(
        &app,
        "project.create",
        &json!({"name":"Folder","path":original}),
        &uuid(),
    )
    .await?;
    let id = required(&project, "id")?;
    let db = app.db.lock();
    let cwd = copies::cwd(&app, &db, id, &original)?;
    fs::rename(&cwd, app.root.join("moved"))?;
    symlink(&original, &cwd)?;
    assert!(copies::cwd(&app, &db, id, &original).is_err());
    Ok(())
}
