//! The thread that records and sends the copy queue's lists
//! (`crate::host::Host::copy_send`).
//!
//! The fed graphics heap (`crate::heapfeed`) goes up as thousands of small
//! copies a frame: in fast driving ~10,000 in ~11 sends, whose
//! `CopyBufferRegion` calls took 3.7-4.4 ms a frame of the submitting thread
//! (runs 49 and 50). Nothing the submitting thread does next needs them made,
//! only their place in the order of the copy queue. So everything that goes to
//! the copy queue goes through here, in the order it was given: the copies,
//! the signals of the queue's fence behind them (`Host::behind_copies`) and
//! the queue's waits for tile mappings (`Host::copies_behind_tiles`). It is
//! given under the submission lock, which makes that order the submissions'.
//!
//! The host queues are told to wait for a value of the copy fence as soon as
//! its signal is given here, which may be before the signal is on the copy
//! queue: a D3D12 queue may wait for a value not signalled yet, and runs
//! nothing sent to it after the wait until it is. For the card this is a copy
//! queue that runs later, which it always could. A submission is counted
//! finished only behind that wait, so what is kept until then (the upload
//! memory, the lists and their allocators, retired buffers) is kept until the
//! copies have been made and run. A [`Job`] holds the buffers it names
//! besides.
//!
//! The thread takes no lock a submission holds while it waits for the card.
//! If it fails, the run ends (`crate::host::fail`), as when the copies fail
//! on the submitting thread: the queues would wait for it for ever.
//!
//! `LARP_COPY_HELPER=0` (or `off`) makes the calls on the submitting thread,
//! as before. `LARP_COPY_HELPER=alternate` is a test: the two take turns of
//! 10 s in one run (off, on, on, off, and again), so that both see the same
//! streets, and each turn's frames go to the log when it ends ([`presented`]).

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::host::CopyUp;

/// What the copy queue is given, in order.
pub(crate) enum Job {
    /// The copies of one send, ahead of submission `number`.
    Copies { number: u64, copies: Vec<CopyUp> },
    /// The copy fence signalled at this value behind all given before.
    Signal(u64),
    /// Nothing given after runs before the tile mappings' fence is here.
    BehindTiles(u64),
    /// Answered once every call given before is made ([`drain`]).
    Drained(SyncSender<()>),
}

/// A job and when it was given.
struct Given(Job, Instant);
// SAFETY: a job holds numbers and D3D12 buffers, which are free-threaded;
// their references are counted with interlocked operations.
unsafe impl Send for Given {}

/// Whether the copy queue's calls are made by the thread
/// (`LARP_COPY_HELPER`, on unless `0` or `off`). Called under the submission
/// lock, before each call: with the turns it changes over here, what the
/// thread was given made first, so the order of the copy queue stays.
pub(crate) fn on() -> bool {
    match mode() {
        Mode::Off => false,
        Mode::On => true,
        Mode::Turns(began) => {
            let turn = began.elapsed().as_millis() as u64 / TURN_MS;
            let before = TURN.swap(turn, Relaxed);
            if helps(before) && !helps(turn) {
                drain();
            }
            helps(turn)
        }
    }
}

enum Mode {
    Off,
    On,
    /// In turns, since then.
    Turns(Instant),
}

fn mode() -> &'static Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    MODE.get_or_init(|| {
        let value = std::env::var("LARP_COPY_HELPER").ok();
        let mode = match value.as_deref() {
            Some(v) if v.trim().eq_ignore_ascii_case("alternate") => Mode::Turns(Instant::now()),
            v if crate::host::switch_on(v) => Mode::On,
            _ => Mode::Off,
        };
        tracing::info!(
            mode = match mode {
                Mode::Off => "off",
                Mode::On => "on",
                Mode::Turns(_) => "off and on in turns of 10 s (a test)",
            },
            "copy queue: its lists made and sent by a thread of their own (LARP_COPY_HELPER)"
        );
        mode
    })
}

/// How long a turn is. (Short in tests: the changeover is what they test.)
const TURN_MS: u64 = if cfg!(test) { 5 } else { 10_000 };

/// The turn now.
static TURN: AtomicU64 = AtomicU64::new(0);

/// Whether the thread makes the calls in turn `turn`: off, on, on, off, so
/// that what changes steadily over a run weighs on both alike.
fn helps(turn: u64) -> bool {
    matches!(turn % 4, 1 | 2)
}

/// Waits until the thread has made every call it was given.
fn drain() {
    let (done, wait) = sync_channel(1);
    give(Job::Drained(done));
    if wait.recv().is_err() {
        crate::host::fail(format_args!("the copy queue's thread has ended"));
    }
}

/// The turn the frames kept are of, and what the log says of each.
static FRAMES: Mutex<(u64, String)> = Mutex::new((0, String::new()));

/// With the turns: a frame of `us` microseconds was presented, `counters` the
/// differences of `crate::longframes`' counters over it. The frames of a turn
/// go to the log at its end: ms, draws, dispatches, ms preparing submissions,
/// ms the driver held the update thread, KB streamed in.
pub(crate) fn presented(us: u32, counters: &[u64]) {
    if !matches!(mode(), Mode::Turns(_)) {
        return;
    }
    let turn = TURN.load(Relaxed);
    let mut frames = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    if frames.0 != turn {
        let (ended, said) = std::mem::replace(&mut *frames, (turn, String::new()));
        tracing::info!(
            "copy helper test: turn {ended} helper {}:{said}",
            helps(ended)
        );
    }
    let &[draws, dispatches, preparing, _, _, _, held, streamed, ..] = counters else {
        return;
    };
    let _ = write!(
        frames.1,
        " {:.1}/{draws}/{dispatches}/{:.1}/{:.1}/{}",
        f64::from(us) / 1e3,
        preparing as f64 / 1e3,
        held as f64 / 1e3,
        streamed / 1000,
    );
}

/// Since the last report: sends made, microseconds they took, the longest;
/// the longest from a send given to its list on the queue.
static TIMES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Gives the thread `job`, started on first use. Called under the submission
/// lock.
pub(crate) fn give(job: Job) {
    static THREAD: OnceLock<Sender<Given>> = OnceLock::new();
    let thread = THREAD.get_or_init(|| {
        let (sender, jobs) = channel();
        if let Err(e) = std::thread::Builder::new()
            .name("larp-copies".into())
            .spawn(move || run(&jobs))
        {
            crate::host::fail(format_args!("no thread for the copy queue: {e}"));
        }
        sender
    });
    if thread.send(Given(job, Instant::now())).is_err() {
        crate::host::fail(format_args!("the copy queue's thread has ended"));
    }
}

fn run(jobs: &Receiver<Given>) {
    crate::host::frame_thread();
    crate::submitzones::apart();
    // The card's next work waits for what this thread does, a few tenths of a
    // millisecond at a time.
    // SAFETY: a plain call on our own thread.
    unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    loop {
        let Ok(Given(job, given)) = ({
            let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
            jobs.recv()
        }) else {
            return;
        };
        // (A panic that only ended this thread would leave the host queues
        // waiting.)
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
            Job::Copies { number, copies } => {
                let began = Instant::now();
                host.copies_now(number, &copies);
                let us = began.elapsed().as_micros() as u64;
                TIMES[0].fetch_add(1, Relaxed);
                TIMES[1].fetch_add(us, Relaxed);
                TIMES[2].fetch_max(us, Relaxed);
                TIMES[3].fetch_max(given.elapsed().as_micros() as u64, Relaxed);
            }
            Job::Signal(value) => host.copies_signal_now(value),
            Job::BehindTiles(value) => host.copies_wait_now(value),
            // (Whoever waits is there until it is answered.)
            Job::Drained(done) => drop(done.send(())),
        }));
        if done.is_err() {
            crate::host::fail(format_args!("the copy queue's thread panicked"));
        }
    }
}

/// Behind the copy queue's line of the report: the thread's time a frame.
/// Empty if it made nothing.
pub(crate) fn said(frames: f64) -> String {
    let [sends, us, longest, behind] = TIMES.each_ref().map(|t| t.swap(0, Relaxed) as f64);
    if sends == 0.0 {
        return String::new();
    }
    format!(
        "; made by their own thread in {:.2} ms (longest send {:.2} ms, longest from given to sent {:.2} ms)",
        us / 1e3 / frames,
        longest / 1e3,
        behind / 1e3
    )
}

#[cfg(test)]
mod tests {
    use super::helps;

    /// Off and on have as many turns, and the same middle in time.
    #[test]
    fn turns_are_even_and_centred() {
        let turns = |on: bool| (0..4).filter(|&t| helps(t) == on).collect::<Vec<u64>>();
        assert_eq!((turns(false), turns(true)), (vec![0, 3], vec![1, 2]));
        assert!(helps(5) && !helps(8));
    }
}
