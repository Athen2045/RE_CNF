//! A holder for data one thread uses at a time by contract (a command list
//! being recorded, [`SingleOwner`]), and counters each thread keeps for itself
//! ([`add`]).
//!
//! Neither runs a locked instruction. On x86 one waits until the processor's
//! write-combining buffers are empty, and a recording thread has just filled
//! them: the driver writes its commands, and the layer its constants and
//! descriptors, into write-combined memory. An uncontended `Mutex` and two
//! shared counters there were about 40% of a simple draw's cycles (found while porting the layer
//! to C++, `Xpc`, 2026-12-22). The rule: no lock, shared counter or
//! reference count between a write to write-combined memory and the next draw,
//! unless two threads really meet there.

use std::cell::Cell;
#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
use std::cell::UnsafeCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// A value its users never reach for from two threads at once. [`SingleOwner::lock`]
/// marks the use with plain stores. It is no lock: a second thread that comes
/// in while the mark is set waits for it and is said once in the log, but two
/// that come in at the same moment both pass, hence [`SingleOwner::new`]'s
/// contract. Diagnostics and debug builds hold a real lock, and say the same.
pub(crate) struct SingleOwner<T> {
    #[cfg(any(feature = "diagnostics", debug_assertions, test))]
    value: Mutex<T>,
    #[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
    used: std::sync::atomic::AtomicBool,
    #[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
    value: UnsafeCell<T>,
}

// SAFETY: one thread at a time has the value ([`SingleOwner::new`]'s contract),
// and takes it over from the last through the mark's release and acquire.
#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
unsafe impl<T: Send> Sync for SingleOwner<T> {}

/// A use met another thread's: the contract is broken.
#[cold]
#[inline(never)]
fn met() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!("single owner: a list's state is used by a second thread at the same time, which waits (said once)")
    });
}

#[cfg(any(feature = "diagnostics", debug_assertions, test))]
impl<T> SingleOwner<T> {
    /// # Safety
    /// Two threads never call [`SingleOwner::lock`] at the same time, nor one
    /// while the other holds what it gave.
    pub(crate) const unsafe fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
        }
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        match self.value.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                met();
                self.value.lock().unwrap_or_else(|e| e.into_inner())
            }
        }
    }
}

#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
impl<T> SingleOwner<T> {
    /// # Safety
    /// Two threads never call [`SingleOwner::lock`] at the same time, nor one
    /// while the other holds what it gave.
    pub(crate) const unsafe fn new(value: T) -> Self {
        Self {
            used: std::sync::atomic::AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    #[inline]
    pub(crate) fn lock(&self) -> Owned<'_, T> {
        if self.used.load(Ordering::Acquire) {
            self.wait();
        }
        self.used.store(true, Ordering::Relaxed);
        Owned {
            of: self,
            _here: std::marker::PhantomData,
        }
    }

    #[cold]
    #[inline(never)]
    fn wait(&self) {
        met();
        while self.used.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
    }
}

/// The value of a [`SingleOwner`], marked as in use while this lives.
#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
pub(crate) struct Owned<'a, T> {
    of: &'a SingleOwner<T>,
    /// Stays on the thread that took it.
    _here: std::marker::PhantomData<*const ()>,
}

#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
impl<T> std::ops::Deref for Owned<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the mark is ours, and with it the value (`new`'s contract).
        unsafe { &*self.of.value.get() }
    }
}

#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
impl<T> std::ops::DerefMut for Owned<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`.
        unsafe { &mut *self.of.value.get() }
    }
}

#[cfg(not(any(feature = "diagnostics", debug_assertions, test)))]
impl<T> Drop for Owned<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.of.used.store(false, Ordering::Release);
    }
}

/// What the recording threads count.
#[derive(Clone, Copy)]
pub(crate) enum Count {
    /// Draws the title called for.
    Draws,
    /// Compute dispatches it called for.
    Dispatches,
    /// Draws recorded on the host.
    Drawn,
}
const COUNTS: usize = 3;

/// One thread's counts, on a cache line no other thread writes.
#[repr(align(64))]
struct Block([AtomicU64; COUNTS]);

/// Every thread's block (never freed), and those of threads that ended, in
/// which the next new thread counts on.
struct Blocks {
    all: Vec<&'static Block>,
    free: Vec<&'static Block>,
}
static BLOCKS: Mutex<Blocks> = Mutex::new(Blocks {
    all: Vec::new(),
    free: Vec::new(),
});

/// Gives a thread's block back when the thread ends.
struct Leave(&'static Block);
impl Drop for Leave {
    fn drop(&mut self) {
        let _ = MINE.try_with(|m| m.set(None));
        BLOCKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .free
            .push(self.0);
    }
}

thread_local! {
    static MINE: Cell<Option<&'static Block>> = const { Cell::new(None) };
    static LEAVE: Cell<Option<Leave>> = const { Cell::new(None) };
}

#[cold]
#[inline(never)]
fn join() -> Option<&'static Block> {
    let mut blocks = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
    let block = blocks.free.pop().unwrap_or_else(|| {
        let new: &'static Block = Box::leak(Box::new(Block([const { AtomicU64::new(0) }; COUNTS])));
        blocks.all.push(new);
        new
    });
    drop(blocks);
    // (A thread past the end of its locals counts nothing more; its block
    // stays with the free ones.)
    let mut leave = Some(Leave(block));
    LEAVE.try_with(|l| l.set(leave.take())).ok()?;
    MINE.with(|m| m.set(Some(block)));
    Some(block)
}

/// Counts one `what` on this thread: a load and a store.
#[inline]
pub(crate) fn add(what: Count) {
    if let Some(block) = MINE.with(Cell::get).or_else(join) {
        let n = &block.0[what as usize];
        n.store(n.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }
}

/// Every `what` counted in this run, on all threads.
pub(crate) fn sum(what: Count) -> u64 {
    let blocks = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
    blocks
        .all
        .iter()
        .map(|b| b.0[what as usize].load(Ordering::Relaxed))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (The one test that counts: the counters are the process's.)
    #[test]
    fn counts_of_all_threads_are_summed_past_their_end() {
        let was = [Count::Draws, Count::Drawn].map(sum);
        for _ in 0..3 {
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| {
                        for i in 0..1000 {
                            add(Count::Draws);
                            if i % 2 == 0 {
                                add(Count::Drawn);
                            }
                        }
                    });
                }
            });
        }
        assert_eq!(sum(Count::Draws) - was[0], 24_000);
        assert_eq!(sum(Count::Drawn) - was[1], 12_000);
    }

    #[test]
    fn a_value_goes_from_thread_to_thread() {
        // SAFETY: each thread is joined before the next uses the value.
        let owned = unsafe { SingleOwner::new(Vec::new()) };
        for n in 0..4 {
            std::thread::scope(|s| {
                s.spawn(|| owned.lock().push(n));
            });
        }
        assert_eq!(*owned.lock(), [0, 1, 2, 3]);
    }
}
