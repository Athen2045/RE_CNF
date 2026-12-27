//! How strong the title's vibration is on the host's pad: the player's
//! strength (`controller_vibration`, the settings menu), and what a
//! PlayStation pad gets in place of the levels made for an Xbox pad's motors.
//!
//! The title gives most of its vibration one strength and splits it between
//! the two motors. The Xbox build's split runs the small motor alone up to
//! half strength; a DualShock 4's small motor is weak, so most of what
//! happens in the game was hardly felt there. The PS5 build's split runs the
//! large motor from a tenth. Its pad shake (hits, collisions) also runs both
//! motors where the Xbox build's runs the large one alone. While a PlayStation
//! pad is the one connected, the title's functions answer with the PS5's
//! levels (`apps/larp` `padfeel.rs` places them); an Xbox pad's are as they
//! were.
//!
//! The two curves are from larp-more-better 0.8.1 (`larp-loader`
//! `ps5_rumble.rs`, `gameinput/feel.rs`, GPL-3.0-or-later), which read them in
//! the PS5 build. Trigger motors, which a DualShock 4 has not, go into its
//! small motor at half their level: ours.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// A PlayStation pad is connected and no other kind (`sdl.rs`).
static PLAYSTATION: AtomicBool = AtomicBool::new(false);
/// The player's strength in percent.
static STRENGTH: AtomicU32 = AtomicU32::new(100);

pub fn playstation() -> bool {
    PLAYSTATION.load(Relaxed)
}

pub(super) fn set_playstation(on: bool) {
    if PLAYSTATION.swap(on, Relaxed) != on {
        tracing::info!(playstation = on, "host pads: vibration levels");
    }
}

/// The settings' strength, 1 as the title asks (0: none, 2 at most).
pub fn ask_strength(strength: f64) {
    STRENGTH.store((strength.clamp(0.0, 2.0) * 100.0).round() as u32, Relaxed);
}

/// `SDL_GamepadType` of the PS3, PS4 and PS5 pads.
pub(super) fn is_playstation(kind: i32) -> bool {
    (4..=6).contains(&kind)
}

fn unit(x: f32) -> f32 {
    // (a NaN becomes 0)
    x.max(0.0).min(1.0)
}

/// The PS5 build's split of one strength: (small motor, large motor).
pub fn split(strength: f32) -> (f32, f32) {
    let v = unit(strength);
    if v == 0.0 {
        (0.0, 0.0)
    } else if v < 0.1 {
        (v * 5.833_333_5 + 0.416_666_7, 0.0)
    } else {
        (if v < 0.9 { 0.0 } else { 1.0 }, v * 0.925 + 0.075)
    }
}

/// The PS5 build's pad shake: the level of both motors, of 256.
pub fn shake(intensity: f32) -> i32 {
    let v = unit(intensity);
    if v == 0.0 {
        0
    } else {
        (v * 254.0 + 1.0) as i32
    }
}

/// The host pad's motor speeds (low, high) for the title's four levels: low,
/// high, left trigger, right trigger.
pub(super) fn motors(levels: [f32; 4]) -> (u16, u16) {
    motors_at(levels, playstation(), STRENGTH.load(Relaxed))
}

fn motors_at(levels: [f32; 4], playstation: bool, percent: u32) -> (u16, u16) {
    let [low, mut high, left, right] = levels.map(unit);
    if playstation {
        high = high.max(left.max(right) * 0.5);
    }
    let speed = |level: f32| (unit(level * percent as f32 / 100.0) * f32::from(u16::MAX)) as u16;
    (speed(low), speed(high))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_large_motor_runs_from_a_tenth() {
        assert_eq!(split(0.0), (0.0, 0.0));
        assert_eq!(split(f32::NAN), (0.0, 0.0));
        let (small, large) = split(0.05);
        assert!((small - 0.708_333).abs() < 1e-4 && large == 0.0);
        let (small, large) = split(0.3);
        assert!(small == 0.0 && (large - 0.3525).abs() < 1e-5);
        assert_eq!(split(2.0).0, 1.0);
        assert!((split(2.0).1 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_shake_runs_from_nothing_to_full() {
        assert_eq!(
            [0.0, 0.02, 0.5, 2.0, f32::NAN].map(shake),
            [0, 6, 128, 255, 0]
        );
    }

    #[test]
    fn only_a_playstation_pad_gets_the_triggers_in_its_motor() {
        let asked = [0.5, 0.1, 0.0, 0.8];
        assert_eq!(motors_at(asked, false, 100), (32767, 6553));
        assert_eq!(motors_at(asked, true, 100), (32767, 26214));
        assert_eq!(motors_at(asked, false, 200), (65535, 13107));
        assert_eq!(motors_at(asked, true, 0), (0, 0));
    }

    #[test]
    fn the_playstation_kinds() {
        assert!([4, 5, 6].into_iter().all(is_playstation));
        assert!([0, 1, 2, 3, 7].into_iter().all(|k| !is_playstation(k)));
    }
}
