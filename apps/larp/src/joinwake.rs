//! Job threads woken for work the title's main thread is about to wait for
//! (`LARP_JOIN_WAKE`, on; 0 leaves the title's own waking).
//!
//! The title wakes a job thread when it queues a job, once per thread: a
//! thread it counts as woken takes no further wake until it has run. When
//! the main thread then waits for a graph of jobs, jobs can stand in a pool
//! with threads of it still asleep. Here, as the main thread starts such a
//! wait, the title's own routine wakes as many sleeping threads of the two
//! pools as there are jobs queued (and, if the first pool is full, of the
//! pool it passes work on to). A thread woken for nothing goes back to
//! sleep. No other thread's waits are touched.
//!
//! From larp-more-better 0.8.1 (`crates/larp-hle/src/joinwake.rs`,
//! GPL-3.0-or-later), its "queued" mode without the statistics, the
//! priority it gives the main thread, or the fixed copies of the title's
//! code: the build's table has a hash of each function relied on.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use larp_game::hooks::JoinWake;
use larp_loader::callhook::{self, Regs};

struct Live {
    title: &'static JoinWake,
    base: usize,
}

static LIVE: OnceLock<Live> = OnceLock::new();
/// Whether the title's main thread is known: the one that waits for the
/// world's graph.
static KNOWN: AtomicBool = AtomicBool::new(false);

thread_local! {
    static MAIN: Cell<bool> = const { Cell::new(false) };
}

/// A pool (0x40 bytes): its threads (0x40 each, the woken flag at +0x10),
/// its queues (one per priority, 0x6008 each, starting with the counts of
/// jobs put in and taken out), its number, threads, highest priority, and
/// at +0x28 the pool that gets what this one has no thread for.
const POOL: usize = 0x40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pool {
    threads: u32,
    awake: u32,
    queued: u32,
}

/// How many threads the title's routine is to have awake in a pool, and the
/// jobs left for the pool behind it. None to wake: `None`.
fn ask(p: Pool, more: u32) -> (Option<u32>, u32) {
    let wanted = p.awake + p.queued + more;
    let ask = wanted.min(p.threads);
    ((ask > p.awake).then_some(ask), wanted - ask)
}

impl Live {
    fn pool_at(&self, i: usize) -> usize {
        self.base + self.title.pools + i * POOL
    }

    /// Pool `i` as it is now; `None` before the title has made it.
    fn pool(&self, i: usize) -> Option<Pool> {
        let at = self.pool_at(i);
        // SAFETY: the pools are data of this exact image; their arrays are
        // made once, before the pool's number and counts are set, and stay.
        unsafe {
            let long = |o: usize| ((at + o) as *const usize).read_volatile();
            let word = |a: usize| (*(a as *const AtomicU32)).load(Relaxed);
            let (threads_at, queues_at) = (long(0), long(8));
            let (number, threads, highest) = (word(at + 0x10), word(at + 0x14), word(at + 0x18));
            if threads_at == 0
                || queues_at == 0
                || number as usize != i
                || !(1..=64).contains(&threads)
                || highest >= 16
            {
                return None;
            }
            let awake = (0..threads as usize)
                .map(|k| word(threads_at + k * 0x40 + 0x10).min(1))
                .sum();
            let queued = (0..=highest as usize)
                .map(|k| {
                    word(queues_at + k * 0x6008).wrapping_sub(word(queues_at + k * 0x6008 + 4))
                })
                // The two are read one after the other: a job taken in
                // between makes it negative.
                .filter(|&n| n <= 2048)
                .sum();
            Some(Pool {
                threads,
                awake,
                queued,
            })
        }
    }

    fn wake(&self) {
        let wake = |i: usize, ask: u32| {
            // SAFETY: the title's routine (its hash compared), on a pool of
            // its own that exists; it takes any number.
            unsafe {
                std::mem::transmute::<usize, extern "system" fn(usize, u32)>(
                    self.base + self.title.wake,
                )(self.pool_at(i), ask);
            }
        };
        let mut behind = (usize::MAX, 0);
        if let Some(first) = self.pool(0) {
            let (threads, left) = ask(first, 0);
            if let Some(threads) = threads {
                wake(0, threads);
            }
            if left > 0 {
                // SAFETY: as in `pool`.
                let next = unsafe { ((self.pool_at(0) + 0x28) as *const usize).read_volatile() };
                if let Some(i) = (1..4).find(|&i| self.pool_at(i) == next) {
                    behind = (i, left);
                }
            }
        }
        for i in 1..4 {
            let more = if behind.0 == i { behind.1 } else { 0 };
            if (i == 1 || more > 0)
                && let Some(pool) = self.pool(i)
                && let (Some(threads), _) = ask(pool, more)
            {
                wake(i, threads);
            }
        }
    }
}

/// Before the title's wait for a graph (rcx).
unsafe extern "C" fn waits(regs: *mut Regs) {
    let Some(live) = LIVE.get() else { return };
    // SAFETY: the hook's saved registers.
    let (graph, from) = unsafe { ((*regs).rcx as usize, (*regs).ret as usize) };
    if !MAIN.get() {
        if from != live.base + live.title.world_wait_returns || KNOWN.swap(true, Relaxed) {
            return;
        }
        MAIN.set(true);
    }
    // SAFETY: a graph of the title: the jobs not done, and its nodes.
    let (left, nodes) = unsafe {
        let word = |o: usize| ((graph + o) as *const u32).read_volatile();
        if graph == 0 {
            (0, 0)
        } else {
            (word(0x48), word(0xB0))
        }
    };
    if left != 0 && nodes != 0 {
        live.wake();
    }
}

/// Places it. Call before the title runs, and before any other hook in the
/// functions it relies on.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(title) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.join_wake.as_ref()) else {
        return;
    };
    if std::env::var("LARP_JOIN_WAKE").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("join wake: off (LARP_JOIN_WAKE=0)");
        return;
    }
    for &(what, rva, len, hash) in title.relied_on {
        // SAFETY: code of this exact image, mapped at `base`.
        let code = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        if blake3::hash(code).to_hex()[..16] != *hash {
            tracing::warn!("join wake: {what} at title+{rva:#x} is not the build's; not placed");
            return;
        }
    }
    if LIVE.set(Live { title, base }).is_err() {
        return;
    }
    // SAFETY: as above; no title code runs yet, and the bytes are compared.
    match unsafe { callhook::hook_entry(base + title.wait, title.wait_starts, waits) } {
        Ok(()) => tracing::info!(
            "join wake: sleeping job threads are woken for queued jobs as the main thread waits (LARP_JOIN_WAKE=0 for the title's own)"
        ),
        Err(e) => tracing::warn!("join wake: the title's wait not hooked: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_threads_as_jobs_and_the_rest_to_the_next_pool() {
        let p = |awake, queued| Pool {
            threads: 8,
            awake,
            queued,
        };
        assert_eq!(ask(p(2, 3), 0), (Some(5), 0));
        assert_eq!(ask(p(2, 0), 0), (None, 0));
        assert_eq!(ask(p(6, 5), 0), (Some(8), 3));
        assert_eq!(ask(p(8, 5), 0), (None, 5));
        assert_eq!(ask(p(1, 0), 3), (Some(4), 0));
    }
}
