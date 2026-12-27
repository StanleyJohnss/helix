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
async fn links_left_behind_do_not_redirect_attachments() -> Result<()> {
    let (_tmp, app, r) = tests::setup().await?;
    let outside = tempfile::tempdir()?;
    let vault = outside.path().canonicalize()?;
    let cwd = &r.cwd;
    fs::write(vault.join("secret.txt"), "Other file")?;
    fs::write(cwd.join("notes.txt"), "Project file")?;
    // The owner picks a name in the folder, not what a link there points to.
    let capture = |path: PathBuf| uploads::capture(&app.root, cwd, uploads::load(&json!([path])));
    symlink(vault.join("secret.txt"), cwd.join("report.txt"))?;
    symlink(&vault, cwd.join("reports"))?;
    symlink("notes.txt", cwd.join("inside.txt"))?;
    let shortcut = vault.join("shortcut");
    symlink(cwd, &shortcut)?;
    for path in [
        cwd.join("report.txt"),
        cwd.join("reports/secret.txt"),
        cwd.join("reports"),
        shortcut.join("report.txt"),
    ] {
        let error = capture(path.clone()).err().context("Followed a link")?;
        assert!(error.to_string().contains("Attach the original"), "{error}");
    }
    for path in [
        cwd.join("notes.txt"),
        cwd.join("inside.txt"),
        vault.join("secret.txt"),
    ] {
        assert_eq!(capture(path)?.len(), 1);
    }
    // A job can also place the link between the check and the read.
    assert!(commands::read_local(&cwd.join("report.txt"), 1024).is_err());
    assert!(commands::read_local(&cwd.join("reports/secret.txt"), 1024).is_err());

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
