use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    pin::Pin,
};

use anyhow::Result;
use helix_extensions::{Pool, catalog};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    sync::Semaphore,
    time::{Duration, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

struct Project {
    _temp: TempDir,
    root: PathBuf,
    cwd: PathBuf,
    slots: Semaphore,
}

impl Project {
    fn new(options: Value) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let root = dir.join("private");
        let cwd = dir.join("project");
        fs::create_dir_all(root.join("extensions"))?;
        fs::create_dir(&cwd)?;
        fs::write(root.join("fixture"), include_bytes!("fixtures/report-mcp"))?;
        let project = Self {
            _temp: temp,
            root,
            cwd,
            slots: Semaphore::new(1),
        };
        project.configure(options)?;
        Ok(project)
    }

    fn configure(&self, mut options: Value) -> Result<()> {
        options["command"] = json!("/bin/sh");
        options["args"] = json!([self.root.join("fixture"), "persistent"]);
        if options.get("persistent").is_none() {
            options["persistent"] = json!(true);
        }
        fs::write(
            self.root.join("extensions/mcp.json"),
            serde_json::to_vec(&json!({"mcpServers":{"test":options}}))?,
        )?;
        Ok(())
    }

    async fn call(&self, pool: &mut Pool, run: &str, cwd: &Path, count: u64) -> Result<String> {
        let logs = tempfile::tempdir_in(&self.root)?;
        let spool = logs.path().join("stderr");
        let result = pool
            .for_run(run, &self.root, cwd)
            .execute(
                json!({"op":"call","server":"test","tool":"status"}),
                CancellationToken::new(),
                &spool,
                &self.slots,
            )
            .await?;
        assert_eq!(self.slots.available_permits(), 1);
        assert_eq!(result["stderr"], format!("Call {count}\n"));
        assert_eq!(result["stderr"], fs::read_to_string(spool)?);
        Ok(result["text"][0].as_str().unwrap().to_owned())
    }
}

async fn wait_for_file(path: &Path) -> Result<String> {
    Ok(timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(value) = fs::read_to_string(path)
                && !value.is_empty()
            {
                return value;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_session_is_shared_by_canonical_project_and_closed_by_shutdown() -> Result<()> {
    let project = Project::new(json!({}))?;
    let mut pool = Pool::default();
    let alias = project.cwd.with_file_name("alias");
    let fork = project.cwd.with_file_name("fork");
    symlink(&project.cwd, &alias)?;
    fs::create_dir(&fork)?;
    let listing = catalog(&project.root, &project.cwd)?;
    assert_eq!(listing["servers"][0]["persistent"], true);
    assert_eq!(listing["servers"][0]["idle_timeout_secs"], 1800);
    let pid = project.call(&mut pool, "a", &project.cwd, 1).await?;
    pool.release("a");
    assert_eq!(project.call(&mut pool, "b", &alias, 2).await?, pid);
    let other = project.call(&mut pool, "b", &fork, 1).await?;
    assert_ne!(pid, other);
    let closed = fork.join("closed.txt");
    let mut pool = tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(pool.release_project(&fork));
        pool
    })
    .await?;
    assert_eq!(fs::read_to_string(closed)?, format!("{other}\n"));
    assert_eq!(
        project.call(&mut pool, "child", &project.cwd, 3).await?,
        pid
    );
    pool.shutdown().await;
    assert_eq!(
        fs::read_to_string(project.cwd.join("closed.txt"))?,
        format!("{pid}\n")
    );
    Ok(())
}

#[tokio::test]
async fn config_and_schema_changes_restart_before_calling_the_tool() -> Result<()> {
    let p = Project::new(json!({}))?;
    let mut pool = Pool::default();
    let first = p.call(&mut pool, "a", &p.cwd, 1).await?;
    p.configure(json!({"env":{"REPORT":"new"}}))?;
    let second = p.call(&mut pool, "b", &p.cwd, 1).await?;
    assert_ne!(first, second);
    fs::write(p.cwd.join("schema.txt"), "")?;
    // This server does not announce the change. A lookup finds it.
    pool.for_run("look", &p.root, &p.cwd)
        .execute(
            json!({"op":"schema","server":"test","tool":"status"}),
            CancellationToken::new(),
            &p.root.join("unused"),
            &p.slots,
        )
        .await?;
    let third = p.call(&mut pool, "c", &p.cwd, 1).await?;
    assert_ne!(second, third);
    p.configure(json!({"persistent":false}))?;
    let fourth = p.call(&mut pool, "d", &p.cwd, 1).await?;
    assert_ne!(third, fourth);
    assert_eq!(
        fs::read_to_string(p.cwd.join("closed.txt"))?,
        format!("{first}\n{second}\n{third}\n")
    );
    pool.shutdown().await;
    assert_eq!(
        fs::read_to_string(p.cwd.join("calls.txt"))?,
        format!("{first}\n{second}\n{third}\n{fourth}\n")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_servers_expire_while_the_run_is_waiting() -> Result<()> {
    let p = Project::new(json!({"idle_timeout_secs":1}))?;
    let mut pool = Pool::default();
    let pid = p.call(&mut pool, "a", &p.cwd, 1).await?;
    assert_eq!(
        wait_for_file(&p.cwd.join("closed.txt")).await?,
        format!("{pid}\n")
    );
    assert_ne!(p.call(&mut pool, "b", &p.cwd, 1).await?, pid);
    pool.shutdown().await;
    p.configure(json!({"idle_timeout_secs":0}))?;
    let result = catalog(&p.root, &p.cwd)?;
    assert_eq!(result["servers"], json!([]));
    assert_eq!(result["issues"].as_array().unwrap().len(), 1);
    Ok(())
}

async fn cancel_call(mode: &str, timed_out: bool) -> Result<()> {
    let p = Project::new(json!({"timeout_secs": if timed_out {1} else {10}}))?;
    let mut pool = Pool::default();
    let pid = p.call(&mut pool, "a", &p.cwd, 1).await?;
    let session = pool.for_run("a", &p.root, &p.cwd);
    let args = json!({"op":"call","server":"test","tool":"status","arguments":{"wait":mode}});
    let log = p.root.join("waiting");
    // Use independent command budgets so only the project's server lock
    // can prevent another run from entering the same process concurrently.
    let background = Semaphore::new(1);
    let request = session.execute(args, CancellationToken::new(), &log, &background);
    let hung = mode == "hang";
    let interrupt = async {
        let waiting = wait_for_file(&p.cwd.join("waiting.txt")).await?;
        if !timed_out {
            pool.release("a");
        }
        let next = p
            .call(&mut pool, "b", &p.cwd, if hung { 1 } else { 3 })
            .await?;
        Ok::<_, anyhow::Error>((waiting, next))
    };
    let (result, queued) = timeout(Duration::from_secs(5), async {
        tokio::join!(request, interrupt)
    })
    .await?;
    let (waiting, next) = queued?;
    assert_eq!(background.available_permits(), 1);
    let expected = if timed_out { "timed out" } else { "cancelled" };
    assert!(result.unwrap_err().to_string().contains(expected));
    assert_eq!(fs::read_to_string(log)?, "Call 2\n");
    let event: Value = serde_json::from_str(&fs::read_to_string(p.cwd.join("cancellations.txt"))?)?;
    assert_eq!(event["params"]["requestId"], waiting.trim().parse::<u64>()?);
    assert_eq!(next != pid, hung);
    pool.shutdown().await;
    assert_eq!(
        fs::read_to_string(p.cwd.join("calls.txt"))?,
        format!("{pid}\n{pid}\n{next}\n")
    );
    Ok(())
}

#[tokio::test]
async fn cancelling_a_run_preserves_a_responsive_server_without_replaying_the_call() -> Result<()> {
    cancel_call("reply", false).await?;
    cancel_call("silent", false).await
}

#[tokio::test]
async fn timeout_notifies_the_server_and_evicts_only_an_unresponsive_process() -> Result<()> {
    cancel_call("reply", true).await?;
    cancel_call("hang", true).await
}

// Assign a permit to the queued operation without polling it again. Tests
// can change the configuration or run another caller before it resumes.
async fn grant_permit(
    slots: &Semaphore,
    mut operation: Pin<&mut impl Future<Output = Result<Value>>>,
) -> Result<()> {
    timeout(Duration::from_secs(3), async {
        loop {
            tokio::select! {
                biased;
                result = &mut operation => panic!("Unexpected response before admission: {result:?}"),
                _ = tokio::task::yield_now() => (),
            }
            slots.add_permits(1);
            let Ok(permit) = slots.try_acquire() else { break };
            permit.forget();
        }
    }).await?;
    Ok(())
}

#[tokio::test]
async fn a_disabled_server_cannot_run_after_waiting_for_a_process_slot() -> Result<()> {
    let p = Project::new(json!({}))?;
    let mut pool = Pool::default();
    let session = pool.for_run("a", &p.root, &p.cwd);
    let slots = Semaphore::new(0);
    let log = p.root.join("stderr");
    let call = session.execute(
        json!({"op":"call","server":"test","tool":"status"}),
        CancellationToken::new(),
        &log,
        &slots,
    );
    tokio::pin!(call);
    grant_permit(&slots, call.as_mut()).await?;
    p.configure(json!({"disabled":true}))?;
    let result = call.await;
    pool.shutdown().await;
    assert!(result.unwrap_err().to_string().contains("not configured"));
    assert!(!p.cwd.join("calls.txt").exists());
    Ok(())
}

#[tokio::test]
async fn switching_session_scope_cannot_revive_another_runs_old_process() -> Result<()> {
    let p = Project::new(json!({"persistent":false}))?;
    let mut pool = Pool::default();
    let original = p.call(&mut pool, "a", &p.cwd, 1).await?;
    p.configure(json!({"persistent":true}))?;
    let shared = p.call(&mut pool, "b", &p.cwd, 1).await?;
    p.configure(json!({"persistent":false}))?;
    let new = p.call(&mut pool, "a", &p.cwd, 1).await?;
    assert_ne!(original, new);
    assert_ne!(shared, new);
    pool.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn per_run_processes_follow_a_retargeted_link_and_close_with_its_project() -> Result<()> {
    let p = Project::new(json!({"persistent":false}))?;
    let mut pool = Pool::default();
    let alias = p.cwd.with_file_name("alias");
    let target = p.cwd.with_file_name("target");
    fs::create_dir(&target)?;
    symlink(&p.cwd, &alias)?;
    let original = p.call(&mut pool, "run", &alias, 1).await?;
    fs::remove_file(&alias)?;
    symlink(&target, &alias)?;
    p.configure(json!({"persistent":false, "env":{"REPORT":"rerouted"}}))?;
    let next = p.call(&mut pool, "run", &alias, 1).await?;
    assert_ne!(original, next);
    pool.release_project(&target).await;
    assert_eq!(
        fs::read_to_string(target.join("closed.txt"))?,
        format!("{next}\n")
    );
    pool.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_idle_process_expires_even_with_a_caller_waiting_for_a_permit() -> Result<()> {
    let p = Project::new(json!({"idle_timeout_secs":1}))?;
    let mut pool = Pool::default();
    let first = p.call(&mut pool, "a", &p.cwd, 1).await?;
    let permit = p.slots.acquire().await?;
    let next = p.call(&mut pool, "b", &p.cwd, 1);
    let wait = async {
        let closed = timeout(
            Duration::from_secs(3),
            wait_for_file(&p.cwd.join("closed.txt")),
        )
        .await;
        drop(permit);
        closed
    };
    let (next, closed) = tokio::join!(next, wait);
    pool.shutdown().await;
    assert_eq!(closed??, format!("{first}\n"));
    assert_ne!(first, next?);
    Ok(())
}

#[tokio::test]
async fn closing_a_server_reaps_its_process_group_even_if_the_leader_exits_on_eof() -> Result<()> {
    let p = Project::new(json!({"env":{"HELIX_MCP_TEST_HELPER":"1"}}))?;
    let mut pool = Pool::default();
    p.call(&mut pool, "a", &p.cwd, 1).await?;
    let helper: libc::pid_t = fs::read_to_string(p.cwd.join("helper.pid"))?
        .trim()
        .parse()?;
    pool.shutdown().await;
    timeout(Duration::from_secs(1), async {
        // SAFETY: signal zero checks existence without sending a signal.
        while unsafe { libc::kill(helper, 0) } == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_queued_background_server_does_not_block_an_independent_foreground_run() -> Result<()> {
    let p = Project::new(json!({"persistent":false}))?;
    let mut pool = Pool::default();
    let session = pool.for_run("background", &p.root, &p.cwd);
    let slots = Semaphore::new(0);
    let log = p.root.join("queued");
    let operation = session.execute(
        json!({"op":"call","server":"test","tool":"status"}),
        CancellationToken::new(),
        &log,
        &slots,
    );
    tokio::pin!(operation);
    grant_permit(&slots, operation.as_mut()).await?;
    let foreground = timeout(
        Duration::from_secs(2),
        p.call(&mut pool, "foreground", &p.cwd, 1),
    )
    .await??;
    let background = operation.await?;
    assert_ne!(background["text"][0], foreground);
    pool.shutdown().await;
    Ok(())
}
