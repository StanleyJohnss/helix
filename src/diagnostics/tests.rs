use super::*;

#[test]
fn a_panic_records_its_site_and_stack_but_not_its_payload() -> Result<()> {
    // A process-wide hook would intercept unrelated tests in the harness.
    const CHILD: &str = "HELIX_PANIC_HOOK_TEST";
    if std::env::var_os(CHILD).is_some() {
        let temp = tempfile::tempdir()?;
        let diagnostics = Diagnostics::new(temp.path());
        diagnostics.install();
        let private = "sensitive fixture payload";
        assert!(std::panic::catch_unwind(|| panic!("{private}")).is_err());
        let line = fs::read_to_string(temp.path().join("logs/service.log"))?;
        let event: Value = serde_json::from_str(&line)?;
        assert_eq!(event["kind"], "panic");
        assert!(s(&event["location"]).starts_with("tests.rs:"));
        assert!(!s(&event["backtrace"]).is_empty());
        assert!(!line.contains(private));
        let history = diagnostics.recent.lock();
        let last = history.back().unwrap();
        assert_eq!(last["location"], event["location"]);
        assert!(last.get("backtrace").is_none());
        return Ok(());
    }
    let status = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "diagnostics::tests::a_panic_records_its_site_and_stack_but_not_its_payload",
        ])
        .env(CHILD, "1")
        .status()?;
    assert!(status.success());
    Ok(())
}

#[test]
fn rotating_errors_keep_one_private_backup_and_only_structured_causes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let diagnostics = Diagnostics::new(temp.path());
    let logs = temp.path().join("logs");
    let file = logs.join("service.log");
    let backup = logs.join("service.log.1");
    let error = anyhow::Error::from(io::Error::from_raw_os_error(libc::ENOSPC))
        .context("OAuth fixture credential");
    diagnostics.error("run.settle", &error);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    for _ in 0..2 {
        OpenOptions::new()
            .write(true)
            .open(&file)?
            .set_len(LOG_BYTES)?;
        diagnostics.error("run.settle", &error);
        assert_eq!(backup.metadata()?.len(), LOG_BYTES);
        for path in [&file, &backup] {
            assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
        }
    }
    assert_eq!(fs::read_dir(logs)?.count(), 2);
    let line = fs::read_to_string(file)?;
    assert!(!line.contains("fixture credential"));
    let data: Value = serde_json::from_str(&line)?;
    assert_eq!(data["operation"], "run.settle");
    assert_eq!(data["os_code"], libc::ENOSPC);
    assert_eq!(diagnostics.log_failures.load(Ordering::Relaxed), 0);
    Ok(())
}

#[tokio::test]
async fn diagnostics_are_bounded_read_only_and_exclude_request_content() -> Result<()> {
    let (_temp, app, _) = crate::tests::setup().await?;
    let diagnostics = &app.diagnostics;
    let cursor = app.cursor.load(Ordering::Relaxed);
    let receipts = || {
        app.db
            .lock()
            .query_row("SELECT count(*) FROM receipts", [], |row| {
                row.get::<_, i64>(0)
            })
    };
    let before = receipts()?;
    for _ in 0..HISTORY {
        diagnostics.ipc(
            "snapshot",
            SLOW + Duration::from_millis(1),
            &Ok(Value::Null),
        );
    }
    diagnostics.timing(
        "db_wait",
        &diagnostics.peak_wait,
        Duration::from_secs(1),
        Location::caller(),
    );
    diagnostics.timing(
        "transaction",
        &diagnostics.peak_transaction,
        Duration::from_secs(2),
        Location::caller(),
    );
    let peak = diagnostics.peak_ipc.load(Ordering::Relaxed);
    diagnostics.ipc("snapshot.wait", Duration::from_secs(25), &Ok(Value::Null));
    let secret = "private account fixture";
    diagnostics.ipc(secret, Duration::ZERO, &Err(anyhow::anyhow!(secret)));
    let _permit = app.models.try_acquire()?;
    let snapshot = commands::handle(
        &app,
        "service.diagnostics",
        &json!({"prompt":secret}),
        &uuid(),
    )
    .await?;
    assert_eq!(snapshot["slots"]["models"]["in_use"], 1);
    assert!(snapshot["peak_us"]["db_wait"].as_u64().unwrap() >= 1_000_000);
    assert!(snapshot["peak_us"]["transaction"].as_u64().unwrap() >= 2_000_000);
    assert_eq!(snapshot["peak_us"]["ipc"], peak);
    let recent = snapshot["recent"].as_array().unwrap();
    assert_eq!(recent.len(), HISTORY);
    assert_eq!(recent[HISTORY - 3]["kind"], "db_wait");
    assert_eq!(recent[HISTORY - 2]["kind"], "transaction");
    assert_eq!(recent[HISTORY - 1]["operation"], "other");
    assert!(snapshot["turns"].as_array().unwrap().is_empty());
    assert!(!snapshot.to_string().contains(secret));
    assert!(!snapshot.to_string().contains("Prepare a report"));
    assert_eq!(app.cursor.load(Ordering::Relaxed), cursor);
    assert_eq!(receipts()?, before);
    Ok(())
}
