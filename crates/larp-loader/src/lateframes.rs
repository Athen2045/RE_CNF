//! What every thread did in the frames that came late (`LARP_LATE_FRAMES=1`,
//! off by default).
//!
//! The frame line's report of its longest frames (`larp-gpu`
//! `longframes.rs`) says what they had more of, and for most of them that is
//! nothing: some 25 ms in which the title records nothing and waits neither
//! for the card nor for the display (run 37, 2026-12-23, build b99f876b).
//! This says who worked then and where the others stood.
//!
//! A thread looks at the others every [`EVERY`]. One that has run since the
//! look before (`QueryThreadCycleTime`) is stopped for some microseconds
//! while its stack is unwound, as [`crate::dump_stacks`] does; one that has
//! not stands where it stood and is left alone. The looks of the last
//! [`KEPT`] are held, and when a frame ends [`LATE`] or more after the median
//! they are written, with those of an ordinary frame now and then to
//! compare.
//!
//! The file (`late-frames.txt` in the data folder, new each run), a line
//! each:
//! - `T <n> <thread id> <start> <name>`: thread `n`;
//! - `A <n> <module+rva>`: address `n`;
//! - `K <n> <address>,...`: stack `n`, the innermost first;
//! - `F <late|usual> <seconds into the run> <ms> <median ms>`: a frame, then
//! - `S <ms before its present> <thread> <thousands of cycles run since the
//!   look before> <stack>`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

use crate::stacks::{frames_of, name_of, open, start_of, thread_ids};

const EVERY: Duration = Duration::from_millis(4);
const KEPT: Duration = Duration::from_millis(600);
/// Beyond the median, in microseconds.
const LATE: u32 = 14_000;
/// Written before a frame's own time: what it waited for may have begun in
/// the frame before.
const BEFORE: Duration = Duration::from_millis(45);
/// Between two late frames written, unless one took [`VERY`] microseconds.
const APART: Duration = Duration::from_secs(4);
const VERY: u32 = 100_000;
/// Between two ordinary ones.
const USUAL_APART: Duration = Duration::from_secs(40);
/// Cycles a thread spends on being stopped and let go, at most (some 15,000
/// measured).
const STOPPING: u64 = 60_000;
/// Frames written at most a run.
const MOST: u32 = 900;

/// The last frame presented: its number, its length in microseconds and
/// when it was presented.
pub type LastFrame = fn() -> (u64, u32, Instant);

struct Thread {
    id: u32,
    handle: HANDLE,
    cycles: u64,
    stack: Rc<[u64]>,
    /// It was stopped at the look before.
    stopped: bool,
}

/// One look at one thread.
struct Seen {
    at: Instant,
    thread: u32,
    kilocycles: u32,
    stack: Rc<[u64]>,
}

/// Starts it if `LARP_LATE_FRAMES` is 1, writing in the folder `to`.
pub fn late_frames(to: &Path, last: LastFrame) {
    if std::env::var("LARP_LATE_FRAMES").is_ok_and(|v| v.trim() == "1") {
        let path = to.join("late-frames.txt");
        match std::fs::File::create(&path) {
            Ok(file) => {
                println!("late frames    every thread's stacks in {}", path.display());
                std::thread::spawn(move || watch(file, last));
            }
            Err(e) => eprintln!("larp: late frames: {}: {e}", path.display()),
        }
    }
}

/// The middle one of the lengths kept, once there are enough.
fn median(lengths: &VecDeque<u32>) -> Option<u32> {
    let mut sorted: Vec<u32> = lengths.iter().copied().collect();
    sorted.sort_unstable();
    (sorted.len() >= 64).then(|| sorted[sorted.len() / 2])
}

fn watch(mut file: std::fs::File, last: LastFrame) {
    let began = Instant::now();
    // SAFETY: this thread. (Refused, it looks less regularly.)
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    // SAFETY: no arguments.
    let me = unsafe { GetCurrentThreadId() };
    let mut threads: Vec<Thread> = Vec::new();
    let mut listed = began - Duration::from_secs(9);
    let mut seen: VecDeque<Seen> = VecDeque::new();
    let mut lengths: VecDeque<u32> = VecDeque::new();
    let mut said = Said::default();
    let (mut frame, mut written) = (0, 0);
    let (mut late_at, mut usual_at) = (began, began);
    while written < MOST {
        std::thread::sleep(EVERY);
        let now = Instant::now();
        if listed.elapsed() > Duration::from_secs(2) {
            listed = now;
            look_for_threads(&mut threads, me);
        }
        for t in &mut threads {
            let mut cycles = 0;
            // SAFETY: a handle this thread opened; writes `cycles`.
            if unsafe { QueryThreadCycleTime(t.handle, &mut cycles) } == 0 {
                continue;
            }
            let mut ran = cycles - t.cycles;
            t.cycles = cycles;
            // Being stopped is work of the thread's own: that alone is no run.
            if std::mem::take(&mut t.stopped) && ran < STOPPING {
                ran = 0;
            }
            if ran != 0 {
                t.stopped = true;
                let (stack, _) = frames_of(t.handle);
                t.stack = stack.into();
            }
            seen.push_back(Seen {
                at: now,
                thread: t.id,
                kilocycles: (ran / 1000).min(u64::from(u32::MAX)) as u32,
                stack: t.stack.clone(),
            });
        }
        while seen.front().is_some_and(|s| now - s.at > KEPT) {
            seen.pop_front();
        }
        let (number, us, presented) = last();
        if number == frame {
            continue;
        }
        frame = number;
        let middle = median(&lengths);
        lengths.push_back(us);
        if lengths.len() > 128 {
            lengths.pop_front();
        }
        let Some(middle) = middle else { continue };
        let kind = if us > middle + LATE && (us > VERY || late_at.elapsed() > APART) {
            late_at = now;
            "late"
        } else if us.abs_diff(middle) < 1500 && usual_at.elapsed() > USUAL_APART {
            usual_at = now;
            "usual"
        } else {
            continue;
        };
        let mut text = String::new();
        let from = Duration::from_micros(us.into()) + BEFORE;
        let of: Vec<&Seen> = seen
            .iter()
            .filter(|s| presented.saturating_duration_since(s.at) <= from)
            .collect();
        let numbers: Vec<usize> = of
            .iter()
            .map(|s| said.name(&mut text, s, &threads))
            .collect();
        let _ = writeln!(
            text,
            "F {kind} {:.3} {:.1} {:.1}",
            (presented - began).as_secs_f64(),
            f64::from(us) / 1e3,
            f64::from(middle) / 1e3
        );
        for (s, stack) in of.iter().zip(numbers) {
            let before = presented.saturating_duration_since(s.at).as_secs_f64() * 1e3;
            let _ = writeln!(text, "S {before:.1} {} {} {stack}", s.thread, s.kilocycles);
        }
        if file.write_all(text.as_bytes()).is_err() {
            break;
        }
        written += 1;
    }
    for t in threads {
        // SAFETY: opened by `look_for_threads`.
        unsafe { CloseHandle(t.handle) };
    }
}

/// Opens the threads that are new and lets go of those that ended.
fn look_for_threads(threads: &mut Vec<Thread>, me: u32) {
    let ids: HashSet<u32> = thread_ids().into_iter().filter(|&id| id != me).collect();
    threads.retain(|t| {
        let lives = ids.contains(&t.id);
        if !lives {
            // SAFETY: opened below.
            unsafe { CloseHandle(t.handle) };
        }
        lives
    });
    let known: HashSet<u32> = threads.iter().map(|t| t.id).collect();
    for &id in ids.difference(&known) {
        if let Some(handle) = open(id) {
            threads.push(Thread {
                id,
                handle,
                cycles: 0,
                stack: Rc::from([]),
                stopped: false,
            });
        }
    }
}

/// What the file has named already.
#[derive(Default)]
struct Said {
    threads: HashSet<u32>,
    stacks: HashMap<Rc<[u64]>, usize>,
    addresses: HashMap<u64, usize>,
}

impl Said {
    /// Names what `s` has that is new; the number of its stack.
    fn name(&mut self, text: &mut String, s: &Seen, threads: &[Thread]) -> usize {
        if self.threads.insert(s.thread)
            && let Some(t) = threads.iter().find(|t| t.id == s.thread)
        {
            let start = crate::crash::locate(start_of(t.handle));
            let _ = writeln!(text, "T {} {start} {}", t.id, name_of(t.handle));
        }
        if let Some(&number) = self.stacks.get(&s.stack) {
            return number;
        }
        let number = self.stacks.len();
        self.stacks.insert(s.stack.clone(), number);
        let mut line = format!("K {number} ");
        for (i, &address) in s.stack.iter().enumerate() {
            let next = self.addresses.len();
            let n = *self.addresses.entry(address).or_insert_with(|| {
                let _ = writeln!(text, "A {next} {}", crate::crash::locate(address as usize));
                next
            });
            let _ = write!(line, "{}{n}", if i == 0 { "" } else { "," });
        }
        let _ = writeln!(text, "{line}");
        number
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    static LAST: Mutex<Option<(u64, u32, Instant)>> = Mutex::new(None);

    /// A program that presents every 5 ms and once after 60 ms, in which a
    /// thread works all the time and another waits.
    #[test]
    fn a_late_frame_is_written_with_who_ran_and_who_waited() {
        let dir = std::env::temp_dir().join(format!("larp-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("late-frames.txt");
        let file = std::fs::File::create(&path).unwrap();
        *LAST.lock().unwrap() = Some((0, 0, Instant::now()));
        static STOP: AtomicBool = AtomicBool::new(false);
        std::thread::Builder::new()
            .name("works".into())
            .spawn(|| {
                while !STOP.load(Relaxed) {
                    std::hint::spin_loop()
                }
            })
            .unwrap();
        std::thread::Builder::new()
            .name("waits".into())
            .spawn(|| std::thread::sleep(Duration::from_secs(60)))
            .unwrap();
        std::thread::spawn(move || watch(file, || LAST.lock().unwrap().unwrap()));
        let present = |ms: u64| {
            std::thread::sleep(Duration::from_millis(ms));
            let mut last = LAST.lock().unwrap();
            let n = last.unwrap().0 + 1;
            *last = Some((n, ms as u32 * 1000, Instant::now()));
        };
        // (Longer than `APART`, and enough for a median.)
        for _ in 0..700 {
            present(6);
        }
        present(60);
        std::thread::sleep(Duration::from_millis(300));
        STOP.store(true, Relaxed);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(text.contains("\nF late "), "{text}");
        let id = |name: &str| {
            let line = text
                .lines()
                .find(|l| l.starts_with("T ") && l.ends_with(name));
            line.unwrap().split(' ').nth(1).unwrap().to_owned()
        };
        let ran = |name: &str| -> u64 {
            let id = id(name);
            let of = text.lines().filter(|l| l.starts_with("S "));
            let of = of.map(|l| l.split(' ').collect::<Vec<_>>());
            of.filter(|l| l[2] == id)
                .map(|l| l[3].parse::<u64>().unwrap())
                .sum()
        };
        assert!(ran("works") > 10_000);
        assert!(ran("waits") < 100, "{}", ran("waits"));
    }
}
