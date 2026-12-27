//! A minimal binding to macOS file system events. It reports only that
//! something below a folder changed.
use core_foundation::{array::CFArray, base::TCFType, string::CFString};
use std::{
    ffi::{c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

type Raw = *mut c_void;

#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    describe: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
}

type Callback =
    unsafe extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

// SAFETY: the declarations match FSEvents.h. Context has C layout,
// CFIndex is pointer-sized, and Boolean and event IDs are u8 and u64.
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *mut Context,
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

// SAFETY: dispatch queues and attributes are opaque pointers. The queue
// label is a C string and dispatch_release consumes one retained object.
unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> Raw;
    fn dispatch_release(object: Raw);
}

const SINCE_NOW: u64 = u64::MAX;
/// Also report when the folder itself is moved, deleted or created again.
const WATCH_ROOT: u32 = 0x4;

pub struct Stream {
    stream: Raw,
    queue: Raw,
    started: bool,
}

// SAFETY: only Drop accesses these handles after construction. Dispatch
// streams can be invalidated from another thread and the notice is Send + Sync.
unsafe impl Send for Stream {}

// A callback or captured destructor must never unwind through CoreServices.
// Even a custom panic payload can panic when dropped.
fn callback(body: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(body)) {
        std::mem::forget(payload);
    }
}

/// # Safety
/// info must be the retained Arc<F> passed to the stream, live for this call.
unsafe extern "C" fn changed<F: Fn()>(
    _: *const c_void,
    info: *mut c_void,
    _: usize,
    _: *mut c_void,
    _: *const u32,
    _: *const u64,
) {
    // SAFETY: the stream retained this Arc<F> at creation and won't release
    // it until all callbacks finish. Only a shared borrow crosses the call.
    let notice = unsafe { &*info.cast::<F>() };
    callback(notice);
}

/// # Safety
/// info must come from Arc::into_raw for F and still have a strong owner.
unsafe extern "C" fn retain<F>(info: *const c_void) -> *const c_void {
    // SAFETY: with_latency keeps the original Arc<F> count through stream creation.
    unsafe { Arc::increment_strong_count(info.cast::<F>()) };
    info
}

/// # Safety
/// info must carry an outstanding retain for the same F.
unsafe extern "C" fn release<F>(info: *const c_void) {
    // SAFETY: release balances exactly one retain of this Arc<F> by FSEvents.
    callback(|| unsafe { Arc::decrement_strong_count(info.cast::<F>()) });
}

impl Stream {
    /// None if macOS refuses. The periodic folder check still works then.
    pub fn new<F: Fn() + Send + Sync + 'static>(path: &str, notice: F) -> Option<Self> {
        Self::with_latency(path, Duration::from_secs(1), notice)
    }

    pub fn with_latency<F: Fn() + Send + Sync + 'static>(
        path: &str,
        latency: Duration,
        notice: F,
    ) -> Option<Self> {
        let paths = CFArray::from_CFTypes(&[CFString::new(path)]);
        let info = Arc::into_raw(Arc::new(notice));
        let mut context = Context {
            version: 0,
            info: info.cast_mut().cast(),
            retain: Some(retain::<F>),
            release: Some(release::<F>),
            describe: None,
        };
        // SAFETY: CoreServices copies the version-zero context and path
        // array. All callbacks use the same concrete F. The stream acquires
        // its own reference via retain, so our into_raw count is always
        // ours to release, even if creation fails after retaining the notice.
        unsafe {
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                changed::<F>,
                &mut context,
                paths.as_CFTypeRef(),
                SINCE_NOW,
                latency.as_secs_f64(),
                WATCH_ROOT,
            );
            drop(Arc::from_raw(info));
            if stream.is_null() {
                return None;
            }
            let queue =
                dispatch_queue_create(c"org.helix.service.folders".as_ptr(), std::ptr::null());
            if queue.is_null() {
                // An unscheduled stream must not be invalidated.
                FSEventStreamRelease(stream);
                return None;
            }
            FSEventStreamSetDispatchQueue(stream, queue);
            let started = FSEventStreamStart(stream) != 0;
            started.then_some(Self {
                stream,
                queue,
                started,
            })
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: with_latency scheduled this stream on the queue. Stop is valid
        // only after a successful start. In both cases invalidate before
        // releasing our sole ownership of the stream and queue.
        unsafe {
            if self.started {
                FSEventStreamStop(self.stream);
            }
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_release(self.queue);
        }
    }
}

#[test]
fn a_callback_panic_does_not_escape_or_release_the_creators_reference() {
    fn simulate<F: Fn() + Send + Sync + 'static>(notice: F) {
        let owner = Arc::new(notice);
        let info = Arc::into_raw(owner.clone()).cast();
        // SAFETY: simulate one retain/callback/release with the same Arc<F>.
        // The event fields are unused. The original raw count is reclaimed last.
        unsafe {
            let retained = retain::<F>(info);
            changed::<F>(
                std::ptr::null(),
                retained.cast_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            );
            release::<F>(retained);
            drop(Arc::from_raw(info.cast::<F>()));
        }
        assert_eq!(Arc::strong_count(&owner), 1);
    }
    simulate(|| panic!("simulated notification failure"));
}
