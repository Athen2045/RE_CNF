//! What the game uses of the PC, a line in the log every ten seconds in
//! every build: its memory and what is left, the card's memory, how busy the
//! processors and the card are, and the card's clock, power and what holds
//! its clock down. It says what limits a run without another program beside
//! the game (`crate::longframes` says it for the long frames).
//!
//! A thread of ours asks once a second and says the means, so no frame waits
//! for the system's answers. The clock and the power are NVML's
//! (`nvml.dll`, of NVIDIA's driver, its first card); on another card the
//! line goes without them.

use std::ffi::c_void;
use std::fmt::Write;
use std::sync::Once;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::FILETIME;

/// The samples of a line, one a second.
const SAMPLES: u32 = 10;

/// Starts the thread, the first time.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let thread = std::thread::Builder::new().name("larp-usage".into());
        if let Err(error) = thread.spawn(run) {
            tracing::warn!(%error, "usage: no thread for its line");
        }
    });
}

fn run() {
    let card = Card::open();
    let mut before = times();
    loop {
        let mut sum = Sum::default();
        for _ in 0..SAMPLES {
            std::thread::sleep(Duration::from_secs(1));
            sum.add(crate::overlay::perf::busy(), card.as_ref().map(Card::read));
        }
        let now = times();
        let mut said = memory();
        if let (Some(a), Some(b)) = (&before, &now) {
            let _ = write!(said, "; {}", processors(a, b));
        }
        let _ = write!(said, "; {}", sum.said());
        tracing::info!("usage: {said}");
        before = now;
    }
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

fn memory() -> String {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut own = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: our own process and a structure of the size given.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut own, size) };
    let mut pc = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure that says its size.
    unsafe { GlobalMemoryStatusEx(&mut pc) };
    let mut said = format!(
        "RAM {:.1} GB in use by the game ({:.1} committed), {:.1} of {:.1} free",
        gb(own.WorkingSetSize as u64),
        gb(own.PagefileUsage as u64),
        gb(pc.ullAvailPhys),
        gb(pc.ullTotalPhys),
    );
    if let Some([own, shared]) = crate::host::host().and_then(|h| h.video_memory_groups()) {
        let _ = write!(
            said,
            "; graphics memory {:.1} of {:.1} GB, {:.1} more in RAM",
            gb(own[1]),
            gb(own[0]),
            gb(shared[1]),
        );
    }
    said
}

/// The processors' time since the PC's and the game's start, in 100 ns.
struct Times {
    at: Instant,
    /// The whole PC's: idle, and all.
    pc: [u64; 2],
    /// The game's: in its own code, and in the system.
    game: [u64; 2],
}

fn times() -> Option<Times> {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, GetSystemTimes,
    };
    let mut t = [FILETIME::default(); 7];
    let [idle, kernel, user, made, ended, own_kernel, own_user] = &mut t;
    // SAFETY: plain queries that fill the times given.
    let filled = unsafe {
        GetSystemTimes(idle, kernel, user) != 0
            && GetProcessTimes(GetCurrentProcess(), made, ended, own_kernel, own_user) != 0
    };
    let [idle, kernel, user, _, _, own_kernel, own_user] =
        t.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
    filled.then(|| Times {
        at: Instant::now(),
        // The PC's kernel time has the idle time in it.
        pc: [idle, kernel + user],
        game: [own_user, own_kernel],
    })
}

/// How busy the processors were from `a` to `b`.
fn processors(a: &Times, b: &Times) -> String {
    let all = b.pc[1].saturating_sub(a.pc[1]).max(1) as f64;
    let idle = b.pc[0].saturating_sub(a.pc[0]) as f64;
    let ticks = b.at.duration_since(a.at).as_secs_f64().max(1e-3) * 1e7;
    let [user, system] = [0, 1].map(|i| b.game[i].saturating_sub(a.game[i]) as f64 / ticks);
    format!(
        "processors {:.0}% busy, the game on {:.1} of them ({system:.1} in the system)",
        100.0 * (1.0 - idle / all).clamp(0.0, 1.0),
        user + system,
    )
}

/// What NVML says of the card; `None` where the card has no such figure.
#[derive(Debug, Clone, Copy, Default)]
struct Reading {
    mhz: Option<u32>,
    milliwatts: Option<u32>,
    limit_milliwatts: Option<u32>,
    celsius: Option<u32>,
    /// Why the clock is not higher, NVML's bits.
    held: Option<u64>,
}

/// `nvmlClocksEventReasons` of a power limit: the software's cap and the
/// board's power brake.
const HELD_BY_POWER: u64 = 0x4 | 0x80;
/// Those of heat: the software's slowdown and the hardware's.
const HELD_BY_HEAT: u64 = 0x20 | 0x40;

/// A line's samples.
#[derive(Default)]
struct Sum {
    n: u32,
    busy: (f64, u32),
    mhz: (f64, u32),
    watts: (f64, u32),
    last: Reading,
    by_power: u32,
    by_heat: u32,
}

impl Sum {
    fn add(&mut self, busy: Option<f32>, card: Option<Reading>) {
        let add = |to: &mut (f64, u32), v: Option<f64>| {
            if let Some(v) = v {
                *to = (to.0 + v, to.1 + 1);
            }
        };
        self.n += 1;
        add(&mut self.busy, busy.map(f64::from));
        let Some(r) = card else { return };
        add(&mut self.mhz, r.mhz.map(f64::from));
        add(
            &mut self.watts,
            r.milliwatts.map(|mw| f64::from(mw) / 1000.0),
        );
        let held = r.held.unwrap_or(0);
        self.by_power += u32::from(held & HELD_BY_POWER != 0);
        self.by_heat += u32::from(held & HELD_BY_HEAT != 0);
        self.last = r;
    }

    fn said(&self) -> String {
        let mean = |(sum, n): (f64, u32)| (n > 0).then(|| sum / f64::from(n));
        let mut said = match mean(self.busy) {
            Some(busy) => format!("the card {busy:.0}% busy"),
            None => "the card's share busy not known".to_owned(),
        };
        if let Some(mhz) = mean(self.mhz) {
            let _ = write!(said, ", {mhz:.0} MHz");
        }
        if let Some(watts) = mean(self.watts) {
            let _ = write!(said, ", {watts:.0} W");
            if let Some(limit) = self.last.limit_milliwatts {
                let _ = write!(said, " of {}", limit / 1000);
            }
        }
        if let Some(celsius) = self.last.celsius {
            let _ = write!(said, ", {celsius} C");
        }
        if self.last.held.is_some() {
            let share = |n: u32| 100 * n / self.n.max(1);
            let _ = write!(
                said,
                ", its clock held by the power limit {}% of the time, by heat {}%",
                share(self.by_power),
                share(self.by_heat),
            );
        }
        said
    }
}

type Device = *mut c_void;
type Ask<T> = unsafe extern "C" fn(Device, *mut T) -> i32;
type AskOf = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;

/// NVML and the first card of it. The library stays loaded.
struct Card {
    device: Device,
    clock: Option<AskOf>,
    temperature: Option<AskOf>,
    power: Option<Ask<u32>>,
    limit: Option<Ask<u32>>,
    held: Option<Ask<u64>>,
}

impl Card {
    fn open() -> Option<Card> {
        use windows_sys::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        };
        // SAFETY: a terminated name, looked for in the system's folder only.
        let module = unsafe {
            LoadLibraryExW(
                windows_sys::w!("nvml.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        // SAFETY: a loaded module and terminated names.
        let find = |name: &std::ffi::CStr| unsafe { GetProcAddress(module, name.as_ptr().cast()) };
        let init = find(c"nvmlInit_v2")?;
        let by_index = find(c"nvmlDeviceGetHandleByIndex_v2")?;
        // SAFETY: NVML's functions of these names, with the signatures of
        // its reference.
        let (init, by_index) = unsafe {
            (
                std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn() -> i32,
                >(init),
                std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn(u32, *mut Device) -> i32,
                >(by_index),
            )
        };
        let mut device: Device = std::ptr::null_mut();
        // SAFETY: the library's start, then its first card into our handle.
        if unsafe { init() != 0 || by_index(0, &mut device) != 0 } {
            return None;
        }
        // SAFETY: as above; `Option` of a function pointer keeps its size.
        unsafe {
            Some(Card {
                device,
                clock: std::mem::transmute::<
                    Option<unsafe extern "system" fn() -> isize>,
                    Option<AskOf>,
                >(find(c"nvmlDeviceGetClockInfo")),
                temperature: std::mem::transmute::<
                    Option<unsafe extern "system" fn() -> isize>,
                    Option<AskOf>,
                >(find(c"nvmlDeviceGetTemperature")),
                power: std::mem::transmute::<
                    Option<unsafe extern "system" fn() -> isize>,
                    Option<Ask<u32>>,
                >(find(c"nvmlDeviceGetPowerUsage")),
                limit: std::mem::transmute::<
                    Option<unsafe extern "system" fn() -> isize>,
                    Option<Ask<u32>>,
                >(find(c"nvmlDeviceGetEnforcedPowerLimit")),
                held: std::mem::transmute::<
                    Option<unsafe extern "system" fn() -> isize>,
                    Option<Ask<u64>>,
                >(find(c"nvmlDeviceGetCurrentClocksEventReasons")),
            })
        }
    }

    fn read(&self) -> Reading {
        fn ask<T: Default>(device: Device, f: Option<Ask<T>>) -> Option<T> {
            let mut v = T::default();
            // SAFETY: NVML's query of the card it gave, into our value.
            (unsafe { f?(device, &mut v) } == 0).then_some(v)
        }
        // The first of its kinds: the graphics clock, the chip's sensor.
        let of = |f: Option<AskOf>| {
            let mut v = 0;
            // SAFETY: as above.
            (unsafe { f?(self.device, 0, &mut v) } == 0).then_some(v)
        };
        Reading {
            mhz: of(self.clock),
            milliwatts: ask(self.device, self.power),
            limit_milliwatts: ask(self.device, self.limit),
            celsius: of(self.temperature),
            held: ask(self.device, self.held),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_samples_become_means() {
        let mut sum = Sum::default();
        for i in 0..10 {
            let card = Reading {
                mhz: Some(2000 + i * 20),
                milliwatts: Some(150_000),
                limit_milliwatts: Some(160_000),
                celsius: Some(80),
                held: Some(if i < 4 { 0x4 } else { 0x20 }),
            };
            sum.add(Some(90.0 + i as f32), Some(card));
        }
        assert_eq!(
            sum.said(),
            "the card 94% busy, 2090 MHz, 150 W of 160, 80 C, its clock held by the power limit \
             40% of the time, by heat 60%"
        );
        let mut other = Sum::default();
        other.add(None, None);
        assert_eq!(other.said(), "the card's share busy not known");
    }

    #[test]
    fn the_processors_are_of_the_time_between() {
        let at = Instant::now();
        let a = Times {
            at,
            pc: [0, 0],
            game: [0, 0],
        };
        let b = Times {
            at: at + Duration::from_secs(1),
            pc: [120_000_000, 240_000_000],
            game: [80_000_000, 20_000_000],
        };
        assert_eq!(
            processors(&a, &b),
            "processors 50% busy, the game on 10.0 of them (2.0 in the system)"
        );
    }

    /// The system's own figures; the card's where there is one.
    #[test]
    fn this_pc_answers() {
        assert!(times().is_some());
        let said = memory();
        assert!(
            said.starts_with("RAM ") && !said.contains("of 0.0 free"),
            "{said}"
        );
        if let Some(card) = Card::open() {
            println!("{said}; {:?}", card.read());
        }
    }
}
