//! The submit path's zones in the profiler (builds that are its client,
//! `larp_tracy::ON`; nothing otherwise): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".
//!
//! With `LARP_CARD_TIMES` the same places and stages are also timed on the
//! processor's clock without a profiler, and the 5 s report
//! (`crate::cardzones::report`) says each one's ms a frame ([`report`]).
//! `LARP_SUBMIT_TIMES=1` does this alone, without the card's timestamps,
//! which cost frame time of their own; off by default. Both say how much
//! the stages had to do too ([`did`]): copies, uploads, slots.
//! A stage's time stops while a place entered inside it runs, so the times
//! add up to the thread's time on the submit path; the waits and host calls
//! ([`within`]) are counted inside the stage or place they happen in, and
//! said apart as well. This answers where the title's `ExecuteCommandLists`
//! spends its time (~19 ms a frame on its submitting thread in play, run of
//! 2026-12-09) without a Tracy build. Off, it is one relaxed load a call.
//! The report adds the threads up: in run 11 (2026-12-09, build b99f876b)
//! 18 ms a frame in all, of which `land` (4.3 ms) runs on the lander's own
//! thread, off the title's path, and `small_send` (3.4 ms) then also held
//! the fed heap's and the sparse sends, now places of their own.

use larp_tracy::Zone;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// A place or stage that has a zone.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(usize)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    /// The mip handles' uploads and card copies (`Host::mips_send`).
    MipsSend,
    /// The texture events' uploads (`Host::texture_send`).
    TextureSend,
    /// The view slots made again after them, and those let go.
    TextureSlots,
    /// Buffer objects the lists used under an open write lock
    /// (`crate::bufobj::lock_event`, `crate::shadow::object_written`).
    ObjectUses,
    /// Taken buffers' and buffer objects' bytes (`crate::shadow::owned_sends`).
    SmallSend,
    /// The fed heap's copies (`crate::heapfeed::send`).
    HeapfeedSend,
    /// Tile mappings of reserved buffers (`crate::sparse::send`).
    SparseSend,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// How many places there are ([`Place`]'s last plus one).
const PLACES: usize = Place::FrameWait as usize + 1;

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

/// How many kinds there are ([`Kind`]'s last plus one).
const KINDS: usize = Kind::Host as usize + 1;

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
    /// The place or stage this thread is in, and since when (timed only).
    static TIMED: Cell<Option<(Place, Instant)>> = const { Cell::new(None) };
    /// This thread's host calls are not the submit path's ([`apart`]).
    static APART: Cell<bool> = const { Cell::new(false) };
}

/// Each place's times and the waits' and host calls' (timed only): how
/// many stretches, microseconds, the longest stretch.
static PLACE_TIMES: [[AtomicU64; 3]; PLACES] = [const { [const { AtomicU64::new(0) }; 3] }; PLACES];
static KIND_TIMES: [[AtomicU64; 3]; KINDS] = [const { [const { AtomicU64::new(0) }; 3] }; KINDS];
/// What was done in each place (timed only): how many things, bytes.
static DONE: [[AtomicU64; 2]; PLACES] = [const { [const { AtomicU64::new(0) }; 2] }; PLACES];

/// Whether the places are timed: with the card's times, or alone
/// (`LARP_SUBMIT_TIMES` set and not 0).
pub(crate) fn times() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        crate::cardzones::times()
            || std::env::var("LARP_SUBMIT_TIMES")
                .is_ok_and(|value| !value.is_empty() && value != "0")
    })
}

/// The place this thread is in did `things` (copies, uploads, slots) of
/// `bytes` in all. (`of` is asked only when it is timed.)
pub(crate) fn did(of: impl FnOnce() -> (usize, u64)) {
    if !times() {
        return;
    }
    if let Some((place, _)) = TIMED.get() {
        let (things, bytes) = of();
        DONE[place as usize][0].fetch_add(things as u64, Relaxed);
        DONE[place as usize][1].fetch_add(bytes, Relaxed);
    }
}

fn add(sum: &[AtomicU64; 3], since: Instant) {
    let us = since.elapsed().as_micros() as u64;
    sum[0].fetch_add(1, Relaxed);
    sum[1].fetch_add(us, Relaxed);
    sum[2].fetch_max(us, Relaxed);
}

/// Ends the timed stretch this thread is in and starts `next`'s; returns
/// the place that was.
fn switch(next: Option<Place>) -> Option<Place> {
    let was = TIMED.replace(next.map(|place| (place, Instant::now())));
    was.map(|(place, since)| {
        add(&PLACE_TIMES[place as usize], since);
        place
    })
}

fn name(place: Place) -> &'static str {
    match place {
        Place::Lock => "submit: the submission lock",
        Place::Plan => "submit: plan_card_order",
        Place::Blocked => "submit: late_blocked",
        Place::Sweep => "submit: sweep",
        Place::Begin => "submit: make_waiting",
        Place::AskOnce => "submit: the write-watch asking",
        Place::Steps => "submit: steps (copies, refreshes, fills)",
        Place::Preludes => "submit: preludes",
        Place::Flush => "submit: flushes",
        Place::Snapshots => "submit: snapshots",
        Place::PiecesSend => "submit: pieces_send",
        Place::MipsSend => "submit: mips_send",
        Place::TextureSend => "submit: texture_send",
        Place::TextureSlots => "submit: texture slots",
        Place::ObjectUses => "submit: object_uses",
        Place::SmallSend => "submit: small_send",
        Place::HeapfeedSend => "submit: heapfeed_send",
        Place::SparseSend => "submit: sparse_send",
        Place::CardBefore => "submit: card_before",
        Place::Execute => "submit: execute and signal",
        Place::After => "submit: after the send",
        Place::Sync => "submit: waited-for submission",
        Place::Queue => "the title's ExecuteCommandLists, outside a submission",
        Place::Join => "execute_late: join the line",
        Place::Most => "execute_late: the wait under 256 lists",
        Place::Land => "land: lists reset",
        Place::Release => "release_held",
        Place::Present => "the title's present",
        Place::Signal => "the title's queue Signal",
        Place::Wait => "the title's queue Wait",
        Place::FrameWait => "frame event wait",
    }
}

/// Frames presented since the last line said without the card's times.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// A frame was presented.
pub(crate) fn frame() {
    FRAMES.fetch_add(1, Relaxed);
}

/// [`report`] with `LARP_SUBMIT_TIMES` alone; with the card's times it is
/// part of their report, over the frames they count.
pub(crate) fn report_alone() {
    if !crate::cardzones::times() {
        report(FRAMES.swap(0, Relaxed) as f64);
    }
}

/// The 5 s report's line (`LARP_CARD_TIMES`, `LARP_SUBMIT_TIMES`): each place's and stage's ms
/// a frame on the processor's clock, heaviest first, then the waits and
/// host calls inside them; and starts the next period.
pub(crate) fn report(frames: f64) {
    if !times() || frames <= 0.0 {
        return;
    }
    let taken = |sum: &[AtomicU64; 3]| {
        [
            sum[0].swap(0, Relaxed),
            sum[1].swap(0, Relaxed),
            sum[2].swap(0, Relaxed),
        ]
    };
    let mut places: Vec<(Place, [u64; 3])> = (0..PLACES)
        .map(|i| (PLACE_NAMES[i], taken(&PLACE_TIMES[i])))
        .filter(|(_, sum)| sum[0] > 0)
        .collect();
    places.sort_by_key(|(_, sum)| std::cmp::Reverse(sum[1]));
    let said = |[n, us, longest]: [u64; 3]| {
        format!(
            "{:.2} ({:.1}, {:.2})",
            us as f64 / 1e3 / frames,
            n as f64 / frames,
            longest as f64 / 1e3
        )
    };
    let all: u64 = places.iter().map(|(_, sum)| sum[1]).sum();
    let lines: Vec<String> = places
        .iter()
        .map(|&(place, sum)| {
            let [things, bytes] = DONE[place as usize]
                .each_ref()
                .map(|n| n.swap(0, Relaxed) as f64 / frames);
            let done = if things > 0.0 {
                format!(" [{things:.0} things, {:.2} MB]", bytes / 1e6)
            } else {
                String::new()
            };
            format!("{} {}{done}", name(place), said(sum))
        })
        .collect();
    let kinds = [
        "waiting for landings or the card",
        "waiting for the submission lock",
        "host calls of the layer's own",
    ];
    let kinds: Vec<String> = (0..KINDS)
        .map(|i| format!("{} {}", kinds[i], said(taken(&KIND_TIMES[i]))))
        .collect();
    tracing::info!(
        "the submit path on the processor's clock, per frame over {frames:.0} frames: {:.2} ms in all; \
         by place and stage, a stage without the places inside it, as ms a frame (stretches a frame, the longest in ms) [what it did a frame]: \
         {}; inside those: {}",
        all as f64 / 1e3 / frames,
        lines.join("; "),
        kinds.join("; "),
    );
}

/// [`Place`] by its number.
const PLACE_NAMES: [Place; PLACES] = [
    Place::Lock,
    Place::Plan,
    Place::Blocked,
    Place::Sweep,
    Place::Begin,
    Place::AskOnce,
    Place::Steps,
    Place::Preludes,
    Place::Flush,
    Place::Snapshots,
    Place::PiecesSend,
    Place::MipsSend,
    Place::TextureSend,
    Place::TextureSlots,
    Place::ObjectUses,
    Place::SmallSend,
    Place::HeapfeedSend,
    Place::SparseSend,
    Place::CardBefore,
    Place::Execute,
    Place::After,
    Place::Sync,
    Place::Queue,
    Place::Join,
    Place::Most,
    Place::Land,
    Place::Release,
    Place::Present,
    Place::Signal,
    Place::Wait,
    Place::FrameWait,
];

fn of(place: Place) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::MipsSend => at!("submit: mips_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::TextureSlots => at!("submit: texture slots"),
        Place::ObjectUses => at!("submit: object_uses"),
        Place::SmallSend => at!("submit: small_send"),
        Place::HeapfeedSend => at!("submit: heapfeed_send"),
        Place::SparseSend => at!("submit: sparse_send"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    zone: Option<Zone>,
    outer: Option<Zone>,
    /// Timed only: whether this guard timed, and the place it interrupted.
    timed: Option<Option<Place>>,
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    let timed = times().then(|| switch(Some(place)));
    if !larp_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            timed,
        };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened {
        zone: Some(zone),
        outer,
        timed,
    }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    let timed = times().then(|| switch(Some(Place::Lock)));
    if !larp_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            timed,
        };
    }
    let zone = larp_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened {
        zone: Some(zone),
        outer,
        timed,
    }
}

impl Drop for Opened {
    // Zones have a `Drop` only with the `tracy` feature: these drops end them
    // in order there, and are no-ops without it.
    #[allow(clippy::drop_non_drop)]
    fn drop(&mut self) {
        // Its last stage ends; the place it interrupted goes on from now.
        if let Some(outer) = self.timed.take() {
            switch(outer);
        }
        if !larp_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        drop(STAGE.with(|s| s.take()));
        drop(self.zone.take());
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The next stage of a submission (or the next part of a place).
// Zones have a `Drop` only with the `tracy` feature: these drops end them
// in order there, and are no-ops without it.
#[allow(clippy::drop_non_drop)]
pub(crate) fn to(place: Place) {
    // (Only inside a timed place: a stage outside one is not this thread's
    // submit path.)
    if times() && TIMED.get().is_some() {
        switch(Some(place));
    }
    if !larp_tracy::ON {
        return;
    }
    drop(STAGE.with(|s| s.take()));
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone (and with `LARP_CARD_TIMES` a timed
/// stretch) until the guard goes.
pub(crate) struct Within {
    _zone: Zone,
    timed: Option<(Kind, Instant)>,
}

impl Drop for Within {
    fn drop(&mut self) {
        if let Some((kind, since)) = self.timed {
            add(&KIND_TIMES[kind as usize], since);
        }
    }
}

/// This thread's host calls are left out of the submit path's times from here
/// on (the copy queue's thread, `crate::copyhelper`, which counts its own).
pub(crate) fn apart() {
    APART.set(true);
}

/// A wait or host call, until the guard goes.
pub(crate) fn within(kind: Kind) -> Within {
    use larp_tracy::location as at;
    let timed = (times() && !APART.get()).then(|| (kind, Instant::now()));
    if !larp_tracy::connected() {
        return Within {
            _zone: Zone::off(),
            timed,
        };
    }
    let zone = Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    });
    Within { _zone: zone, timed }
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_names_follow_the_numbers() {
        for (i, place) in PLACE_NAMES.iter().enumerate() {
            assert_eq!(*place as usize, i);
        }
    }
}
