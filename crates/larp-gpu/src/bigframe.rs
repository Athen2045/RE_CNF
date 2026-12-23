//! Frames with far more draws than the rest, and what they draw.
//!
//! The title's freezes in play (about 2.5 s, runs 6 and 7 of 2026-12-08,
//! build b99f876b) are single frames: its render thread (title thread
//! procedure +0x23cefb0, in `apps/larp` `subrender::run_phases`) keeps
//! recording through the layer's per-draw path while the main thread waits
//! for it, and the windows with a freeze hold some 150 to 250 thousand more
//! draws than the others. This says which of the title's passes those are.
//!
//! `LARP_BIG_FRAME_DRAWS=<n>` (off by default, 0: off) counts, between two
//! of the title's frame starts ([`crate::frame`], the origin event's
//! token), the draws and dispatches recorded ([`crate::list`]) by the
//! pipeline last bound on the recording thread ([`crate::draw`]'s `bind`)
//! and by the targets bound for those draws. A frame with `n` draws or more,
//! or one that took 1 s or more, is said at INFO: its draws, dispatches and
//! length, then its heaviest pipelines (by their programs, as
//! [`crate::cardzones`] names them, so `LARP_SHADER_NAMES` applies) and its
//! heaviest targets (size and count). At most [`MOST_SAID`] frames a run.
//!
//! The title's render thread may still record one frame while the next
//! begins, so a frame's counts can hold some of its neighbour's. A frame of
//! a few seconds stands out all the same.
//!
//! Beside it, a second line: each recording thread's draws and dispatches
//! and its processor time in that frame (user and kernel, `GetThreadTimes`,
//! so to the scheduler's tick), the whole process's processor time and page
//! faults (`GetProcessMemoryInfo`, soft and hard together), and the same on
//! average over the ordinary frames since the last frame said. A frame of
//! ordinary draws that took 2.4 s (run 8, 2026-12-09) tells by these which
//! it was: the thread at work in user time (slow work), in kernel time
//! (page faults, the system), or with little time at all (not run: other
//! threads had the cores, or it waited).
//!
//! The cost when off is one relaxed load per draw, dispatch and bind. When
//! on: a thread-local store per bind, two relaxed adds into a fixed table
//! per draw, and a lock only the first time a pipeline or a set of targets
//! is seen (to keep its name).

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Frames said at most a run.
const MOST_SAID: u32 = 200;
/// A frame this long is said whatever its draws.
const LONG: Duration = Duration::from_secs(1);
/// Slots of each table: pipelines and target sets seen between two clears.
const SLOTS: usize = 4096;
/// Lines of each kind in a frame's report.
const HEAVIEST: usize = 10;

/// Whether counting is on (`LARP_BIG_FRAME_DRAWS` above 0).
static ON: AtomicBool = AtomicBool::new(false);
/// What draws make a frame big.
static AT_LEAST: AtomicU64 = AtomicU64::new(0);

/// Reads `LARP_BIG_FRAME_DRAWS`, once. Called at the first frame start.
fn start() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let n = draws_from(std::env::var("LARP_BIG_FRAME_DRAWS").ok().as_deref());
        if n > 0 {
            AT_LEAST.store(n, Relaxed);
            ON.store(true, Relaxed);
            tracing::info!(
                "big frames: frames of {n} draws or more, or of 1 s or more, are said with what they \
                 draw (LARP_BIG_FRAME_DRAWS)"
            );
        }
    });
}

fn draws_from(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// Whether counting is on: for the callers' fast paths.
#[inline]
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// One kind of key counted: a fixed table of keys and counts, and the
/// names of the keys seen.
struct Table {
    keys: [AtomicU64; SLOTS],
    counts: [AtomicU32; SLOTS],
    taken: AtomicU32,
    /// Counts that found the table full.
    lost: AtomicU64,
    names: Mutex<BTreeMap<u64, Cow<'static, str>>>,
}

impl Table {
    const fn new() -> Table {
        Table {
            keys: [const { AtomicU64::new(0) }; SLOTS],
            counts: [const { AtomicU32::new(0) }; SLOTS],
            taken: AtomicU32::new(0),
            lost: AtomicU64::new(0),
            names: Mutex::new(BTreeMap::new()),
        }
    }

    /// The slot of `key` (never 0), taken if new; `None` when full.
    fn slot(&self, key: u64, name: impl FnOnce() -> Cow<'static, str>) -> Option<usize> {
        let mut i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize % SLOTS;
        for _ in 0..SLOTS / 4 {
            match self.keys[i].compare_exchange(0, key, Relaxed, Relaxed) {
                Ok(_) => {
                    self.taken.fetch_add(1, Relaxed);
                    let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
                    names.entry(key).or_insert_with(name);
                    return Some(i);
                }
                Err(k) if k == key => return Some(i),
                Err(_) => i = (i + 1) % SLOTS,
            }
        }
        None
    }

    fn add(&self, key: u64, name: impl FnOnce() -> Cow<'static, str>) {
        match self.slot(key, name) {
            Some(i) => {
                self.counts[i].fetch_add(1, Relaxed);
            }
            None => {
                self.lost.fetch_add(1, Relaxed);
            }
        }
    }

    /// The heaviest keys since the last call, as (count, name), and the
    /// counts lost; the counts start again from zero.
    fn take(&self) -> (Vec<(u32, String)>, u64) {
        let mut all: Vec<(u32, u64)> = (0..SLOTS)
            .filter_map(|i| {
                let n = self.counts[i].swap(0, Relaxed);
                (n > 0).then(|| (n, self.keys[i].load(Relaxed)))
            })
            .collect();
        all.sort_unstable_by_key(|&(n, _)| std::cmp::Reverse(n));
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        let heaviest = all
            .into_iter()
            .take(HEAVIEST)
            .map(|(n, key)| {
                (
                    n,
                    names
                        .get(&key)
                        .map_or_else(|| format!("{key:#x}"), |s| s.to_string()),
                )
            })
            .collect();
        (heaviest, self.lost.swap(0, Relaxed))
    }

    /// Forgets every key when the table is three quarters taken (keys of
    /// pipelines and targets let go pile up over a run). Only at a frame
    /// start, from the thread that begins frames.
    fn tidy(&self) {
        if self.taken.load(Relaxed) as usize >= SLOTS * 3 / 4 {
            for k in &self.keys {
                k.store(0, Relaxed);
            }
            self.taken.store(0, Relaxed);
            self.names.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }
}

static PIPELINES: Table = Table::new();
static TARGETS: Table = Table::new();
static DRAWS: AtomicU64 = AtomicU64::new(0);
static DISPATCHES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The pipeline last bound on this thread, its name, and the targets
    /// it drew to: (pipeline key, targets key).
    static BOUND: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    /// This thread's place among the [`RECORDERS`] plus one (0: not yet
    /// noted; past [`MOST_RECORDERS`]: not kept).
    static RECORDER: Cell<usize> = const { Cell::new(0) };
}

/// Recording threads kept at most (the title's render thread and its
/// recording threads, eight with `LARP_SUBRENDER_WORKERS`).
const MOST_RECORDERS: usize = 32;
/// Draws and dispatches by recording thread since the last frame start.
static RECORDED: [AtomicU64; MOST_RECORDERS] = [const { AtomicU64::new(0) }; MOST_RECORDERS];

/// A thread that bound a pipeline: its id, a handle to read its processor
/// time, and that time at the last frame start (user, kernel; us).
struct Recorder {
    id: u32,
    handle: usize,
    at: (u64, u64),
}

static RECORDERS: Mutex<Vec<Recorder>> = Mutex::new(Vec::new());

/// Notes this thread among the [`RECORDERS`], once.
fn note_recorder() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    let mut all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() >= MOST_RECORDERS {
        RECORDER.with(|r| r.set(MOST_RECORDERS + 1));
        return;
    }
    // SAFETY: plain queries of this thread; the handle is kept for the run
    // (a handle of a thread that ended still reads its times).
    let (id, handle) = unsafe {
        let id = GetCurrentThreadId();
        (id, OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id))
    };
    let handle = handle as usize;
    let at = if handle != 0 {
        thread_times(handle)
    } else {
        (0, 0)
    };
    all.push(Recorder { id, handle, at });
    RECORDER.with(|r| r.set(all.len()));
}

fn micros(t: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) / 10
}

/// A thread's processor time so far (user, kernel), in microseconds.
fn thread_times(handle: usize) -> (u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetThreadTimes;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: a thread handle we opened and keep; four valid out pointers.
    let ok = unsafe {
        GetThreadTimes(
            handle as _,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        (0, 0)
    } else {
        (micros(user), micros(kernel))
    }
}

/// The process's processor time so far (user, kernel; us) and its page
/// faults (soft and hard together).
pub(crate) fn process_now() -> (u64, u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process; valid out pointers and a sized structure.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        );
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
    }
    (micros(user), micros(kernel), u64::from(c.PageFaultCount))
}

/// One recording thread over one frame: id, draws and dispatches, user and
/// kernel processor time (us).
type ThreadFrame = (u32, u64, u64, u64);

/// Every recording thread's work and processor time since the last call.
fn recorders_since() -> Vec<ThreadFrame> {
    let mut all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
    all.iter_mut()
        .enumerate()
        .map(|(i, r)| {
            let now = if r.handle != 0 {
                thread_times(r.handle)
            } else {
                r.at
            };
            let (user, kernel) = (now.0.saturating_sub(r.at.0), now.1.saturating_sub(r.at.1));
            r.at = now;
            (r.id, RECORDED[i].swap(0, Relaxed), user, kernel)
        })
        .collect()
}

/// What ordinary frames (those not said) used, added up since the last
/// frame said: to set a big frame beside.
#[derive(Default)]
struct Ordinary {
    frames: u64,
    ms: f64,
    faults: u64,
    process: (u64, u64),
    /// The thread with the most draws in each frame: its processor time.
    busiest: (u64, u64),
}

/// The process at the last frame start: (user, kernel, page faults), and
/// the ordinary frames since the last said.
static PROCESS_AT: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);
static ORDINARY: Mutex<Ordinary> = Mutex::new(Ordinary {
    frames: 0,
    ms: 0.0,
    faults: 0,
    process: (0, 0),
    busiest: (0, 0),
});

/// The thread with the most draws and dispatches.
fn busiest(threads: &[ThreadFrame]) -> Option<&ThreadFrame> {
    threads.iter().max_by_key(|t| t.1)
}

/// [`crate::draw`]'s bind: what this thread's next draws or dispatches go
/// under. `pipeline` and `targets` are non-zero keys; the names are made
/// only for a key first seen.
pub(crate) fn bound(
    pipeline: u64,
    pipeline_name: impl FnOnce() -> Cow<'static, str>,
    targets: u64,
    targets_name: impl FnOnce() -> Cow<'static, str>,
) {
    PIPELINES.slot(pipeline, pipeline_name);
    if targets != 0 {
        TARGETS.slot(targets, targets_name);
    }
    BOUND.with(|b| b.set((pipeline, targets)));
    if RECORDER.with(Cell::get) == 0 {
        note_recorder();
    }
}

/// [`crate::list`]: a draw (`dispatch` false) or dispatch recorded on this
/// thread.
pub(crate) fn counted(dispatch: bool) {
    let (pipeline, targets) = BOUND.with(Cell::get);
    let at = RECORDER.with(Cell::get);
    if (1..=MOST_RECORDERS).contains(&at) {
        RECORDED[at - 1].fetch_add(1, Relaxed);
    }
    if dispatch {
        DISPATCHES.fetch_add(1, Relaxed);
    } else {
        DRAWS.fetch_add(1, Relaxed);
        if targets != 0 {
            TARGETS.add(targets, || "targets".into());
        }
    }
    if pipeline != 0 {
        PIPELINES.add(pipeline, || "pipeline".into());
    }
}

/// [`crate::frame`]: the title begins frame `frame`. Says the frame that
/// ended if it was big, and starts counting the next.
pub(crate) fn frame_begins(frame: u64) {
    start();
    if !on() {
        return;
    }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    static SAID: AtomicU32 = AtomicU32::new(0);
    let now = Instant::now();
    let took = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let took = last.map(|t| now - t);
        *last = Some(now);
        took
    };
    let draws = DRAWS.swap(0, Relaxed);
    let dispatches = DISPATCHES.swap(0, Relaxed);
    let threads = recorders_since();
    let process = {
        let now = process_now();
        let mut at = PROCESS_AT.lock().unwrap_or_else(|e| e.into_inner());
        let was = at.replace(now).unwrap_or(now);
        (
            now.0 - was.0.min(now.0),
            now.1 - was.1.min(now.1),
            now.2 - was.2.min(now.2),
        )
    };
    let big = is_big(draws, took, AT_LEAST.load(Relaxed));
    let mut ordinary = ORDINARY.lock().unwrap_or_else(|e| e.into_inner());
    if !big {
        ordinary.frames += 1;
        ordinary.ms += took.map_or(0.0, |d| d.as_secs_f64() * 1e3);
        ordinary.faults += process.2;
        ordinary.process.0 += process.0;
        ordinary.process.1 += process.1;
        if let Some(b) = busiest(&threads) {
            ordinary.busiest.0 += b.2;
            ordinary.busiest.1 += b.3;
        }
    }
    if big && SAID.load(Relaxed) < MOST_SAID {
        let ms = |us: u64| us as f64 / 1e3;
        let mut by_work: Vec<&ThreadFrame> = threads.iter().filter(|t| t.1 > 0).collect();
        by_work.sort_unstable_by_key(|t| std::cmp::Reverse(t.1));
        let recorders = by_work
            .iter()
            .take(4)
            .map(|t| {
                format!(
                    "thread {} {} recorded, {:.0}+{:.0} ms",
                    t.0,
                    t.1,
                    ms(t.2),
                    ms(t.3)
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let n = ordinary.frames.max(1) as f64;
        tracing::info!(
            "big frame: frame {} processor time (user+kernel): recording threads by work: {recorders}; \
             the whole process {:.0}+{:.0} ms over all its threads, {} page faults (soft and hard); \
             the {} ordinary frames since the last said, a frame on average: {:.1} ms long, the \
             busiest recording thread {:.1}+{:.1} ms, the process {:.1}+{:.1} ms, {:.0} page faults",
            frame.saturating_sub(1),
            ms(process.0),
            ms(process.1),
            process.2,
            ordinary.frames,
            ordinary.ms / n,
            ms(ordinary.busiest.0) / n,
            ms(ordinary.busiest.1) / n,
            ms(ordinary.process.0) / n,
            ms(ordinary.process.1) / n,
            ordinary.faults as f64 / n,
        );
        *ordinary = Ordinary::default();
    }
    drop(ordinary);
    if big && SAID.load(Relaxed) < MOST_SAID {
        let nth = SAID.fetch_add(1, Relaxed) + 1;
        let (pipelines, lost_p) = PIPELINES.take();
        let (targets, lost_t) = TARGETS.take();
        let list = |v: &[(u32, String)]| {
            v.iter()
                .map(|(n, name)| format!("{n} {name}"))
                .collect::<Vec<_>>()
                .join("; ")
        };
        tracing::info!(
            "big frame: frame {} took {:.0} ms with {draws} draws and {dispatches} dispatches \
             ({nth} of at most {MOST_SAID}); heaviest pipelines (draws and dispatches): {}{}; \
             heaviest targets (draws): {}{}",
            frame.saturating_sub(1),
            took.map_or(0.0, |d| d.as_secs_f64() * 1e3),
            list(&pipelines),
            if lost_p > 0 {
                format!(" ({lost_p} not counted: table full)")
            } else {
                String::new()
            },
            list(&targets),
            if lost_t > 0 {
                format!(" ({lost_t} not counted: table full)")
            } else {
                String::new()
            },
        );
    } else {
        PIPELINES.take();
        TARGETS.take();
    }
    PIPELINES.tidy();
    TARGETS.tidy();
}

/// Whether a frame of `draws` that took `took` is said.
fn is_big(draws: u64, took: Option<Duration>, at_least: u64) -> bool {
    (at_least > 0 && draws >= at_least) || took.is_some_and(|t| t >= LONG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_a_count_or_off() {
        assert_eq!(draws_from(None), 0);
        assert_eq!(draws_from(Some(" 20000 ")), 20000);
        assert_eq!(draws_from(Some("many")), 0);
    }

    #[test]
    fn a_frame_is_big_by_draws_or_by_length() {
        let short = Some(Duration::from_millis(40));
        assert!(is_big(30_000, short, 20_000));
        assert!(!is_big(5_000, short, 20_000));
        assert!(is_big(5_000, Some(Duration::from_millis(2400)), 20_000));
        assert!(!is_big(5_000, None, 20_000));
    }

    #[test]
    fn the_table_keeps_the_heaviest_with_their_names() {
        let t = Box::new(Table::new());
        for _ in 0..5 {
            t.add(7, || "seven".into());
        }
        t.add(9, || "nine".into());
        let (heaviest, lost) = t.take();
        assert_eq!(
            heaviest,
            vec![(5, "seven".to_owned()), (1, "nine".to_owned())]
        );
        assert_eq!(lost, 0);
        // Counts start again; names stay.
        t.add(9, || "other".into());
        assert_eq!(t.take().0, vec![(1, "nine".to_owned())]);
    }

    #[test]
    fn the_busiest_thread_has_the_most_work() {
        let threads = [(1, 10, 5, 0), (2, 300, 40, 2), (3, 0, 90, 9)];
        assert_eq!(busiest(&threads).map(|t| t.0), Some(2));
        assert!(busiest(&[]).is_none());
    }

    #[test]
    fn filetimes_are_read_in_microseconds() {
        let t = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 25_000_000,
            dwHighDateTime: 0,
        };
        assert_eq!(micros(t), 2_500_000);
    }
}
