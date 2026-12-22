//! Ending a confined job completely and keeping it from starving the Mac.
//!
//! A process can leave its group with `setsid` and drop its parent and its
//! environment, but never its sandbox. Each profile therefore allows one Mach
//! service name made up for that job. Asking the kernel which processes may
//! look up that name finds every descendant. A second made-up name, which no
//! Helix profile allows, rules out processes that may look up anything.

use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::{CString, c_char, c_int},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    time::{Duration, Instant},
};

/// Stop confined jobs before the disk is full enough to harm the owner's
/// other apps or the service database.
pub(crate) const DISK_FLOOR: u64 = 2 * 1024 * 1024 * 1024;
/// How long to chase processes that keep forking.
const PATIENCE: Duration = Duration::from_secs(5);

const FILTER_GLOBAL_NAME: c_int = 2;
/// Do not log a denial for each question.
const NO_REPORT: c_int = 0x4000_0000;

unsafe extern "C" {
    fn sandbox_check(pid: libc::pid_t, operation: *const c_char, filter: c_int, ...) -> c_int;
}

/// The name shared by all jobs of one Helix data folder.
pub(crate) fn service_marker(data: &Path) -> String {
    let hash = Sha256::digest(data.as_os_str().as_bytes());
    let id: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("org.helix.jobs.{id}")
}

fn allows(pid: libc::pid_t, name: &str) -> bool {
    let Ok(name) = CString::new(name) else {
        return false;
    };
    // SAFETY: both strings are NUL-terminated and the filter takes one string.
    unsafe {
        sandbox_check(
            pid,
            c"mach-lookup".as_ptr(),
            FILTER_GLOBAL_NAME | NO_REPORT,
            name.as_ptr(),
        ) == 0
    }
}

fn all_pids() -> Vec<libc::pid_t> {
    // SAFETY: a null buffer asks for the number of processes.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut pids = vec![0 as libc::pid_t; count.max(0) as usize + 1024];
    // SAFETY: the kernel writes at most the given number of bytes.
    let found = unsafe {
        libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            size_of_val(pids.as_slice()) as c_int,
        )
    };
    pids.truncate(found.max(0) as usize);
    pids
}

/// Kill every process confined with this marker. Returns whether none is left.
///
/// A job can fork and exit in a loop, so that its process ID is new every
/// fraction of a millisecond. Each process is therefore killed the moment it
/// is recognized, and later scans only look at IDs they have not seen.
pub(crate) fn stop_all(marker: &str) -> bool {
    let end = Instant::now() + PATIENCE;
    let control = format!("{marker}.none");
    let own = std::process::id() as libc::pid_t;
    let mut others = HashSet::new();
    let mut quiet = 0;
    loop {
        let pids = all_pids();
        let mut calm = !pids.is_empty();
        let mut seen = HashSet::with_capacity(pids.len());
        for pid in pids {
            if pid <= 1 || pid == own || others.contains(&pid) {
                seen.insert(pid);
            } else if allows(pid, marker) && !allows(pid, &control) {
                // SAFETY: only signals a process that carries this marker.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                calm = false;
            // SAFETY: signal 0 only asks whether the process exists.
            } else if unsafe { libc::kill(pid, 0) } == 0
                || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                seen.insert(pid);
            } else {
                // Gone before the check, so it may have left a child.
                calm = false;
            }
        }
        // Forget IDs that ended, since the system uses them again.
        others = seen;
        quiet = if calm { quiet + 1 } else { 0 };
        if quiet == 3 {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        if calm {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Leave a quarter of the user's process slots to everything else, so a fork
/// bomb cannot stop the service or the owner's apps from starting processes.
/// Runs between fork and exec.
pub(crate) fn limit_processes() -> io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls are async-signal-safe and use a valid struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NPROC, &mut limit) != 0 {
            return Err(io::Error::last_os_error());
        }
        let most = limit.rlim_cur / 4 * 3;
        limit.rlim_cur = most;
        limit.rlim_max = most;
        if libc::setrlimit(libc::RLIMIT_NPROC, &limit) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Whether the volume holding `path` has less than `floor` bytes left.
pub(crate) fn low_disk(path: &Path, floor: u64) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: statfs fills the struct when it returns 0.
    unsafe {
        if libc::statfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return false;
        }
        let info = info.assume_init();
        info.f_bavail.saturating_mul(u64::from(info.f_bsize)) < floor
    }
}
