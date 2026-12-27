//! The driver's sleep while DLSS generates frames, and the slow pace its
//! frame generation can stand at.
//!
//! Run 65 of 2026-12-25, parked: with DLSS frame generation the driver's
//! sleep before the tick took 27 ms of a 43.5 ms frame while the card was a
//! quarter idle; without it a frame took 33.8 ms and the card was busy. So
//! while DLSS generates the sleep is left out ([`sleeps`]). The mode stays
//! on and every mark is given, as DLSS-G needs. NVIDIA's guide wants the
//! sleep called always: what it costs is a later answer to the pad, since
//! the title then waits in `Present`, after it read the pad. With
//! `LARP_REFLEX_FG_SLEEP=1` the sleep is always called.
//!
//! Once in that run the slow pace stood without the sleep too: for 30 s
//! frames of 42 ms, even to 0.2 ms, 28 to 31 ms of each in `Present`, the
//! card a quarter idle. Waits in `Present` with the card idle are what tells
//! it from a card at its limit ([`Watch`]). What ends it is not known, so
//! the ways of [`TRIES`] are tried one after the other and the log says what
//! came of each. `LARP_FG_UNSTICK=0` only says that it stands.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// How long a look at the pace is.
const LOOK_MS: u64 = 2_000;
/// Not looked at behind a try: the pace is still changing, and the card's
/// share is of the second before.
const SETTLE_MS: u64 = 2_000;
/// Behind the last try, if none helped.
const REST_MS: u64 = 30_000;
/// The looks in a row that have to find it slow before the first try.
const LOOKS: u32 = 2;

/// Slow: at least this much of a frame in `Present` on average, and the card
/// less busy than this. (Run 65 without the sleep: 25 ms and 98% as it
/// should be, 28 to 31 ms and 75 to 77% at the slow pace.)
const PRESENT_US: u64 = 12_000;
const BUSY_PERCENT: f64 = 88.0;
/// A look with fewer draws a frame is of a menu or a loading screen.
const DRAWS: u64 = 1_000;

/// A way to end the slow pace.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Try {
    /// No frames generated to this many of the title's.
    Pause(u32),
    /// The driver's sleep called again for this many milliseconds.
    Sleep(u64),
}

const TRIES: [Try; 3] = [Try::Pause(2), Try::Pause(20), Try::Sleep(1_000)];

/// The title's frames yet to go without generated ones.
static PAUSE: AtomicU32 = AtomicU32::new(0);
/// Until when the sleep is called again, in ms of [`clock`].
static SLEEP_UNTIL: AtomicU64 = AtomicU64::new(0);

fn clock() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// `LARP_REFLEX_FG_SLEEP` (off unless asked) and `LARP_FG_UNSTICK` (on
/// unless `0`).
fn switches() -> (bool, bool) {
    static SWITCHES: OnceLock<(bool, bool)> = OnceLock::new();
    *SWITCHES.get_or_init(|| {
        let sleep = std::env::var("LARP_REFLEX_FG_SLEEP")
            .is_ok_and(|v| crate::host::switch_on(Some(v.as_str())));
        let unstick = crate::host::switch_on(std::env::var("LARP_FG_UNSTICK").ok().as_deref());
        tracing::info!(
            sleep,
            unstick,
            "Reflex with DLSS frame generation: the driver's sleep (LARP_REFLEX_FG_SLEEP), \
             ways out of a slow pace tried (LARP_FG_UNSTICK)"
        );
        (sleep, unstick)
    })
}

fn generating() -> bool {
    crate::dlssfg::generated_each() != 0
        && crate::dlssfg::running() == Some(crate::dlssfg::Generator::Dlss)
}

/// Whether the driver's sleep is called before this tick; `on`: the low
/// latency mode is on. (Off, the call holds nothing.)
pub(super) fn sleeps(on: bool) -> bool {
    !on || !generating() || switches().0 || clock() < SLEEP_UNTIL.load(Relaxed)
}

/// Whether this present of the title's goes without generated frames.
pub(crate) fn pauses() -> bool {
    PAUSE
        .fetch_update(Relaxed, Relaxed, |left| left.checked_sub(1))
        .is_ok()
}

/// A frame of `us` microseconds was presented, `counters` the differences of
/// `crate::longframes`' counters over it.
pub(crate) fn presented(us: u32, counters: &[u64]) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::new());
    let &[draws, _, _, _, _, _, _, _, present, ..] = counters else {
        return;
    };
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    if !generating() {
        *watch = Watch::new();
        return;
    }
    let (sleep, unstick) = switches();
    let Some(busy) = crate::overlay::perf::busy() else {
        return;
    };
    // With the driver's sleep the wait stands there, not in `Present`.
    if sleep {
        return;
    }
    let (said, next) = watch.frame(clock(), us, present, draws, f64::from(busy));
    if let Some(said) = said {
        tracing::info!("DLSS frame generation: {said}");
    }
    match next.filter(|_| unstick) {
        Some(Try::Pause(frames)) => PAUSE.store(frames, Relaxed),
        Some(Try::Sleep(ms)) => SLEEP_UNTIL.store(clock() + ms, Relaxed),
        None => {}
    }
}

/// Looks at the pace, [`LOOK_MS`] at a time.
struct Watch {
    /// When the look began or begins, once there was a frame.
    from: Option<u64>,
    /// Its frames, and of them: microseconds, those in `Present`, draws and
    /// the card's share busy in percent.
    frames: u64,
    us: u64,
    present: u64,
    draws: u64,
    busy: f64,
    /// Looks in a row that found it slow, and tries made since it does.
    slow: u32,
    tries: usize,
}

impl Watch {
    const fn new() -> Self {
        Watch {
            from: None,
            frames: 0,
            us: 0,
            present: 0,
            draws: 0,
            busy: 0.0,
            slow: 0,
            tries: 0,
        }
    }

    /// Begins a look at `ms`.
    fn look_from(&mut self, ms: u64) {
        *self = Watch {
            from: Some(ms),
            slow: self.slow,
            tries: self.tries,
            ..Watch::new()
        };
    }

    /// Counts a frame at `now` ms: what the log is to say, and the way out
    /// to try.
    fn frame(
        &mut self,
        now: u64,
        us: u32,
        present: u64,
        draws: u64,
        busy: f64,
    ) -> (Option<String>, Option<Try>) {
        let Some(from) = self.from else {
            self.look_from(now);
            return (None, None);
        };
        if now < from {
            return (None, None);
        }
        self.frames += 1;
        self.us += u64::from(us);
        self.present += present;
        self.draws += draws;
        self.busy += busy;
        if now - from < LOOK_MS {
            return (None, None);
        }
        let n = self.frames;
        let busy = self.busy / n as f64;
        let playing = self.draws / n >= DRAWS;
        let slow = playing && self.present / n >= PRESENT_US && busy < BUSY_PERCENT;
        let pace = format!(
            "{:.1} ms a frame, {:.1} of it in Present, the card {busy:.0}% busy",
            self.us as f64 / 1e3 / n as f64,
            self.present as f64 / 1e3 / n as f64,
        );
        self.look_from(now);
        if !slow {
            // (A menu says nothing of a try.)
            let said = (self.tries != 0 && playing).then(|| {
                let last = TRIES[self.tries - 1];
                format!("the slow pace has ended behind {last:?}: {pace}")
            });
            if playing {
                self.tries = 0;
            }
            self.slow = 0;
            return (said, None);
        }
        self.slow += 1;
        if self.slow < LOOKS && self.tries == 0 {
            return (None, None);
        }
        let Some(&next) = TRIES.get(self.tries) else {
            self.tries = 0;
            self.slow = 0;
            self.from = Some(now + REST_MS);
            return (
                Some(format!("the slow pace stands behind every try: {pace}")),
                None,
            );
        };
        self.tries += 1;
        self.from = Some(now + SETTLE_MS);
        (
            Some(format!("stands at a slow pace ({pace}): {next:?}")),
            Some(next),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of 40 ms from `now` to `until`: what was tried, and when.
    fn run(
        watch: &mut Watch,
        now: &mut u64,
        until: u64,
        frame: (u64, u64, f64),
    ) -> Vec<(u64, Try)> {
        let mut tried = Vec::new();
        while *now < until {
            *now += 40;
            if let (_, Some(t)) = watch.frame(*now, 40_000, frame.0, frame.1, frame.2) {
                tried.push((*now, t));
            }
        }
        tried
    }

    #[test]
    fn a_card_at_its_limit_and_a_menu_are_not_slow() {
        let (mut watch, mut now) = (Watch::new(), 0);
        // As parked without the sleep; driving; a menu; behind the processor.
        for frame in [
            (25_000, 7_000, 98.0),
            (20_000, 9_000, 96.0),
            (20_000, 12, 20.0),
            (200, 9_000, 80.0),
        ] {
            let until = now + 20_000;
            assert!(run(&mut watch, &mut now, until, frame).is_empty());
        }
    }

    #[test]
    fn the_slow_pace_gets_each_try_and_then_a_rest() {
        let (mut watch, mut now) = (Watch::new(), 0);
        let slow = (29_000, 7_500, 76.0);
        let tried = run(&mut watch, &mut now, 40_000, slow);
        let ways: Vec<Try> = tried.iter().map(|t| t.1).collect();
        assert_eq!(ways, TRIES);
        // Not before two looks, each try given time to work.
        assert!(tried[0].0 >= 2 * LOOK_MS);
        assert!(
            tried
                .windows(2)
                .all(|w| w[1].0 - w[0].0 >= SETTLE_MS + LOOK_MS)
        );
        // From the first again behind the rest.
        let again = run(&mut watch, &mut now, 60_000, slow);
        assert_eq!(again.first().map(|t| t.1), Some(TRIES[0]));
    }

    #[test]
    fn a_try_that_helped_is_said() {
        let (mut watch, mut now) = (Watch::new(), 0);
        while watch.tries == 0 {
            now += 40;
            watch.frame(now, 42_000, 29_000, 7_500, 76.0);
        }
        let said = loop {
            now += 40;
            if let (Some(said), None) = watch.frame(now, 34_000, 25_000, 7_500, 98.0) {
                break said;
            }
        };
        assert_eq!(
            said,
            "the slow pace has ended behind Pause(2): 34.0 ms a frame, 25.0 of it in Present, \
             the card 98% busy"
        );
        assert_eq!(watch.tries, 0);
    }

    #[test]
    fn a_pause_is_as_many_frames() {
        PAUSE.store(2, Relaxed);
        assert_eq!([pauses(), pauses(), pauses()], [true, true, false]);
    }
}
