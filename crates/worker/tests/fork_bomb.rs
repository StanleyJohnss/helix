//! Alone in this binary and run one after another: the bomb uses up the process slots of every job.
use anyhow::Result;
use helix_worker::Worker;
use serde_json::json;
use tokio_util::sync::CancellationToken;

async fn a_fork_bomb_is_bounded_and_ends_with_its_job() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = dir.path().canonicalize()?;
    let root = store.join("projects/test/workspace");
    std::fs::create_dir_all(&root)?;
    let worker = Worker::with_private_root(&store)?;
    // Stops by itself after a few seconds should every limit fail.
    let script = r#"/usr/bin/perl -e 'use POSIX; $end=time+4; while (time<$end) { my $p=fork(); if (!defined $p) { open F,">limited"; close F; select undef,undef,undef,0.05 } elsif ($p==0) { POSIX::setsid() } }' & sleep 2; echo ok"#;
    let result = worker
        .execute(
            "bomb",
            &root,
            &store.join("bomb"),
            json!({"op":"bash","command":script,"timeout_secs":20}),
            CancellationToken::new(),
        )
        .await?;
    assert!(root.join("limited").exists(), "{result}");
    // The Mac can still start processes, and nothing is left of the job.
    assert!(
        std::process::Command::new("/usr/bin/true")
            .status()?
            .success()
    );
    let left = std::process::Command::new("/bin/ps")
        .args(["-axo", "command"])
        .output()?;
    assert!(!String::from_utf8_lossy(&left.stdout).contains("POSIX; $end=time+4"));
    Ok(())
}

/// Each process forks and exits at once, so its ID is stale when it is listed.
async fn a_process_that_keeps_changing_its_id_ends_with_its_job() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = dir.path().canonicalize()?;
    let root = store.join("projects/test/workspace");
    std::fs::create_dir_all(&root)?;
    let worker = Worker::with_private_root(&store)?;
    let mut previous = 0;
    for round in 0..5 {
        // Stops by itself after a few seconds should the service fail.
        let script = r#"/usr/bin/perl -e 'use POSIX; exit if fork; POSIX::setsid(); $end=time+15; while (time<$end) { open F,">>beat"; syswrite F,"x"; close F; my $p=fork(); exit if $p }' >/dev/null 2>&1 & sleep 0.3; echo ok"#;
        let id = format!("hop{round}");
        let result = worker
            .execute(
                &id,
                &root,
                &store.join(&id),
                json!({"op":"bash","command":script,"timeout_secs":20}),
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(result["ok"], true, "{result}");
        let size = || std::fs::metadata(root.join("beat")).map(|m| m.len());
        let before = size()?;
        // Check progress in this round. A cumulative throughput threshold can
        // fail on a busy host and pass later rounds without any new writes.
        assert!(before > previous + 1, "round {round}: no repeated activity");
        previous = before;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(size()?, before, "round {round}: still running");
    }
    Ok(())
}

#[tokio::test]
async fn jobs_that_only_fork_end_completely() -> Result<()> {
    a_process_that_keeps_changing_its_id_ends_with_its_job().await?;
    a_fork_bomb_is_bounded_and_ends_with_its_job().await
}
