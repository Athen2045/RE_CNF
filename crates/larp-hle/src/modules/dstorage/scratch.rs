//! Buffers the workers use again: a request's source, the bytes between its
//! two decoders, a stored result.
//!
//! A large allocation is given back to Windows when it is freed, so a buffer
//! made anew for each request has every page of it faulted in and cleared
//! again: 257 faults for each MB (measured). In run 36 (2026-12-23) 27 of the
//! 34 five-second stretches with a frame over 100 ms had such a burst of
//! faults, while the player drove fast.
//!
//! From larp-more-better 0.8.1 (`modules/dstorage.rs` `Scratch`,
//! GPL-3.0-or-later), written shorter.

use std::cell::RefCell;

/// A larger buffer is not kept.
const MOST: usize = 8 << 20;
/// Nor is a second one larger than this.
const SPARE_MOST: usize = 1 << 20;

thread_local! {
    /// This thread's: the largest first, two at most.
    static KEPT: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// `len` bytes that hold anything; kept for this thread's next when dropped.
pub(super) struct Scratch {
    buf: Vec<u8>,
    len: usize,
}

impl Scratch {
    pub(super) fn take(len: usize) -> Scratch {
        let mut buf = KEPT.with_borrow_mut(|kept| {
            // The smallest that is large enough, else the largest, which grows.
            let fits = kept.iter().rposition(|b| b.capacity() >= len);
            match fits {
                Some(at) => kept.remove(at),
                None if kept.is_empty() || len > MOST => Vec::new(),
                None => kept.remove(0),
            }
        });
        if buf.len() < len {
            if buf.capacity() < len {
                // Nothing of the old bytes is needed: not copied.
                buf = Vec::new();
            }
            buf.resize(len, 0);
        }
        Scratch { buf, len }
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }
}

impl std::ops::Deref for Scratch {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl std::ops::DerefMut for Scratch {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.buf[..self.len]
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let buf = std::mem::take(&mut self.buf);
        if buf.capacity() == 0 || buf.capacity() > MOST {
            return;
        }
        // (A thread that ends has none to keep it in.)
        let _ = KEPT.try_with(|kept| {
            let mut kept = kept.borrow_mut();
            kept.push(buf);
            kept.sort_unstable_by_key(|b| std::cmp::Reverse(b.capacity()));
            kept.truncate(2);
            if kept.get(1).is_some_and(|b| b.capacity() > SPARE_MOST) {
                kept.pop();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept() -> Vec<usize> {
        KEPT.with_borrow(|k| k.iter().map(Vec::capacity).collect())
    }

    #[test]
    fn a_buffer_is_used_again_and_little_is_kept() {
        // A thread of its own: nothing kept yet.
        std::thread::spawn(|| {
            let first = Scratch::take(1000);
            let at = first.as_ptr();
            assert_eq!(first.len(), 1000);
            drop(first);
            let mut again = Scratch::take(300);
            assert_eq!((again.as_ptr(), again.len()), (at, 300));
            again.truncate(10);
            assert_eq!(again.len(), 10);
            drop(again);
            assert_eq!(Scratch::take(1000).len(), 1000, "whole again");
            // One large and one small stay, and serve what fits them best.
            drop((Scratch::take(4 << 20), Scratch::take(3 << 20)));
            drop((Scratch::take(4 << 20), Scratch::take(1000)));
            assert_eq!(kept(), [4 << 20, 1000]);
            let small = Scratch::take(500);
            assert_eq!(small.buf.capacity(), 1000);
            drop(small);
            drop(Scratch::take(MOST + 1));
            assert_eq!(kept(), [4 << 20, 1000]);
        })
        .join()
        .unwrap();
    }
}
