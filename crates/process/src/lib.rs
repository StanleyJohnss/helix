//! Darwin process identity, peer inspection and interruptible waits shared
//! by the service and the programs it communicates with.
use std::{
    ffi::{CStr, OsString},
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::ffi::OsStringExt,
    },
    time::{Duration, Instant},
};

pub fn uid() -> libc::uid_t {
    // SAFETY: getuid reads the calling process's real UID and takes no arguments.
    unsafe { libc::getuid() }
}

pub fn effective_uid() -> libc::uid_t {
    // SAFETY: geteuid reads the calling process's effective UID without pointers.
    unsafe { libc::geteuid() }
}

pub fn peer_uid(socket: &impl AsFd) -> Option<libc::uid_t> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: the borrowed descriptor stays open. The two distinct outputs
    // have the uid_t and gid_t sizes and alignment required by getpeereid.
    let rc = unsafe { libc::getpeereid(socket.as_fd().as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

pub fn peer_pid(socket: &impl AsFd) -> Option<libc::pid_t> {
    let mut pid: libc::pid_t = 0;
    let size = size_of_val(&pid) as libc::socklen_t;
    let mut len = size;
    // SAFETY: LOCAL_PEERPID writes one pid_t. The socket stays open and
    // len describes exactly the writable storage at pid.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_fd().as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (rc == 0 && len == size && pid > 0).then_some(pid)
}

fn path_from(query: impl FnOnce(&mut [u8]) -> i32) -> Option<OsString> {
    let mut bytes = [0; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // Both libproc functions return the length excluding their trailing NUL.
    let len = usize::try_from(query(&mut bytes)).ok()?;
    let path = CStr::from_bytes_with_nul(bytes.get(..=len)?).ok()?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_bytes().to_vec()))
}

pub fn executable(pid: libc::pid_t) -> Option<OsString> {
    path_from(|buf| {
        // SAFETY: buf is exclusively writable up to the exact libproc limit.
        unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) }
    })
}

/// Use the connection's audit token, including the PID version, for lookup.
pub fn peer_executable(socket: &impl AsFd) -> Option<OsString> {
    // Darwin's audit_token_t is eight natural_t (32-bit) words.
    type Token = [u32; 8];
    // SAFETY: libproc.h takes a pointer to audit_token_t, an output buffer
    // and its uint32_t size, returning an int byte count.
    unsafe extern "C" {
        fn proc_pidpath_audittoken(token: *mut Token, buf: *mut libc::c_void, size: u32) -> i32;
    }
    let mut token = [0; 8];
    let size = size_of::<Token>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: token has audit_token_t layout and alignment. len supplies
    // its capacity and libproc only sees a complete, successful reply.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_fd().as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            (&raw mut token).cast(),
            &mut len,
        )
    };
    if rc != 0 || len != size {
        return None;
    }
    path_from(|buf| {
        // SAFETY: token is the full kernel result and buf is writable for
        // exactly the stated byte count. Both outlive this synchronous call.
        unsafe { proc_pidpath_audittoken(&mut token, buf.as_mut_ptr().cast(), buf.len() as u32) }
    })
}

pub fn readable(input: &impl AsFd, timeout: Duration) -> io::Result<bool> {
    let mut fd = libc::pollfd {
        fd: input.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    poll_until(timeout, |ms| {
        // SAFETY: input keeps the descriptor open and fd is one writable
        // pollfd. Hangup also wakes the caller so it can observe EOF.
        match unsafe { libc::poll(&mut fd, 1, ms) } {
            -1 => Err(io::Error::last_os_error()),
            n => Ok(n > 0),
        }
    })
}

fn poll_until(
    timeout: Duration,
    mut poll: impl FnMut(i32) -> io::Result<bool>,
) -> io::Result<bool> {
    let started = Instant::now();
    let mut remaining = timeout;
    loop {
        let ms = remaining.as_nanos().div_ceil(1_000_000);
        match poll(i32::try_from(ms).unwrap_or(i32::MAX)) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Ok(false) if ms > i32::MAX as u128 => {}
            result => return result,
        }
        remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(false);
        }
    }
}

/// Observe a direct child without freeing its process group ID. The caller
/// can still signal the group before reaping the child with wait().
pub fn child_exited(pid: u32) -> io::Result<bool> {
    loop {
        // SAFETY: Darwin siginfo_t consists of integers and nullable pointers.
        // Zero gives a zero PID if WNOHANG reports no exit. waitid writes only
        // to this aligned local, and P_PID limits the request to one child.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            if libc::waitid(libc::P_PID, pid, &mut info, flags) == 0 {
                return Ok(info.si_pid != 0);
            }
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn rejects_incomplete_or_oversized_process_paths() {
        for n in [-1, 0, 2, libc::PROC_PIDPATHINFO_MAXSIZE, i32::MAX] {
            assert_eq!(
                path_from(|bytes| {
                    bytes[0] = b'/';
                    n
                }),
                None,
                "{n}"
            );
        }
    }

    #[test]
    fn a_connected_peer_reports_the_actual_process_and_user() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let pid = std::process::id() as i32;
        assert_eq!(peer_uid(&socket), Some(effective_uid()));
        assert_eq!(peer_pid(&socket), Some(pid));
        let program = std::env::current_exe()
            .unwrap()
            .canonicalize()
            .unwrap()
            .into_os_string();
        assert_eq!(executable(pid), Some(program.clone()));
        assert_eq!(peer_executable(&socket), Some(program));
    }

    #[test]
    fn a_signal_does_not_end_the_wait_or_force_a_read() {
        let mut calls = 0;
        let ready = poll_until(Duration::from_secs(3), |ms| {
            assert!((1..=3000).contains(&ms));
            calls += 1;
            if calls == 1 {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(false)
            }
        });
        assert!(!ready.unwrap());
        assert_eq!(calls, 2);
    }
}
