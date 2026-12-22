//! Alone in its binary: the bomb uses up the process slots of every job.
use anyhow::Result;
use helix_worker::Worker;
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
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
