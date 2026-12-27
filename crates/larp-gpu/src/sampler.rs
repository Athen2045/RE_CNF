//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)
//!
//! # The upscaler's level bias
//!
//! The title leaves a sampler's first level bias (word 11) at 0 and writes
//! `log2(render / output) - 1` into the second (word 12) for its material
//! samplers: textures as sharp as the output needs, not the smaller render
//! size. Without it they are blurry once upscaled. A `manual_mip_bias`
//! other than 0 takes the formula's place in the same word. (Found by VODKA,
//! `larp-gpu/src/sampler.rs` 0.9.2, GPL-3.0-or-later, from which the three
//! modes and their arithmetic here are; the values this title gives are said
//! in the log, [`note`].)
//!
//! `LARP_TEXTURE_SHARPNESS=off|soft|sharp`, the option `texture_sharpness`
//! (`larp_game::settings`): how much of it is used ([`Sharpness`]). Taken
//! once, with the first sampler: the title does not make its samplers again
//! for a change of ours.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// How much of the title's second level bias a sampler gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sharpness {
    /// None, as before this was read.
    Off,
    /// One level less and never above 0: what the output size calls for
    /// without the level the title adds for upscaling. Fine patterns shimmer
    /// less.
    Soft,
    /// As the title gives it.
    Sharp,
}

impl Sharpness {
    /// The mode of an option's number (`larp_game::settings`).
    fn of(number: u32) -> Self {
        match number {
            0 => Self::Off,
            1 => Self::Soft,
            _ => Self::Sharp,
        }
    }

    /// The level bias of a sampler with the title's two. Only a second one
    /// below 0 is the upscaler's; the console's field holds -2 to 31/16.
    fn bias(self, first: f32, second: f32) -> f32 {
        let taken = match self {
            _ if !second.is_finite() => 0.0,
            Self::Off => 0.0,
            // Taken off before the clamp: -2.585 (a third) is -1.585 here.
            Self::Soft if second < 0.0 => (second + 1.0).min(0.0),
            Self::Soft | Self::Sharp => second,
        };
        if taken == 0.0 {
            return first;
        }
        (first + taken.clamp(-2.0, 31.0 / 16.0))
            .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
    }
}

static ASKED: AtomicU32 = AtomicU32::new(2);

/// Asks for a mode by the option's number: 0 off, 1 soft, 2 sharp. Before
/// the title runs; nothing after its first sampler.
pub fn ask_sharpness(number: u32) {
    ASKED.store(number, Relaxed);
}

/// This run's mode.
fn sharpness() -> Sharpness {
    static MODE: OnceLock<Sharpness> = OnceLock::new();
    *MODE.get_or_init(|| Sharpness::of(ASKED.load(Relaxed)))
}

/// Says each second level bias the title gives once, at most 32 of them: a
/// new render scale brings another. The title makes few samplers, none for
/// a draw.
fn note(first: f32, second: f32, mode: Sharpness, bias: f32) {
    static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    if second == 0.0 {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() >= 32 || seen.contains(&second.to_bits()) {
        return;
    }
    seen.push(second.to_bits());
    tracing::info!(
        first,
        second,
        ?mode,
        bias,
        "samplers: the title gives a second level bias (texture_sharpness)"
    );
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    let mode = sharpness();
    let bias = mode.bias(f(11), f(12));
    note(f(11), f(12), mode, bias);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias,
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_bias_sharpens_by_mode() {
        // Performance (half), quality (two thirds), native.
        for (scale, sharp, soft) in [
            (0.5f32, -2.0, -1.0),
            (2.0 / 3.0, -1.585, -0.585),
            (1.0, -1.0, 0.0),
        ] {
            let second = scale.log2() - 1.0;
            assert!((Sharpness::Sharp.bias(0.0, second) - sharp).abs() < 1e-3);
            assert!((Sharpness::Soft.bias(0.0, second) - soft).abs() < 1e-3);
            assert_eq!(Sharpness::Off.bias(0.0, second), 0.0);
        }
        // A third of the output: past what the console's field holds.
        let third = (1.0f32 / 3.0).log2() - 1.0;
        assert_eq!(Sharpness::Sharp.bias(0.0, third), -2.0);
        assert!((Sharpness::Soft.bias(0.0, third) + 1.585).abs() < 1e-3);
    }

    #[test]
    fn a_sampler_without_a_second_bias_keeps_its_first() {
        for mode in [Sharpness::Off, Sharpness::Soft, Sharpness::Sharp] {
            assert_eq!(mode.bias(0.5, 0.0), 0.5);
            assert_eq!(mode.bias(0.5, f32::NAN), 0.5);
        }
        assert_eq!(Sharpness::Soft.bias(0.0, 0.5), 0.5);
    }
}
