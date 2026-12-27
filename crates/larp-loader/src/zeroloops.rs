//! The title's zeroing loops, in instructions every processor has
//! (`LARP_ZERO_LOOPS`, on; 0 leaves them as they are).
//!
//! The title clears memory with `clzero`, which only AMD's processors have:
//!
//! ```text
//! top: clzero             ; the 64-byte line at rax
//!      add rax, 40h
//!      cmp rax, limit
//!      jb  top
//! ```
//!
//! On another processor each loop raised an exception and
//! [`crate::console_insn`] did its work, asking Windows first whether the
//! memory may be written. It remembers the answer for 4,096 loops, and in the
//! title's large heap that question takes some 25 ms, on the render thread:
//! about one frame in fifteen came 25 ms late, whatever was in it (run 38,
//! 2026-12-23, build b99f876b: the thread stood in that question in all nine
//! late frames of play sampled by [`crate::late_frames`], in none of the
//! ordinary ones).
//!
//! Here each such loop of an image jumps to one of ours that stores zeros.
//! It is placed as the image is mapped, before any of its code runs. A line
//! that may not be written faults as any other write of the title's, so
//! whoever watches memory by its protection sees it. Nothing is done where
//! the processor has `clzero`. What is not such a loop is still emulated.
//!
//! The idea of replacing the loops is larp-more-better 0.8.1's
//! (`console_insn.rs`, GPL-3.0-or-later), which does it at a loop's first
//! exception.

use larp_pe::ImageInfo;

/// The loop's bytes: `clzero`, `add rax, 40h`, a `cmp` of three bytes and
/// `jb` back to its start.
const LOOP: usize = 12;
const HEAD: [u8; 7] = [0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40];
const TAIL: [u8; 2] = [0x72, 0xf4];
/// Room for one of ours.
const SLOT: usize = 80;
const PAGE: usize = 0x1000;
/// `IMAGE_SCN_MEM_EXECUTE`.
const EXECUTE: u32 = 0x2000_0000;

/// Where `code` has the loop.
fn loops(code: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut from = 0;
    // (By its first byte, which the search for is quick.)
    while let Some(at) = code[from..].iter().position(|&b| b == HEAD[0]) {
        let at = from + at;
        from = at + 1;
        if let Some(bytes) = code.get(at..at + LOOP)
            && bytes[..7] == HEAD
            && bytes[10..] == TAIL
            && compares_rax([bytes[7], bytes[8], bytes[9]])
        {
            found.push(at);
        }
    }
    found
}

/// Whether `cmp` compares rax with another general register but rsp, in
/// that order: `cmp rax, r` in either of its two encodings.
fn compares_rax(cmp: [u8; 3]) -> bool {
    let [rex, op, modrm] = cmp;
    let (high, reg, rm) = (rex & 0x05, modrm >> 3 & 7, modrm & 7);
    let other = match (op, high) {
        // cmp r/m64, r64: rax is r/m, the other may have REX.R.
        (0x39, 0 | 4) if rm == 0 => reg + 2 * high,
        // cmp r64, r/m64: rax is r64, the other may have REX.B.
        (0x3b, 0 | 1) if reg == 0 => rm + 8 * high,
        _ => return false,
    };
    rex & 0xfa == 0x48 && modrm >> 6 == 3 && other != 0 && other != 4
}

/// `jmp` from `at` to `to`.
fn jump(at: usize, to: usize) -> Option<[u8; 5]> {
    let [a, b, c, d] = i32::try_from(to as i64 - (at as i64 + 5))
        .ok()?
        .to_le_bytes();
    Some([0xe9, a, b, c, d])
}

/// Our loop at `ours`, for the one at `at` with this `cmp`: every register
/// and flag as the title's leaves them.
fn stores(at: usize, ours: usize, cmp: [u8; 3]) -> Option<Vec<u8>> {
    let mut code = vec![
        0x51, // push rcx
        0x52, // push rdx
        0x48, 0x89, 0xc1, // mov rcx, rax
        0x48, 0x83, 0xe1, 0xc0, // and rcx, -40h: the line's start
        0x31, 0xd2, // xor edx, edx
    ];
    for word in 0..8 {
        code.extend([0x48, 0x89, 0x51, word * 8]); // mov [rcx + 8 * word], rdx
    }
    code.extend([
        0x5a, // pop rdx
        0x59, // pop rcx
        0x48, 0x83, 0xc0, 0x40, // add rax, 40h
    ]);
    code.extend(cmp);
    let back = i8::try_from(-(code.len() as i64 + 2)).ok()?;
    code.extend([0x72, back as u8]); // jb to the start
    code.extend(jump(ours + code.len(), at + LOOP)?);
    (code.len() <= SLOT).then_some(code)
}

/// Whether this processor has `clzero`.
fn has_clzero() -> bool {
    use std::arch::x86_64::__cpuid;
    __cpuid(0x8000_0000).eax >= 0x8000_0008 && __cpuid(0x8000_0008).ebx & 1 != 0
}

/// Replaces the loops of the image `file` (its bytes on disk) mapped at
/// `base`. Said in a line where it has any.
///
/// # Safety
/// `base` is where that image is mapped, and none of its code runs yet.
pub(crate) unsafe fn replace(name: &str, info: &ImageInfo, file: &[u8], base: usize) {
    if has_clzero() || std::env::var("LARP_ZERO_LOOPS").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let mut sites = Vec::new();
    for s in &info.sections {
        let len = s.file_size.min(s.virtual_size) as usize;
        let from = s.file_offset as usize;
        if s.characteristics & EXECUTE != 0
            && let Some(code) = file.get(from..from + len)
        {
            sites.extend(loops(code).iter().map(|at| base + s.rva as usize + at));
        }
    }
    if sites.is_empty() {
        return;
    }
    // SAFETY: as this function's contract; the sites hold the loop's bytes.
    match unsafe { place(&sites) } {
        Ok(()) => tracing::info!(
            image = name,
            loops = sites.len(),
            "zeroing loops: plain stores in place of clzero, which this processor lacks (LARP_ZERO_LOOPS=0 to emulate it)"
        ),
        Err(e) => tracing::warn!(
            image = name,
            "zeroing loops: left as they are, emulated: {e}"
        ),
    }
}

/// # Safety
/// Each of `sites` is a loop [`loops`] found, in mapped code that does not
/// run yet.
unsafe fn place(sites: &[usize]) -> anyhow::Result<()> {
    use anyhow::Context;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    for some in sites.chunks(PAGE / SLOT) {
        let page = crate::tls::near(some[0], 0)?;
        let ours = |i: usize| page as usize + i * SLOT;
        let mut jumps = Vec::new();
        for (i, &at) in some.iter().enumerate() {
            // SAFETY: the loop's bytes, by contract.
            let was = unsafe { (at as *const [u8; LOOP]).read_unaligned() };
            let code = stores(at, ours(i), [was[7], was[8], was[9]]).context("out of reach")?;
            // SAFETY: a slot of the page just made, `SLOT` long.
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), ours(i) as *mut u8, code.len());
            }
            let mut new = [0x90; LOOP];
            new[..5].copy_from_slice(&jump(at, ours(i)).context("out of reach")?);
            jumps.push((at, was, new));
        }
        let mut before = 0;
        // SAFETY: our page.
        let ready = unsafe {
            FlushInstructionCache(GetCurrentProcess(), page.cast(), PAGE);
            VirtualProtect(page.cast(), PAGE, PAGE_EXECUTE_READ, &mut before)
        };
        if ready == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        for (at, was, new) in jumps {
            // SAFETY: by contract, and the bytes are compared.
            unsafe { crate::patch(at, &was, &new) }?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};

    fn looped(cmp: [u8; 3]) -> Vec<u8> {
        [&HEAD[..], &cmp, &TAIL].concat()
    }

    #[test]
    fn the_loop_is_found_and_nothing_like_it() {
        // cmp rax, r10 / r9 / rdx, as build b99f876b has them.
        for cmp in [[0x4c, 0x39, 0xd0], [0x4c, 0x39, 0xc8], [0x48, 0x39, 0xd0]] {
            let code = [vec![0x0f, 0x1f, 0x00], looped(cmp), vec![0xc3]].concat();
            assert_eq!(loops(&code), [3]);
            assert!(loops(&code[..14]).is_empty(), "cut short");
        }
        assert!(compares_rax([0x49, 0x3b, 0xc2]), "cmp rax, r10");
        for no in [
            [0x48, 0x39, 0xc0], // cmp rax, rax
            [0x48, 0x39, 0xe0], // cmp rax, rsp
            [0x48, 0x39, 0xc2], // cmp rdx, rax
            [0x49, 0x39, 0xd0], // cmp r8, rdx
            [0x48, 0x39, 0x10], // cmp [rax], rdx
            [0x48, 0x3b, 0x02], // cmp rax, [rdx]
            [0x48, 0x89, 0xd0], // mov rax, rdx
        ] {
            assert!(!compares_rax(no), "{no:x?}");
        }
        assert!(compares_rax([0x4c, 0x39, 0xe0]), "cmp rax, r12");
    }

    /// Runs the replaced loop on real memory: it zeroes what the title's
    /// would, and leaves the registers as they were.
    #[test]
    fn ours_zeroes_the_same_lines_and_keeps_the_registers() {
        for (cmp, load) in [
            ([0x48, 0x39, 0xd0], [0x90, 0x90, 0x90]), // cmp rax, rdx
            ([0x4c, 0x39, 0xd0], [0x49, 0x89, 0xd2]), // mov r10, rdx; cmp rax, r10
        ] {
            // fn(rcx: from, rdx: limit, r8: out [rax, rcx, rdx, carry])
            let code = [
                vec![0x48, 0x89, 0xc8], // mov rax, rcx
                load.to_vec(),
                looped(cmp),
                vec![0x49, 0x89, 0x00],                   // mov [r8], rax
                vec![0x49, 0x89, 0x48, 0x08],             // mov [r8 + 8], rcx
                vec![0x49, 0x89, 0x50, 0x10],             // mov [r8 + 10h], rdx
                vec![0x41, 0x0f, 0x92, 0x40, 0x18, 0xc3], // setb [r8 + 18h]; ret
            ]
            .concat();
            let page = crate::tls::near(place as *const () as usize, 0).unwrap();
            let mut old = 0;
            // SAFETY: our page, written before it runs.
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
                VirtualProtect(page.cast(), PAGE, PAGE_EXECUTE_READ, &mut old);
                place(&[page as usize + loops(&code)[0]]).unwrap();
            }
            // SAFETY: the code above.
            let run = unsafe {
                std::mem::transmute::<*mut u8, extern "system" fn(u64, u64, *mut u64)>(page)
            };
            let mut memory = vec![0xffu8; 0x4000];
            let first = memory.as_ptr() as u64;
            let line = first.next_multiple_of(64) + 128;
            // (from, limit): whole lines, one line, a start within a line.
            for (from, limit) in [(0, 0x39c0), (0, 1), (0, 0), (0x40, 0x100), (0x13, 0x100)] {
                memory.fill(0xff);
                let mut out = [0u64; 4];
                run(line + from, line + limit, out.as_mut_ptr());
                let mut rax = from;
                let mut zero = Vec::new();
                loop {
                    zero.push(rax & !63);
                    rax += 64;
                    if rax >= limit {
                        break;
                    }
                }
                assert_eq!(out, [line + rax, line + from, line + limit, 0]);
                for (i, &b) in memory.iter().enumerate() {
                    let at = (first + i as u64).wrapping_sub(line) as i64;
                    let zeroed = at >= 0 && zero.contains(&(at as u64 & !63));
                    assert_eq!(b == 0, zeroed, "{from:#x}..{limit:#x} at {at:#x}");
                }
            }
        }
    }
}
