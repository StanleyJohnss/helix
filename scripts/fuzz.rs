//! Shared by ignored test targets only. Run one target per process so a crash,
//! hang or unexpectedly large allocation can be attributed to a single seed.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    fs::File,
    os::unix::fs::FileExt,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub struct Rng(u64);

impl Rng {
    // SplitMix64, as used by the document and IPC fixtures.
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }

    /// Keep most of a valid fixture intact, including some unchanged cases.
    pub fn mutate(&mut self, source: &[u8]) -> Vec<u8> {
        let fragments: &[&[u8]] = &[
            b"\n",
            b"\r\n",
            b"\0",
            b"\xff",
            b"null",
            b"-1",
            b"[]",
            b"{}",
            "λ".as_bytes(),
        ];
        let mut bytes = source.to_vec();
        for _ in 0..self.below(5) {
            let at = self.below(bytes.len() + 1);
            let end = (at + 1 + self.below(12)).min(bytes.len());
            match self.below(5) {
                0 => bytes.truncate(at),
                1 => {
                    bytes.drain(at..end);
                }
                2 if at < end => bytes[at] ^= 1 << self.below(8),
                3 => bytes.extend_from_within(at..end),
                _ => {
                    bytes.splice(
                        at..at,
                        fragments[self.below(fragments.len())].iter().copied(),
                    );
                }
            }
        }
        bytes
    }
}

// Sum requested bytes, including transient allocations. Unlike a final RSS
// sample this also catches a large buffer that is released inside the parser.
const OFF: usize = usize::MAX;
static REQUESTED: AtomicUsize = AtomicUsize::new(OFF);
struct Meter;
#[global_allocator]
static ALLOCATOR: Meter = Meter;

fn record(bytes: usize) {
    if REQUESTED.load(Relaxed) != OFF {
        REQUESTED.fetch_add(bytes, Relaxed);
    }
}

// SAFETY: each operation delegates to System with the original pointer and layout.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: the caller supplied a valid nonzero layout, passed through unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: the same valid nonzero layout is forwarded to the zeroing allocator.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(size);
        // SAFETY: ptr came from System with this layout. The caller supplied the new nonzero size.
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr and its original layout are returned once to the same allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

pub fn run(mut exercise: impl FnMut(u64, &mut Rng)) {
    let number = |name, default| {
        env::var(name).map_or(default, |v| v.parse::<u64>().expect("integer fuzz setting"))
    };
    let start = number("HELIX_FUZZ_START", 0);
    let count = number("HELIX_FUZZ_SEEDS", 2_000);
    assert!(count > 0, "HELIX_FUZZ_SEEDS must be positive");
    let last = start.checked_add(count - 1).expect("seed range overflow");
    let file = env::var_os("HELIX_FUZZ_SEED_FILE").map(|p| File::create(p).expect("seed file"));
    let current = AtomicU64::new(start);
    let began = Instant::now();
    let mut largest = (0, start);
    thread::scope(|scope| {
        let (done, stop) = mpsc::channel::<()>();
        let seed = &current;
        scope.spawn(move || {
            let mut previous = None;
            while stop.recv_timeout(Duration::from_secs(15)) == Err(mpsc::RecvTimeoutError::Timeout)
            {
                let now = seed.load(Relaxed);
                if previous == Some(now) {
                    eprintln!("hung case: HELIX_FUZZ_START={now} HELIX_FUZZ_SEEDS=1");
                    std::process::exit(3);
                }
                previous = Some(now);
            }
        });
        for seed in start..=last {
            current.store(seed, Relaxed);
            if let Some(file) = &file {
                file.write_all_at(format!("{seed:<20}\n").as_bytes(), 0)
                    .expect("seed file");
            }
            REQUESTED.store(0, Relaxed);
            exercise(seed, &mut Rng(seed));
            let bytes = REQUESTED.swap(OFF, Relaxed);
            assert!(bytes < 256 << 20, "seed {seed} requested {bytes} bytes");
            largest = largest.max((bytes, seed));
        }
        drop(done);
    });
    eprintln!(
        "{count} seeds from {start} in {:.2?}, largest allocation total {} KiB (seed {})",
        began.elapsed(),
        largest.0 >> 10,
        largest.1
    );
}
