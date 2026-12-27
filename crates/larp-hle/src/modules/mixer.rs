//! How the title's sound mixer keeps up, a part of the log's report every
//! five seconds in every build.
//!
//! The mixer is one thread of the title's. It makes sound as fast as the
//! device plays it, and one that comes late leaves the device with nothing
//! to play, which is heard as crackle or jitter; the title and Windows say
//! nothing of it. What the console's audio hardware does for the mixer runs
//! on that same thread here: the reverbs (`super::dsp`) and the Opus decoder
//! (`super::apu`).
//!
//! A reverb asks for a block of 1024 samples each 21.3 ms of sound, so its
//! commands tell the time by the mixer's clock ([`Pace`]): one that comes
//! later than the others by the device's buffer or more is a gap, and after
//! it the device's clock and the mixer's stay apart by what was not played.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The mixer's rate.
const RATE: f64 = 48_000.0;
/// Without a block for so long the mixer rests, and is not late.
const REST: f64 = 1000.0;

/// Blocks of sound against the time they came at, in milliseconds.
#[derive(Default)]
struct Pace {
    /// The first block's time, and the sound asked for since.
    began: Option<f64>,
    sound: f64,
    last: f64,
    /// Of this report: the blocks, how far behind the sound the soonest and
    /// the latest came, and the longest time between two.
    blocks: u32,
    soonest: f64,
    latest: f64,
    longest: f64,
    /// The soonest of the report before.
    before: Option<f64>,
}

/// A report of [`Pace`].
#[derive(Debug, PartialEq)]
struct Paced {
    blocks: u32,
    longest: f64,
    /// The latest block, behind the soonest.
    behind: f64,
    /// How much further behind the soonest is than in the report before.
    lost: f64,
}

impl Pace {
    /// A block of `ms` of sound is asked for at `now`.
    fn block(&mut self, now: f64, ms: f64) {
        if self.began.is_none() || now - self.last > REST {
            *self = Pace {
                began: Some(now),
                ..Pace::default()
            };
        } else {
            self.longest = self.longest.max(now - self.last);
        }
        let lag = now - self.began.unwrap_or(now) - self.sound;
        if self.blocks == 0 {
            (self.soonest, self.latest) = (lag, lag);
        }
        self.soonest = self.soonest.min(lag);
        self.latest = self.latest.max(lag);
        self.blocks += 1;
        self.sound += ms;
        self.last = now;
    }

    fn take(&mut self) -> Option<Paced> {
        let paced = (self.blocks > 0).then(|| Paced {
            blocks: self.blocks,
            longest: self.longest,
            behind: self.latest - self.soonest,
            lost: self.before.map_or(0.0, |b| self.soonest - b),
        });
        if paced.is_some() {
            self.before = Some(self.soonest);
        }
        (self.blocks, self.longest) = (0, 0.0);
        paced
    }
}

static PACE: Mutex<Option<(Instant, Pace)>> = Mutex::new(None);
/// The stream whose blocks tell the time (its address; 0: none yet).
static CLOCK: AtomicUsize = AtomicUsize::new(0);

/// What the layer does on the mixer's thread.
pub(super) struct Work {
    times: AtomicU32,
    ns: AtomicU64,
    longest: AtomicU64,
}

impl Work {
    const fn new() -> Work {
        Work {
            times: AtomicU32::new(0),
            ns: AtomicU64::new(0),
            longest: AtomicU64::new(0),
        }
    }

    /// Did one that began at `began`.
    pub(super) fn did(&self, began: Instant) {
        let ns = began.elapsed().as_nanos() as u64;
        self.times.fetch_add(1, Relaxed);
        self.ns.fetch_add(ns, Relaxed);
        self.longest.fetch_max(ns, Relaxed);
    }

    /// As a part of `over`, for the report.
    fn said(&self, over: Duration) -> String {
        let ms = |ns: u64| ns as f64 / 1e6;
        format!(
            "{:.1}% ({} times, longest {:.2} ms)",
            ms(self.ns.swap(0, Relaxed)) / (over.as_secs_f64() * 10.0),
            self.times.swap(0, Relaxed),
            ms(self.longest.swap(0, Relaxed))
        )
    }
}

pub(super) static REVERB: Work = Work::new();
pub(super) static OPUS: Work = Work::new();

/// The reverb stream at `stream` is asked for a block of `frames`.
pub(super) fn block(stream: usize, frames: u32) {
    if CLOCK.load(Relaxed) != stream && CLOCK.compare_exchange(0, stream, Relaxed, Relaxed).is_err()
    {
        return;
    }
    // (Held by the report for a moment, and by nothing else.)
    let mut pace = PACE.lock().unwrap_or_else(|e| e.into_inner());
    let (began, pace) = pace.get_or_insert_with(|| {
        larp_gpu::on_every_report(report);
        (Instant::now(), Pace::default())
    });
    pace.block(
        began.elapsed().as_secs_f64() * 1e3,
        f64::from(frames) / RATE * 1e3,
    );
}

/// The reverb stream at `stream` is gone: another tells the time.
pub(super) fn gone(stream: usize) {
    if CLOCK.compare_exchange(stream, 0, Relaxed, Relaxed).is_ok()
        && let Some((_, pace)) = &mut *PACE.lock().unwrap_or_else(|e| e.into_inner())
    {
        *pace = Pace::default();
    }
}

fn report() {
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    let since = SAID.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    let paced = PACE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|(_, pace)| pace.take());
    let (Some(since), Some(paced)) = (since, paced) else {
        return;
    };
    let over = now - since;
    tracing::info!(
        "sound: the mixer's blocks came up to {:.1} ms late, {:.1} ms apart at most ({} of 21.3 ms); {:.1} ms of \
         sound missing since the line before (over some 3: a gap was heard); of its thread's time our reverb takes \
         {}, our Opus decoder {}",
        paced.behind,
        paced.longest,
        paced.blocks,
        paced.lost,
        REVERB.said(over),
        OPUS.said(over)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mixer that is late and catches up has lost nothing; one that stays
    /// behind has lost what it is behind; one that rested starts again.
    #[test]
    fn what_a_late_mixer_loses() {
        let mut p = Pace::default();
        let run = |p: &mut Pace, from: f64, late: &[f64]| {
            for (i, late) in late.iter().enumerate() {
                p.block(from + i as f64 * 20.0 + late, 20.0);
            }
            p.take().unwrap()
        };
        let paced = |blocks, longest, behind, lost| Paced {
            blocks,
            longest,
            behind,
            lost,
        };
        assert_eq!(
            run(&mut p, 100.0, &[0.0, 0.0, 9.0, 0.0]),
            paced(4, 29.0, 9.0, 0.0)
        );
        assert_eq!(run(&mut p, 180.0, &[0.0, 0.0]), paced(2, 20.0, 0.0, 0.0));
        // 15 ms late from here on.
        assert_eq!(run(&mut p, 220.0, &[15.0, 15.0]), paced(2, 35.0, 0.0, 15.0));
        assert_eq!(run(&mut p, 260.0, &[15.0, 17.0]), paced(2, 22.0, 2.0, 0.0));
        assert_eq!(p.take(), None);
        assert_eq!(run(&mut p, 9000.0, &[0.0, 0.0]), paced(2, 20.0, 0.0, 0.0));
    }
}
