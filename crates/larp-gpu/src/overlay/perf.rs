//! The fps counter, in a corner of the output. F9 goes through its sizes
//! ([`Size`]): off, simple (the frame rate, the frame time and the lows) and
//! full (with a graph of the last frames, how busy the card and the
//! processor are, and the memory by the layer's pools, `crate::hostmem`).
//! The size and the corner are options of the settings menu
//! (`larp_hle::settings`), or `LARP_PERF_OVERLAY` sets the size: `off`,
//! `simple` or `full` (`1`).
//!
//! Off, a frame counts itself in one atomic and reads another. On, it notes
//! its time as well ([`frame`]); all else, the counting, the system's
//! queries and the drawing, is done four times a second by the panels' own
//! thread ([`super`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::canvas::{ACCENT, Canvas, DIM, LINE, Picture, Style, TEXT, WARN};
use super::font::Face;
use crate::hostmem::Place;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Off = 0,
    Simple = 1,
    Full = 2,
}

impl Size {
    pub fn of(n: u32) -> Size {
        match n {
            1 => Size::Simple,
            2 => Size::Full,
            _ => Size::Off,
        }
    }

    /// The one F9 goes to from this one.
    pub fn next(self) -> Size {
        Size::of((self as u32 + 1) % 3)
    }
}

static SIZE: AtomicU32 = AtomicU32::new(0);

pub fn size() -> Size {
    Size::of(SIZE.load(Ordering::Acquire))
}

pub fn set_size(size: Size) {
    let was = Size::of(SIZE.swap(size as u32, Ordering::AcqRel));
    if size == Size::Off {
        super::hide(super::Place::Corner);
        *lock() = Times::default();
    } else if was != size {
        super::wake();
    }
}

/// The title's frames so far.
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// Frames shown by a present beyond the one it was given: those Streamline's
/// frame generation adds to it.
pub(crate) fn presented_more(n: u64) {
    PRESENTS.fetch_add(n, Ordering::Relaxed);
}

/// The title's frames so far, for a rate of one's own.
pub fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// The card's busy share of the last second in percent, as f32 bits (NaN
/// before the first).
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figure of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: f64) {
    BUSY.store((busy_percent as f32).to_bits(), Ordering::Relaxed);
}

/// The card's busy share of the last second in percent.
pub(crate) fn busy() -> Option<f32> {
    Some(f32::from_bits(BUSY.load(Ordering::Relaxed))).filter(|b| !b.is_nan())
}

/// The frames' times the lows are of: the last minute's.
const LOWS_OVER_MS: f32 = 60_000.0;
/// The lows have a figure from this many frames on.
const LOWS_LEAST: usize = 100;

/// The last minute's frame times, milliseconds, oldest first, and their sum.
#[derive(Default)]
struct Times {
    last: Option<Instant>,
    ms: VecDeque<f32>,
    sum: f32,
}

static TIMES: Mutex<Times> = Mutex::new(Times {
    last: None,
    ms: VecDeque::new(),
    sum: 0.0,
});

fn lock() -> MutexGuard<'static, Times> {
    TIMES.lock().unwrap_or_else(|e| e.into_inner())
}

/// One of the title's frames reached the host's present (on either path).
pub(crate) fn frame() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
    if SIZE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let now = Instant::now();
    let mut t = lock();
    if let Some(last) = t.last.replace(now) {
        t.add(now.duration_since(last).as_secs_f32() * 1000.0);
    }
}

impl Times {
    fn add(&mut self, ms: f32) {
        self.ms.push_back(ms);
        self.sum += ms;
        while self.ms.len() > 1 && self.sum - self.ms[0] >= LOWS_OVER_MS {
            self.sum -= self.ms.pop_front().unwrap_or(0.0);
        }
    }
}

/// The frame rate and time over the last second of `ms`.
fn rate(ms: &[f32]) -> Option<(f32, f32)> {
    let (mut n, mut sum) = (0u32, 0.0f32);
    for ms in ms.iter().rev() {
        if sum >= 1000.0 {
            break;
        }
        (n, sum) = (n + 1, sum + ms);
    }
    (sum > 0.0).then(|| (n as f32 * 1000.0 / sum, sum / n as f32))
}

/// The rates of the slowest hundredth and thousandth of the frames, each the
/// mean of its frames' times (one at least), and the longest frame's time.
fn lows(ms: &[f32]) -> Option<[f32; 3]> {
    if ms.len() < LOWS_LEAST {
        return None;
    }
    let one = ms.len().div_ceil(100);
    let mut slow = ms.to_vec();
    slow.select_nth_unstable_by(one - 1, |a, b| b.total_cmp(a));
    slow.truncate(one);
    slow.sort_unstable_by(|a, b| b.total_cmp(a));
    let mean = |n: usize| 1000.0 * n as f32 / slow[..n].iter().sum::<f32>().max(0.001);
    Some([mean(one), mean(ms.len().div_ceil(1000)), slow[0]])
}

/// What the counter shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct View {
    rate: Option<(f32, f32)>,
    /// The rate frame generation presents at, while it runs.
    shown: Option<f32>,
    lows: Option<[f32; 3]>,
    full: Option<Full>,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Full {
    /// The last frames' times.
    graph: Vec<f32>,
    /// A row each: its name, its value, and whether it is a warning.
    rows: Vec<(String, String, bool)>,
}

/// The frames of the graph, a bar each.
const BARS: usize = 116;

/// What the thread keeps from one view to the next.
#[derive(Default)]
pub(super) struct Sampler {
    ms: Vec<f32>,
    presents: VecDeque<(Instant, u64)>,
    /// The processor's idle and whole time at the last reading.
    cpu: Option<(Instant, u64, u64)>,
    cpu_busy: Option<f32>,
}

impl Sampler {
    pub(super) fn view(&mut self, size: Size) -> View {
        self.ms.clear();
        self.ms.extend(&lock().ms);
        self.presents
            .push_back((Instant::now(), PRESENTS.load(Ordering::Relaxed)));
        if self.presents.len() > 5 {
            self.presents.pop_front();
        }
        let shown = match (self.presents.front(), self.presents.back()) {
            (Some(&(t0, c0)), Some(&(t1, c1)))
                if crate::dlssfg::generated_each() > 0 && t1 > t0 =>
            {
                Some((c1 - c0) as f32 / t1.duration_since(t0).as_secs_f32())
            }
            _ => None,
        };
        let full = (size == Size::Full).then(|| {
            self.read_cpu();
            Full {
                graph: self.ms[self.ms.len().saturating_sub(BARS)..].to_vec(),
                rows: self.rows(),
            }
        });
        View {
            rate: rate(&self.ms),
            shown,
            lows: lows(&self.ms),
            full,
        }
    }

    /// How busy the PC's processors are, over a second or more.
    fn read_cpu(&mut self) {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let now = Instant::now();
        if self
            .cpu
            .is_some_and(|(at, ..)| now.duration_since(at) < Duration::from_secs(1))
        {
            return;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (zero, zero, zero);
        // SAFETY: a plain query filling the times given.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        // The kernel's time has the idle time in it.
        let (idle, all) = (ticks(idle), ticks(kernel) + ticks(user));
        if let Some((_, idle0, all0)) = self.cpu
            && all > all0
        {
            let share = idle.saturating_sub(idle0) as f32 / (all - all0) as f32;
            self.cpu_busy = Some(100.0 * (1.0 - share.min(1.0)));
        }
        self.cpu = Some((now, idle, all));
    }

    fn rows(&self) -> Vec<(String, String, bool)> {
        let gb = |bytes: u64| bytes as f64 / f64::from(1u32 << 30);
        let mut rows = Vec::new();
        let mut row =
            |name: &str, value: String, warn: bool| rows.push((name.to_owned(), value, warn));
        if let Some(busy) = busy() {
            row("GPU busy", format!("{busy:.0}%"), false);
        }
        if let Some(busy) = self.cpu_busy {
            row("CPU busy", format!("{busy:.0}%"), busy >= 90.0);
        }
        row(
            "Memory (RAM)",
            format!("{:.1} GB", gb(crate::host::private_resident())),
            false,
        );
        if let Some([card, shared]) = crate::host::host().and_then(|h| h.video_memory_groups()) {
            let ([budget, used, ..], shared) = (card, shared[1]);
            let limit = crate::cardmem::figures().map_or(budget, |f| f.target());
            row(
                "Graphics memory",
                format!("{:.1} of {:.1} GB", gb(used), gb(limit)),
                used > limit,
            );
            for (pool, bytes) in crate::hostmem::now()
                .largest(Place::Card)
                .into_iter()
                .take(5)
            {
                if bytes >= 100 << 20 {
                    row(
                        &format!("   {}", pool.name()),
                        format!("{:.1} GB", gb(bytes)),
                        false,
                    );
                }
            }
            if shared >= 1 << 29 {
                row("Borrowed from RAM", format!("{:.1} GB", gb(shared)), true);
            }
        }
        let [_, _, _, waiting] = crate::pipeline::host_counts();
        if waiting > 0 {
            row("Preparing shaders", waiting.to_string(), true);
        }
        rows
    }
}

const PAD: f32 = 12.0;
const ROW: f32 = 18.0;
const GRAPH: f32 = 46.0;
const SMALL: Style = (Face::Regular, 13.0);
const VALUE: Style = (Face::Bold, 13.0);

impl View {
    pub(super) fn size(&self) -> (f32, f32) {
        match &self.full {
            None => (236.0, 70.0),
            Some(full) => (
                256.0,
                70.0 + GRAPH + 10.0 + ROW * (full.rows.len() + 1) as f32 + 6.0,
            ),
        }
    }

    pub(super) fn draw(&self, scale: f32) -> Picture {
        let (width, height) = self.size();
        let right = width - PAD;
        let mut c = Canvas::new(width, height, scale);
        let (fps, ms) = match self.rate {
            Some((fps, ms)) => (format!("{fps:.0}"), format!("{ms:.1} ms")),
            None => ("-".into(), String::new()),
        };
        let x = c.text(PAD, 24.0, &fps, (Face::Bold, 30.0), TEXT) + 5.0;
        let x = c.text(x, 29.0, "FPS", SMALL, DIM) + 8.0;
        if let Some(shown) = self.shown {
            c.text(x, 29.0, &format!("{shown:.0} shown"), VALUE, ACCENT);
        }
        c.right(right, 29.0, &ms, VALUE, TEXT);
        let low = |i: usize| self.lows.map_or("-".into(), |l| format!("{:.0}", l[i]));
        let x = c.text(PAD, 54.0, "1% low ", SMALL, DIM);
        c.text(x, 54.0, &low(0), VALUE, TEXT);
        let x = c.right(right, 54.0, &low(1), VALUE, TEXT);
        c.right(x, 54.0, "0.1% low ", SMALL, DIM);
        let Some(full) = &self.full else {
            return c.finish();
        };
        graph(&mut c, 70.0, &full.graph);
        let mut y = 70.0 + GRAPH + 10.0 + ROW / 2.0;
        let longest = self.lows.map_or("-".into(), |l| format!("{:.0} ms", l[2]));
        let longest = ("Longest frame, 1 min".to_owned(), longest, false);
        for (name, value, warn) in std::iter::once(&longest).chain(&full.rows) {
            c.text(PAD, y, name, SMALL, DIM);
            c.right(right, y, value, VALUE, if *warn { WARN } else { TEXT });
            y += ROW;
        }
        c.finish()
    }
}

/// The frames' times as bars from the baseline up, with a line at 33 ms; a
/// frame half again as long as the middle one is a hitch.
fn graph(c: &mut Canvas, top: f32, times: &[f32]) {
    let mut sorted = times.to_vec();
    sorted.sort_unstable_by(f32::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let most = sorted.last().copied().unwrap_or(0.0).clamp(40.0, 100.0);
    let bottom = top + GRAPH;
    let height = |ms: f32| (ms / most).min(1.0) * GRAPH;
    c.fill(PAD, bottom, BARS as f32 * 2.0, 1.0, LINE);
    c.fill(
        PAD,
        bottom - height(1000.0 / 30.0),
        BARS as f32 * 2.0,
        1.0,
        LINE,
    );
    let first = PAD + (BARS - times.len().min(BARS)) as f32 * 2.0;
    for (i, &ms) in times.iter().enumerate() {
        let colour = if ms > 1.5 * median { WARN } else { ACCENT };
        c.fill(
            first + i as f32 * 2.0,
            bottom - height(ms),
            1.5,
            height(ms),
            colour,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_is_of_the_last_second_and_the_lows_of_the_slowest() {
        let mut ms = vec![50.0; 40];
        ms.extend([20.0; 60]);
        assert_eq!(rate(&ms), Some((50.0, 20.0)));
        assert_eq!(rate(&[]), None);
        assert_eq!(lows(&ms[..99]), None);
        let mut ms = vec![20.0; 998];
        ms.extend([100.0, 200.0]);
        let [one, tenth, longest] = lows(&ms).unwrap();
        assert!((one - 1000.0 / 46.0).abs() < 0.01, "{one}");
        assert_eq!((tenth, longest), (5.0, 200.0));
    }

    #[test]
    fn a_minute_of_frames_is_kept() {
        let mut t = Times::default();
        for _ in 0..5000 {
            t.add(25.0);
        }
        assert!((2400..=2401).contains(&t.ms.len()));
    }

    #[test]
    fn f9_goes_through_the_sizes() {
        assert_eq!(Size::Off.next(), Size::Simple);
        assert_eq!(Size::Simple.next(), Size::Full);
        assert_eq!(Size::Full.next(), Size::Off);
    }

    /// Writes the panels' pictures for a look at them, where
    /// `LARP_PANEL_PICTURES` names a folder.
    #[test]
    fn the_counter_draws_in_both_sizes() {
        let ms: Vec<f32> = (0..BARS)
            .map(|i| {
                if i % 40 == 7 {
                    70.0
                } else {
                    31.0 + (i % 5) as f32
                }
            })
            .collect();
        let row = |a: &str, b: &str, w| (a.to_owned(), b.to_owned(), w);
        let mut view = View {
            rate: rate(&ms),
            shown: Some(61.0),
            lows: Some([24.0, 14.0, 70.0]),
            full: None,
        };
        super::super::save_picture("fps-simple", &view.draw(1.5));
        let rows = vec![
            row("GPU busy", "97%", false),
            row("CPU busy", "41%", false),
            row("Memory (RAM)", "11.2 GB", false),
            row("Graphics memory", "11.9 of 11.0 GB", true),
            row("   streamed textures", "5.2 GB", false),
        ];
        view.full = Some(Full { graph: ms, rows });
        let picture = view.draw(1.5);
        assert_eq!(picture.width, 384);
        super::super::save_picture("fps-full", &picture);
    }
}
