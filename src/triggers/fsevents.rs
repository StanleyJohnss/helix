//! A minimal binding to macOS file system events. It reports only that
//! something below a folder changed.
use core_foundation::{array::CFArray, base::TCFType, string::CFString};
use std::{
    ffi::{c_char, c_void},
    time::Duration,
};

type Raw = *mut c_void;

#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    describe: Option<extern "C" fn(*const c_void) -> *const c_void>,
}

type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *const Context,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Raw;
    fn FSEventStreamSetDispatchQueue(stream: Raw, queue: Raw);
    fn FSEventStreamStart(stream: Raw) -> u8;
    fn FSEventStreamStop(stream: Raw);
    fn FSEventStreamInvalidate(stream: Raw);
    fn FSEventStreamRelease(stream: Raw);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> Raw;
    fn dispatch_release(object: Raw);
}

const SINCE_NOW: u64 = u64::MAX;
/// Also report when the folder itself is moved, deleted or created again.
const WATCH_ROOT: u32 = 0x4;

type Notice = Box<dyn Fn() + Send + Sync>;

pub struct Stream {
    stream: Raw,
    queue: Raw,
}

// The stream is used only to stop it, and FSEvents allows that from any thread.
unsafe impl Send for Stream {}
unsafe impl Sync for Stream {}

extern "C" fn changed(
    _: *const c_void,
    info: *mut c_void,
    _: usize,
    _: *mut c_void,
    _: *const u32,
    _: *const u64,
) {
    // SAFETY: `info` is the boxed notice the stream owns until its release.
    unsafe { (*info.cast::<Notice>())() }
}

extern "C" fn release(info: *const c_void) {
    // SAFETY: FSEvents calls this once, when it frees the stream.
    drop(unsafe { Box::from_raw(info.cast_mut().cast::<Notice>()) });
}

impl Stream {
    /// None if macOS refuses. The periodic folder check still works then.
    pub fn new(path: &str, notice: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::with_latency(path, Duration::from_secs(1), notice)
    }

    pub fn with_latency(
        path: &str,
        latency: Duration,
        notice: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let paths = CFArray::from_CFTypes(&[CFString::new(path)]);
        let info: *mut Notice = Box::into_raw(Box::new(Box::new(notice)));
        let context = Context {
            version: 0,
            info: info.cast(),
            retain: None,
            release: Some(release),
            describe: None,
        };
        // SAFETY: the arguments outlive the call, which copies the context and
        // retains the paths. `Stream` owns the stream and its queue.
        unsafe {
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                changed,
                &context,
                paths.as_CFTypeRef(),
                SINCE_NOW,
                latency.as_secs_f64(),
                WATCH_ROOT,
            );
            if stream.is_null() {
                drop(Box::from_raw(info));
                return None;
            }
            let queue =
                dispatch_queue_create(c"org.helix.service.folders".as_ptr(), std::ptr::null());
            FSEventStreamSetDispatchQueue(stream, queue);
            let stream = Self { stream, queue };
            (FSEventStreamStart(stream.stream) != 0).then_some(stream)
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: created in `new` and released only here.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_release(self.queue);
        }
    }
}
