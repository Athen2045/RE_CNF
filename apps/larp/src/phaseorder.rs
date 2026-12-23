//! The order recording threads take the title's render phases in
//! (`LARP_PHASE_ORDER`, on; 0 leaves the title's own order).
//!
//! The title queues the phases it records in parallel in the order they are
//! submitted, and each recording thread (`crate::subrender`) takes the next
//! one. A long phase near the end of the queue is then recorded alone while
//! the other threads wait for the frame. Here a thread about to take a phase
//! takes the one that lasted longest in the frames before, if it is long and
//! nothing it waits for is missing. Only what is recorded when changes: the
//! order of the submissions is kept by the title in another array.
//!
//! Two threads always go on in the title's order, so whatever a phase waits
//! for that is not written in it is still reached. The queue holds a zero
//! where one batch ends: nothing is taken from behind it.
//!
//! The idea and the places are from larp-more-better 0.8.1
//! (`apps/larp/src/subrender.rs`, GPL-3.0-or-later), of which this is the
//! part that picks a phase as a thread takes one; written anew and without
//! its first sorting of a batch, its splitting of phases and its priorities.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering::Acquire, Ordering::Relaxed};
use std::time::Instant;

use larp_game::subrender::PhaseQueue;

/// A phase shorter than this is left where it is.
const LONG_US: u32 = 1_200;
/// Threads that keep to the title's order.
const IN_ORDER: u32 = 2;
/// Places of the queue, a ring.
const RING: usize = 128;

struct Live {
    queue: PhaseQueue,
    base: usize,
    /// Threads that may have a phase taken out of turn at one time.
    most: u32,
}

static LIVE: OnceLock<Live> = OnceLock::new();
/// Threads with a phase taken out of turn.
static OUT_OF_TURN: AtomicU32 = AtomicU32::new(0);
/// By phase (`slot`): how long recording it took lately, in microseconds.
static LASTED: [AtomicU32; 512] = [const { AtomicU32::new(0) }; 512];

thread_local! {
    static MINE: Cell<bool> = const { Cell::new(false) };
}

/// The place in [`LASTED`] of the phase at `phase`: by its routine and its number.
///
/// # Safety
/// `phase` is a live phase of the title.
unsafe fn slot(phase: usize) -> usize {
    // SAFETY: the caller's phase, longer than this.
    let (routine, number) = unsafe {
        (
            ((phase + 8) as *const usize).read(),
            ((phase + 0x1C) as *const u32).read(),
        )
    };
    let mixed =
        (routine >> 4).wrapping_mul(0x9E37_79B9) ^ (number as usize).wrapping_mul(0x85EB_CA6B);
    (mixed >> 7) % LASTED.len()
}

/// Which of the queued tasks to take: `tasks` gives, first to last, whether
/// one can run now and how long it takes. 0 is the first, the title's choice.
fn pick(mut tasks: impl Iterator<Item = (bool, u32)>) -> usize {
    let Some((_, first)) = tasks.next() else {
        return 0;
    };
    let mut best = (0, first.max(LONG_US - 1));
    for (i, (ready, lasts)) in tasks.enumerate() {
        if ready && lasts > best.1 {
            best = (i + 1, lasts);
        }
    }
    best.0
}

/// In place of a recording thread's locking of the queue, right before it
/// takes the first task.
extern "system" fn take(mutex: usize) -> usize {
    let Some(live) = LIVE.get() else { return 0 };
    let q = &live.queue;
    // SAFETY: the function the title's call named, with its argument.
    let locked = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(live.base + q.lock)(mutex)
    };
    if OUT_OF_TURN.load(Relaxed) >= live.most {
        return locked;
    }
    // SAFETY: the queue of this exact image, whose lock this thread holds; a
    // task is a live record that starts with its phase, a phase with the
    // counter it waits for (or 0).
    unsafe {
        let word = |at: usize| ((live.base + at) as *const u32).read_volatile() as usize;
        let (read, count) = (word(q.read), word(q.count));
        if !(2..RING).contains(&count) {
            return locked;
        }
        let place = |i: usize| ((live.base + q.ring) as *mut usize).add((read + 1 + i) % RING);
        let task = |i: usize| {
            let phase = (place(i).read() as *const usize).read();
            if phase == 0 {
                return (true, 0);
            }
            let waits = (phase as *const usize).read() as *const AtomicI32;
            (
                waits.is_null() || (*waits).load(Acquire) < 0,
                LASTED[slot(phase)].load(Relaxed),
            )
        };
        let chosen = pick((0..count).take_while(|&i| place(i).read() != 0).map(task));
        if chosen != 0 {
            let first = place(chosen).read();
            for i in (0..chosen).rev() {
                place(i + 1).write(place(i).read());
            }
            place(0).write(first);
            OUT_OF_TURN.fetch_add(1, Relaxed);
            MINE.set(true);
        }
    }
    locked
}

/// In place of the call that records a task.
extern "system" fn record(task: usize, context: usize, second: usize) -> u64 {
    let Some(live) = LIVE.get() else { return 0 };
    // SAFETY: a task the thread took from the queue, as the title's call has it.
    let at = unsafe {
        let phase = if task == 0 {
            0
        } else {
            (task as *const usize).read()
        };
        (phase != 0).then(|| slot(phase))
    };
    let began = Instant::now();
    // SAFETY: the function the title's call named, with its arguments.
    let result = larp_hle::runtime::recording(|| unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize) -> u64>(
            live.base + live.queue.record,
        )(task, context, second)
    });
    if let Some(at) = at {
        let took = began.elapsed().as_micros().min(50_000) as u32;
        let before = LASTED[at].load(Relaxed);
        LASTED[at].store(
            if before == 0 {
                took
            } else {
                (before * 7 + took) / 8
            },
            Relaxed,
        );
    }
    if MINE.replace(false) {
        OUT_OF_TURN.fetch_sub(1, Relaxed);
    }
    result
}

/// Places both, for `threads` recording threads. Call before the title runs.
pub fn install(queue: &PhaseQueue, base: usize, threads: usize) {
    if std::env::var("LARP_PHASE_ORDER").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("phase order: the title's own (LARP_PHASE_ORDER=0)");
        return;
    }
    let most = (threads as u32).saturating_sub(IN_ORDER);
    if LIVE
        .set(Live {
            queue: *queue,
            base,
            most,
        })
        .is_err()
    {
        return;
    }
    // The recording first: alone it only measures.
    for (what, site, hook) in [
        (
            "recording",
            &queue.record_call,
            record as *const () as usize,
        ),
        ("taking", &queue.lock_call, take as *const () as usize),
    ] {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, no title code runs yet, and the call's bytes are compared.
        if let Err(e) = unsafe { larp_loader::call_site(base + site.rva, &site.bytes, hook) } {
            tracing::warn!(
                "phase order: the {what} of a phase at title+{:#x} not replaced: {e}; the title's own order",
                site.rva
            );
            return;
        }
    }
    tracing::info!(
        "phase order: longest first on up to {most} of {threads} recording threads (LARP_PHASE_ORDER=0 for the title's own)"
    );
}

#[cfg(test)]
mod tests {
    use super::pick;

    #[test]
    fn the_longest_phase_that_can_run_is_taken() {
        assert_eq!(
            pick([(true, 100), (true, 4000), (false, 9000), (true, 5000)].into_iter()),
            3
        );
        // The first one is as good, or nothing is long.
        assert_eq!(pick([(true, 5000), (true, 5000)].into_iter()), 0);
        assert_eq!(pick([(true, 100), (true, 900)].into_iter()), 0);
        assert_eq!(pick(std::iter::empty()), 0);
    }
}
