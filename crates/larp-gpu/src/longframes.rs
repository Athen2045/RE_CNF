//! What the longest frames have that the others have not.
//!
//! In every run so far about one frame in twenty takes some 50 ms where the
//! median is under 30 (run 35 of 2026-12-23: 28 and 50), in quiet places and
//! in crowded ones, and the frame line's averages cannot say why. At each
//! present ([`Longframes::frame`]) this reads a few counters that are kept
//! anyway, and with the frame line every five seconds says what the longest
//! twentieth of the frames had against the middle half: draws, dispatches,
//! the layer's preparing of submissions, its waits for the card, the swap
//! chain's present, the recording of its phases, the driver's hold on the update
//! thread (Reflex), bytes streamed in, page faults, the process's processor
//! time, the making of streamed textures inside submissions, and how many frames lay between two long ones (an even number is something periodic).
//!
//! Always on: two system calls and some relaxed loads a frame, on the thread
//! that presents.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Microseconds in the swap chain's `Present`, ever.
pub(crate) static PRESENT_US: AtomicU64 = AtomicU64::new(0);
/// Microseconds the driver held the title's update thread (Reflex), ever.
pub(crate) static SLEPT_US: AtomicU64 = AtomicU64::new(0);
/// Microseconds submissions spent making streamed textures, or waiting for
/// one being made, ever (`crate::texevents`, `Hosted::texture`): the threads
/// that load them should have made them before.
pub(crate) static DRAIN_MADE_US: AtomicU64 = AtomicU64::new(0);
/// Bytes the title's file requests brought, ever.
static STREAMED: AtomicU64 = AtomicU64::new(0);
/// Phases being recorded; when the first of them began, in microseconds of
/// [`clock`]; the microseconds with one or more recorded; and those of all
/// phases summed.
static RECORDING: AtomicU64 = AtomicU64::new(0);
static BEGAN_US: AtomicU64 = AtomicU64::new(0);
static SPAN_US: AtomicU64 = AtomicU64::new(0);
static BUSY_US: AtomicU64 = AtomicU64::new(0);

fn clock() -> u64 {
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let first = FIRST.get_or_init(std::time::Instant::now);
    first.elapsed().as_micros() as u64
}

/// The last frame presented: its number, its length in microseconds and
/// when ([`last_frame`]).
static LAST: std::sync::Mutex<(u64, u32, Option<std::time::Instant>)> =
    std::sync::Mutex::new((0, 0, None));

/// The number of the last frame presented, its length in microseconds and
/// when it was presented (`larp-loader` `lateframes.rs`).
pub fn last_frame() -> (u64, u32, std::time::Instant) {
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    let at = last.2.unwrap_or_else(std::time::Instant::now);
    (last.0, last.1, at)
}

/// A file request of `bytes` was served (`larp-hle` `dstorage`).
pub fn streamed_in(bytes: u32) {
    STREAMED.fetch_add(u64::from(bytes), Relaxed);
}

/// Runs `record`, which records one of the title's render phases
/// (`apps/larp` `phaseorder.rs`; a few hundred a frame).
pub fn recording<T>(record: impl FnOnce() -> T) -> T {
    let began = clock();
    if RECORDING.fetch_add(1, Relaxed) == 0 {
        BEGAN_US.store(began, Relaxed);
    }
    let result = record();
    let ended = clock();
    BUSY_US.fetch_add(ended - began, Relaxed);
    // (Two threads here at once can put a phase's beginning on the wrong
    // side of a gap: some microseconds.)
    if RECORDING.fetch_sub(1, Relaxed) == 1 {
        SPAN_US.fetch_add(ended.saturating_sub(BEGAN_US.load(Relaxed)), Relaxed);
    }
    result
}

const COUNTERS: usize = 13;
/// Each counter's name, and what its difference is divided by to be said.
const NAMES: [(&str, f64); COUNTERS] = [
    ("draws", 1.0),
    ("dispatches", 1.0),
    ("ms preparing submissions", 1e3),
    ("ms waiting for the card", 1e3),
    ("ms with a phase being recorded", 1e3),
    ("ms recording summed over threads", 1e3),
    ("ms the driver held the update thread", 1e3),
    ("MB streamed in", 1e6),
    ("ms in the swap chain's present", 1e3),
    ("page faults", 1.0),
    ("ms of the process's threads in user code", 1e3),
    ("ms in the system", 1e3),
    ("ms making textures in a submission", 1e3),
];

/// One frame: its length in microseconds and the counters' differences.
type Frame = (u32, [u64; COUNTERS]);

pub(crate) struct Longframes {
    last: Option<[u64; COUNTERS]>,
    frames: Vec<Frame>,
}

impl Longframes {
    pub(crate) const fn new() -> Self {
        Longframes {
            last: None,
            frames: Vec::new(),
        }
    }

    /// A frame of `us` microseconds was presented. `submissions` are the
    /// frame line's own counters, which it sets to 0 when it is said:
    /// preparing, waiting ([`Longframes::taken`]).
    pub(crate) fn frame(&mut self, us: u32, submissions: [u64; 2]) {
        {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            *last = (last.0 + 1, us, Some(std::time::Instant::now()));
        }
        let (user, kernel, faults) = crate::bigframe::process_now();
        let [preparing, waiting] = submissions;
        let now = [
            crate::draw::drawn(),
            crate::draw::dispatched(),
            preparing,
            waiting,
            SPAN_US.load(Relaxed),
            BUSY_US.load(Relaxed),
            SLEPT_US.load(Relaxed),
            STREAMED.load(Relaxed),
            PRESENT_US.load(Relaxed),
            faults,
            user,
            kernel,
            DRAIN_MADE_US.load(Relaxed),
        ];
        if let Some(last) = self.last.replace(now) {
            let since = std::array::from_fn(|i| now[i].saturating_sub(last[i]));
            crate::copyhelper::presented(us, &since);
            crate::reflex::pace::presented(us, &since);
            self.frames.push((us, since));
        }
    }

    /// The frame line took its counters: they count from 0 again.
    pub(crate) fn taken(&mut self) {
        if let Some(last) = &mut self.last {
            last[2..4].fill(0);
        }
    }

    /// The line, and a new start.
    pub(crate) fn line(&mut self) {
        if let Some(said) = compare(&self.frames) {
            tracing::info!("{said}");
        }
        self.frames.clear();
    }
}

/// The longest twentieth of `frames` against the middle half; nothing of
/// fewer than 40.
fn compare(frames: &[Frame]) -> Option<String> {
    let n = frames.len();
    if n < 40 {
        return None;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| frames[i].0);
    let (middle, long) = (&order[n / 4..n * 3 / 4], &order[n - n / 20..]);
    let mean = |of: &[usize], what: &dyn Fn(&Frame) -> f64| {
        of.iter().map(|&i| what(&frames[i])).sum::<f64>() / of.len() as f64
    };
    let ms = |f: &Frame| f64::from(f.0) / 1e3;
    let mut said = format!(
        "long frames: the {} longest of {n} took {:.1} ms, the middle half {:.1};",
        long.len(),
        mean(long, &ms),
        mean(middle, &ms),
    );
    for (i, (name, scale)) in NAMES.iter().enumerate() {
        let of = |f: &Frame| f.1[i] as f64 / scale;
        let digits = usize::from(*scale > 1.0);
        let _ = write!(
            said,
            " {name} {:.digits$} against {:.digits$},",
            mean(long, &of),
            mean(middle, &of),
        );
    }
    let mut at = long.to_vec();
    at.sort_unstable();
    let mut gaps: Vec<usize> = at.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    if let Some(gap) = gaps.get(gaps.len() / 2) {
        let _ = write!(said, " frames from one to the next: median {gap}");
    }
    Some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_long_frames_are_told_by_what_they_have() {
        // Every twentieth frame is long and has more draws.
        let frames: Vec<Frame> = (0..100)
            .map(|i| {
                let long = i % 20 == 19;
                let mut c = [0; COUNTERS];
                c[0] = if long { 9000 } else { 4000 };
                c[2] = 5000;
                (if long { 50_000 } else { 25_000 }, c)
            })
            .collect();
        let said = compare(&frames).unwrap();
        assert!(said.contains("the 5 longest of 100 took 50.0 ms, the middle half 25.0"));
        assert!(said.contains("draws 9000 against 4000,"));
        assert!(said.contains("ms preparing submissions 5.0 against 5.0,"));
        assert!(said.ends_with("median 20"));
        assert!(compare(&frames[..39]).is_none(), "too few");
    }
}
