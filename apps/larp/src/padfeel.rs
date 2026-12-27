//! The title's pad vibration with the PS5 build's motor levels while a
//! PlayStation pad is the one connected (`larp_hle` `gameinput::feel`, which
//! has the levels and why): the title's split of one strength between the two
//! motors, and its pad shake. With any other pad both are the title's own.
//! `LARP_PS5_RUMBLE=0` leaves the title's own for every pad.
//!
//! From larp-more-better 0.8.1 (`larp-loader` `ps5_rumble.rs`, `larp-hle`
//! `gameinput/feel.rs`, GPL-3.0-or-later), which hooks one of the split's two
//! callers; here the split itself.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Acquire};

use larp_game::hooks::PadFeel;
use larp_hle::modules::gameinput::feel;

type Split = extern "system" fn(*mut u8, f32);
type Shake = extern "system" fn(i32, f32, i32) -> usize;
type Submit = extern "system" fn(usize, i32, i32, i32, i32, i32) -> usize;

static LIVE: OnceLock<(&'static PadFeel, usize)> = OnceLock::new();
static SPLIT: AtomicUsize = AtomicUsize::new(0);
static SHAKE: AtomicUsize = AtomicUsize::new(0);

extern "system" fn split(levels: *mut u8, strength: f32) {
    if feel::playstation() {
        let (small, large) = feel::split(strength);
        // SAFETY: the title's object; its own function writes these two.
        unsafe {
            levels.add(0x10).cast::<f32>().write_unaligned(small);
            levels.add(0x14).cast::<f32>().write_unaligned(large);
        }
        return;
    }
    // SAFETY: stored by the detour before this could be reached.
    let original: Split = unsafe { std::mem::transmute(SPLIT.load(Acquire)) };
    original(levels, strength);
}

extern "system" fn shake(ms: i32, intensity: f32, delay: i32) -> usize {
    if feel::playstation()
        && let Some((title, base)) = LIVE.get()
    {
        // SAFETY: the title's constant in its mapped image, and its function,
        // whose first bytes were compared.
        let (scale, submit): (f32, Submit) = unsafe {
            (
                ((base + title.shake_scale) as *const f32).read_volatile(),
                std::mem::transmute::<usize, Submit>(base + title.submit),
            )
        };
        let level = feel::shake(intensity * scale);
        return submit(base + title.manager, ms, level, ms, level, delay);
    }
    // SAFETY: stored by the detour before this could be reached.
    let original: Shake = unsafe { std::mem::transmute(SHAKE.load(Acquire)) };
    original(ms, intensity, delay)
}

/// Places both. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(title) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.pad_feel.as_ref()) else {
        return;
    };
    if std::env::var("LARP_PS5_RUMBLE").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("pad vibration: the title's own levels (LARP_PS5_RUMBLE=0)");
        return;
    }
    let starts = title.submit_starts;
    // SAFETY: code of this exact image, mapped at `base`.
    let code =
        unsafe { std::slice::from_raw_parts((base + title.submit) as *const u8, starts.len()) };
    if code != starts || LIVE.set((title, base)).is_err() {
        tracing::warn!("pad vibration: the title's shake is not the build's; its own levels stay");
        return;
    }
    let hooks = [
        ("split", &title.split, split as Split as usize, &SPLIT),
        ("shake", &title.shake, shake as Shake as usize, &SHAKE),
    ];
    for (what, f, hook, original) in hooks {
        // SAFETY: the table is for this exact image and no title code runs yet.
        match unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: pad {what} at title+{:#x}", f.rva),
            Err(e) => tracing::warn!("hook: pad {what} at title+{:#x} not placed: {e}", f.rva),
        }
    }
}
