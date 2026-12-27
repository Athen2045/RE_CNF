//! Another thread's calls, from a copy of its stack.
//!
//! [`crate::crash`] unwinds with Windows' `RtlVirtualUnwind`, which reads the
//! stack through whatever the registers hold. For a thread stopped anywhere
//! that can be nothing: in the title's code, in a function's last
//! instructions, a frame register holds something else already, and the read
//! faulted and ended the game (run 38, 2026-12-23, from the late frames'
//! thread). So the stack is copied while the thread is stopped and read here,
//! by the images' unwind tables, never outside the copy. That also takes none
//! of Windows' locks while a thread is stopped that may hold them.
//!
//! The tables are the images' own memory, and a library can be unloaded while
//! they are read: that ended the game too (run 40's day, 2026-12-23). So each
//! image is held loaded while a walk is in it ([`Images`]).

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, RtlLookupFunctionEntry};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
};

/// `RUNTIME_FUNCTION`: a function's begin, its end and its unwind table.
type Entry = [u32; 3];

const RSP: usize = 4;
/// Unwind tables chained to one another at most.
const CHAINED: usize = 32;

/// The images a walk has met, each held loaded until it ends.
struct Images(Vec<HMODULE>);

impl Images {
    /// The loaded image `at` lies in, held. None for memory of no image: code
    /// made at run time, or a library that is gone or going.
    fn hold(&mut self, at: u64) -> Option<u64> {
        let mut image = std::ptr::null_mut();
        // SAFETY: the address is only looked up; the image gets a reference.
        let found = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                at as *const u16,
                &mut image,
            )
        };
        if found == 0 || image.is_null() {
            return None;
        }
        self.0.push(image);
        Some(image as u64)
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        for &image in &self.0 {
            // SAFETY: the reference `hold` took.
            unsafe { FreeLibrary(image) };
        }
    }
}

/// The calls a thread is in, the innermost first, `most` at most: from its
/// registers and `stack`, the words from its rsp on.
pub(crate) fn calls(context: &CONTEXT, stack: &[u64], most: usize) -> Vec<u64> {
    let c = context;
    // By their numbers in the encoding.
    let mut registers = [
        c.Rax, c.Rcx, c.Rdx, c.Rbx, c.Rsp, c.Rbp, c.Rsi, c.Rdi, c.R8, c.R9, c.R10, c.R11, c.R12,
        c.R13, c.R14, c.R15,
    ];
    let from = c.Rsp;
    let read = |at: u64| {
        let offset = at.checked_sub(from).filter(|o| o % 8 == 0)?;
        stack.get((offset / 8) as usize).copied()
    };
    let mut rip = c.Rip;
    let mut calls = vec![rip];
    let mut images = Images(Vec::with_capacity(most));
    while calls.len() < most {
        let below = registers[RSP];
        match caller(rip, &mut registers, &read, &mut images) {
            Some(next) if next != 0 && registers[RSP] > below => rip = next,
            _ => break,
        }
        calls.push(rip);
    }
    calls
}

/// Where the function `rip` is in was called from, `registers` then as they
/// were there. None where the stack at hand does not say, or `rip` is in no
/// loaded image.
fn caller(
    rip: u64,
    registers: &mut [u64; 16],
    read: &dyn Fn(u64) -> Option<u64>,
    images: &mut Images,
) -> Option<u64> {
    images.hold(rip)?;
    let mut image = 0;
    // SAFETY: looks up the function table entry covering `rip`, if any, in
    // an image held loaded.
    let entry = unsafe { RtlLookupFunctionEntry(rip, &mut image, std::ptr::null_mut()) };
    // (A function without an entry has only its return address there.)
    if !entry.is_null() {
        // SAFETY: an entry of a mapped image's table.
        let mut function = unsafe { entry.cast::<Entry>().read_unaligned() };
        // How far into its prologue it is; past it in one it is a part of.
        let mut into = (rip - image) as u32 - function[0];
        for _ in 0..CHAINED {
            // SAFETY: an unwind table of the image: its version and flags,
            // the prologue's length, the count of codes, the frame register
            // and its offset, then the codes.
            let (table, codes) = unsafe {
                let at = (image + u64::from(function[2] & !3)) as *const u8;
                let table = at.cast::<[u8; 4]>().read_unaligned();
                let count = usize::from(table[2]).next_multiple_of(2);
                // (And the entry of the function it is a part of.)
                let words = std::slice::from_raw_parts(at.add(4).cast::<u16>(), count);
                (table, words)
            };
            let used = &codes[..usize::from(table[2])];
            if let Some(rip) = undo(table, used, into, registers, read)? {
                return Some(rip);
            }
            if table[0] >> 3 & 4 == 0 {
                break;
            }
            // SAFETY: the table says that entry follows its codes.
            function = unsafe {
                codes
                    .as_ptr()
                    .add(codes.len())
                    .cast::<Entry>()
                    .read_unaligned()
            };
            into = u32::MAX;
        }
    }
    let to = read(registers[RSP])?;
    registers[RSP] += 8;
    Some(to)
}

/// Undoes what the prologue with these `codes` has done `into` bytes from
/// its function's start. `Some(rip)`: the processor called this one (an
/// exception), from there.
fn undo(
    table: [u8; 4],
    codes: &[u16],
    into: u32,
    registers: &mut [u64; 16],
    read: &dyn Fn(u64) -> Option<u64>,
) -> Option<Option<u64>> {
    let (frame, frame_offset) = (usize::from(table[3] & 15), u64::from(table[3] >> 4) * 16);
    let split = |code: u16| {
        (
            u32::from(code & 0xff),
            code >> 8 & 15,
            usize::from(code >> 12),
        )
    };
    // What saves count from: the frame register once it is set, else rsp.
    let set = |&code: &u16| split(code).1 == 3 && split(code).0 <= into;
    let base = if frame != 0 && codes.iter().any(set) {
        registers[frame].wrapping_sub(frame_offset)
    } else {
        registers[RSP]
    };
    let mut i = 0;
    while let Some(&code) = codes.get(i) {
        let (offset, op, info) = split(code);
        let word = |n: usize| codes.get(i + n).map(|&w| u64::from(w));
        let done = offset <= into;
        i += match op {
            // push of a register
            0 => {
                if done {
                    registers[info] = read(registers[RSP])?;
                    registers[RSP] += 8;
                }
                1
            }
            // sub rsp, large
            1 => {
                let size = match info {
                    0 => word(1)? * 8,
                    _ => word(1)? | word(2)? << 16,
                };
                if done {
                    registers[RSP] = registers[RSP].wrapping_add(size);
                }
                if info == 0 { 2 } else { 3 }
            }
            // sub rsp, small
            2 => {
                if done {
                    registers[RSP] = registers[RSP].wrapping_add(info as u64 * 8 + 8);
                }
                1
            }
            // the frame register set from rsp
            3 => {
                if done {
                    registers[RSP] = registers[frame].wrapping_sub(frame_offset);
                }
                1
            }
            // a register saved
            4 | 5 => {
                let at = match op {
                    4 => word(1)? * 8,
                    _ => word(1)? | word(2)? << 16,
                };
                if done {
                    registers[info] = read(base.wrapping_add(at))?;
                }
                if op == 4 { 2 } else { 3 }
            }
            // where an epilogue is (version 2)
            6 => 1,
            7 => 2,
            // an XMM register saved
            8 => 2,
            9 => 3,
            // a frame the processor pushed, with an error code or without
            10 => {
                let at = registers[RSP] + info as u64 * 8;
                registers[RSP] = read(at + 24)?;
                return Some(Some(read(at)?));
            }
            _ => return None,
        };
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Threads that stand still are unwound as Windows does it.
    #[test]
    fn standing_threads_are_in_the_calls_windows_says() {
        let (tell, told) = mpsc::channel::<u32>();
        let stands: [fn(); 4] = [
            || std::thread::sleep(Duration::from_secs(60)),
            || {
                let (_keep, never) = mpsc::channel::<()>();
                let _ = never.recv();
            },
            || {
                let pair = (std::sync::Mutex::new(()), std::sync::Condvar::new());
                let _held = pair.1.wait(pair.0.lock().unwrap());
            },
            // Through a sort's calls of ours.
            || {
                [3, 1, 2].sort_by(|a: &i32, b| {
                    std::thread::sleep(Duration::from_secs(60));
                    a.cmp(b)
                })
            },
        ];
        for stand in stands {
            let tell = tell.clone();
            std::thread::spawn(move || {
                // SAFETY: no arguments.
                let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
                tell.send(me).unwrap();
                stand();
            });
            let id = told.recv().unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let thread = crate::stacks::open(id).unwrap();
            let (ours, _) = crate::stacks::frames_of(thread);
            let windows = crate::stacks::frames_by_windows(thread);
            assert!(windows.len() > 5, "{windows:x?}");
            assert_eq!(ours, windows);
        }
    }

    /// Every function of an image (`LARP_TEST_IMAGE`, a prepared copy in the
    /// cache), stopped at its start, in its prologue, in its middle and at its
    /// last byte with registers that say nothing: the walk ends.
    #[test]
    #[ignore = "needs a title's prepared image (LARP_TEST_IMAGE)"]
    fn a_titles_functions_with_nonsense_in_the_registers() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::LoadLibraryExW;
        let path = std::env::var_os("LARP_TEST_IMAGE").unwrap();
        let wide: Vec<u16> = path.encode_wide().chain(Some(0)).collect();
        // SAFETY: a prepared image: no entry point, no imports.
        let base = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0) } as u64;
        assert_ne!(base, 0);
        // SAFETY: a mapped image's headers, and the table they name.
        let table = unsafe {
            let word = |rva: u64| ((base + rva) as *const u32).read_unaligned();
            let pe = u64::from(word(0x3c));
            let (at, len) = (word(pe + 24 + 112 + 24), word(pe + 24 + 112 + 28));
            std::slice::from_raw_parts((base + u64::from(at)) as *const Entry, len as usize / 12)
        };
        // SAFETY: a CONTEXT is plain data.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        let (mut walks, mut deep) = (0u64, 0u64);
        for (i, f) in table.iter().enumerate().filter(|(_, f)| f[1] > f[0]) {
            let noise = (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            for at in [
                f[0],
                f[0] + 5.min(f[1] - f[0] - 1),
                f[0].midpoint(f[1]),
                f[1] - 1,
            ] {
                c.Rip = base + u64::from(at);
                c.Rsp = 0x7_0000;
                // Near the stack, in another place, or nowhere.
                for frame in [0x7_0000 + (noise & 0xff8), noise, 0x26b] {
                    (c.Rbp, c.Rbx, c.Rsi, c.Rdi) = (frame, frame, frame, frame);
                    (c.R11, c.R13, c.R14, c.Rax) = (frame, frame, frame, frame);
                    let stack = [base + u64::from(table[(noise % 9973) as usize][0]) + 1; 512];
                    let got = calls(&c, &stack, 40).len();
                    assert!((1..=40).contains(&got));
                    walks += 1;
                    deep += u64::from(got > 1);
                }
            }
        }
        println!(
            "{} functions, {walks} walks, {deep} past the first call",
            table.len()
        );
        assert!(deep > 0);
    }

    /// Code of no image is not looked up: one call, and no fault.
    #[test]
    fn memory_of_no_image_ends_the_walk() {
        // SAFETY: a CONTEXT is plain data.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        let heap = vec![0u8; 4096];
        for rip in [heap.as_ptr() as u64, 0x10, 0x7ffd_6fcc_4f9c, u64::MAX] {
            c.Rip = rip;
            c.Rsp = 0x1000;
            assert_eq!(calls(&c, &[caller as *const () as u64; 8], 40), [rip]);
        }
    }

    /// A library is unloaded again and again while walks go through it.
    #[test]
    fn a_library_going_away_is_walked_safely() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
        static AT: AtomicU64 = AtomicU64::new(0);
        static DONE: AtomicBool = AtomicBool::new(false);
        let turning = std::thread::spawn(|| {
            for _ in 0..300 {
                // SAFETY: a library of Windows' nothing else here uses.
                unsafe {
                    let library = LoadLibraryA(c"winmm.dll".as_ptr().cast());
                    let at = GetProcAddress(library, c"timeGetTime".as_ptr().cast());
                    AT.store(at.unwrap() as usize as u64, Ordering::Relaxed);
                    std::thread::yield_now();
                    FreeLibrary(library);
                }
            }
            DONE.store(true, Ordering::Relaxed);
        });
        // SAFETY: a CONTEXT is plain data.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        while !DONE.load(Ordering::Relaxed) {
            c.Rip = AT.load(Ordering::Relaxed) + 8;
            c.Rsp = 0x1000;
            assert!(!calls(&c, &[c.Rip; 64], 40).is_empty());
        }
        turning.join().unwrap();
    }

    /// Registers and a stack that say nothing end the walk, no more.
    #[test]
    fn nonsense_is_not_followed() {
        // SAFETY: a CONTEXT is plain data.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        let here = caller as *const () as u64;
        for k in 0..2000u64 {
            c.Rip = here + k;
            c.Rsp = 0x1000;
            c.Rbp = u64::MAX - k;
            assert!(calls(&c, &[here + k * 3, 7, 0], 40).len() <= 4);
            assert_eq!(calls(&c, &[], 40).len(), 1);
        }
    }
}
