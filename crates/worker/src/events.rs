//! Blocking kernel notifications for the dedicated worker process.
use std::{
    fs::File,
    io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr,
    time::Duration,
};

pub struct Events(OwnedFd);

impl Events {
    pub fn new() -> io::Result<Self> {
        // SAFETY: kqueue returns a new descriptor on success. macOS
        // doesn't inherit the queue in children of the worker.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: kqueue returned a fresh descriptor, owned only by this wrapper.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub fn watch_exit(&self, pid: libc::pid_t) -> io::Result<()> {
        self.add(pid as usize, libc::EVFILT_PROC, libc::NOTE_EXIT)
    }

    pub fn vnode(&self, node: &File, notes: u32) -> io::Result<()> {
        self.add(node.as_raw_fd() as usize, libc::EVFILT_VNODE, notes)
    }

    fn add(&self, ident: usize, filter: i16, fflags: u32) -> io::Result<()> {
        let change = libc::kevent {
            ident,
            filter,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: one initialized registration and no output slots.
        let status = unsafe {
            libc::kevent(
                self.0.as_raw_fd(),
                &change,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
        if status < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn wait(&self, quiet: Option<Duration>) -> io::Result<Option<u32>> {
        let timeout = quiet.map(|time| libc::timespec {
            tv_sec: time.as_secs() as _,
            tv_nsec: time.subsec_nanos() as _,
        });
        loop {
            let mut event = MaybeUninit::<libc::kevent>::uninit();
            // SAFETY: a positive count initializes our single output slot.
            // A null timeout waits indefinitely without periodic wakeups.
            let count = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    timeout.as_ref().map_or(ptr::null(), ptr::from_ref),
                )
            };
            if count == 0 {
                return Ok(None);
            }
            if count > 0 {
                // SAFETY: kevent reported filling the single event slot.
                let event = unsafe { event.assume_init() };
                if event.flags & libc::EV_ERROR != 0 {
                    return Err(io::Error::from_raw_os_error(event.data as i32));
                }
                return Ok(Some(event.fflags));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn supervisor_exit_before_the_wait_is_delivered() -> io::Result<()> {
        let events = Events::new()?;
        let mut process = Command::new("/bin/cat").stdin(Stdio::piped()).spawn()?;
        events.watch_exit(process.id() as libc::pid_t)?;
        // wait() closes the input pipe and lets cat exit before kevent runs.
        assert!(process.wait()?.success());
        let notes = events.wait(Some(Duration::from_secs(2)))?.unwrap();
        assert_ne!(notes & libc::NOTE_EXIT, 0);
        Ok(())
    }
}
