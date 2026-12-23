//! CPU convolution of mono 1024-frame blocks with a partitioned
//! frequency-domain impulse response (`super`: the title's reverbs).
//!
//! It runs on the title's mixer thread, which has little time to spare: in
//! fast driving some 85-90% of it was in use, up to a sixth of that in here
//! (runs 47 and 48, 2026-12-23), and a mixer that comes late is heard. So the
//! spectra lie with their real and imaginary parts apart, for loops the
//! compiler makes vectors of, the transforms are of half the size, as the
//! samples are real, and spectra of silence are not multiplied. The same code
//! is built twice: for AVX2 with FMA, and for a processor without.

use std::sync::OnceLock;

/// Frames in one block.
pub const BLOCK: usize = 1024;
/// The transform's size, and the floats in one impulse response
/// partition (bins 0..1024, interleaved re/im).
const N: usize = 2 * BLOCK;
/// The first word of a trailing partition that is not response.
const MARKER: u32 = 0xFFFF_ACE1;
/// A block with no sample above this is silence: 400 dB below full scale,
/// and far above the numbers so small that a processor is slow with them.
const SILENT: f32 = 1e-20;

/// 1024 numbers, the real parts and the imaginary apart.
#[derive(Clone)]
#[repr(C, align(64))]
struct Spectrum {
    re: [f32; BLOCK],
    im: [f32; BLOCK],
}

impl Spectrum {
    const ZERO: Spectrum = Spectrum {
        re: [0.0; BLOCK],
        im: [0.0; BLOCK],
    };
}

/// The passes of a 1024-point transform, four points at a time.
const PASSES: usize = 5;

/// For each pass the powers 1 to 3 of its twiddles, e^(-2πi p/n) for p in
/// 0..n/4, and e^(-2πi k/N) for k in 0..1024.
struct Tables {
    passes: [[[Vec<f32>; 2]; 3]; PASSES],
    halves: Spectrum,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let turn = |k: usize, n: usize| {
            let (sin, cos) = (-2.0 * std::f64::consts::PI * k as f64 / n as f64).sin_cos();
            (cos as f32, sin as f32)
        };
        let mut halves = Spectrum::ZERO;
        for k in 0..BLOCK {
            (halves.re[k], halves.im[k]) = turn(k, N);
        }
        Tables {
            passes: std::array::from_fn(|pass| {
                let n = BLOCK >> (2 * pass);
                std::array::from_fn(|power| {
                    let of = |p: usize| turn(p * (power + 1), n);
                    [
                        (0..n / 4).map(|p| of(p).0).collect(),
                        (0..n / 4).map(|p| of(p).1).collect(),
                    ]
                })
            }),
            halves,
        }
    })
}

/// `a * b + c`; in one step where the processor has it, which the caller's
/// build says.
#[inline(always)]
fn add_product<const FMA: bool>(a: f32, b: f32, c: f32) -> f32 {
    if FMA { a.mul_add(b, c) } else { a * b + c }
}

/// `(ar, ai) * (br, bi)`.
#[inline(always)]
fn product<const FMA: bool>(ar: f32, ai: f32, br: f32, bi: f32) -> (f32, f32) {
    (
        add_product::<FMA>(ar, br, -(ai * bi)),
        add_product::<FMA>(ar, bi, ai * br),
    )
}

/// Four points of a pass: their sums, turned by the pass's twiddles.
#[inline(always)]
fn butterfly<const FMA: bool>(x: [(f32, f32); 4], w: [(f32, f32); 3]) -> [(f32, f32); 4] {
    let [a, b, c, d] = x;
    let (s, t) = ((a.0 + c.0, a.1 + c.1), (a.0 - c.0, a.1 - c.1));
    let (u, v) = ((b.0 + d.0, b.1 + d.1), (b.0 - d.0, b.1 - d.1));
    let turned = |z: (f32, f32), w: (f32, f32)| product::<FMA>(z.0, z.1, w.0, w.1);
    [
        (s.0 + u.0, s.1 + u.1),
        turned((t.0 + v.1, t.1 - v.0), w[0]),
        turned((s.0 - u.0, s.1 - u.1), w[1]),
        turned((t.0 - v.1, t.1 + v.0), w[2]),
    ]
}

/// The forward transform (e^(-2πi kn/1024), unnormalized) of `x`, in order;
/// `spare` is overwritten. The inverse is the same with the real and the
/// imaginary parts exchanged on the way in and out.
#[inline(always)]
fn transform<const FMA: bool>(x: &mut Spectrum, spare: &mut Spectrum) {
    let tables = tables();
    // Each pass from one buffer into the other, no bits reversed (Stockham).
    // The first: groups of one point, so a vector is made along the groups.
    let quarter = BLOCK / 4;
    {
        let w = &tables.passes[0];
        let [w1, w2, w3] = w
            .each_ref()
            .map(|[re, im]| (&re[..quarter], &im[..quarter]));
        let part = |v: &'_ [f32; BLOCK], i: usize| -> [f32; BLOCK / 4] {
            v[i * quarter..][..quarter].try_into().expect("a quarter")
        };
        let re: [_; 4] = std::array::from_fn(|i| part(&x.re, i));
        let im: [_; 4] = std::array::from_fn(|i| part(&x.im, i));
        let (out_re, _) = spare.re.as_chunks_mut::<4>();
        let (out_im, _) = spare.im.as_chunks_mut::<4>();
        for p in 0..quarter {
            let y = butterfly::<FMA>(
                [
                    (re[0][p], im[0][p]),
                    (re[1][p], im[1][p]),
                    (re[2][p], im[2][p]),
                    (re[3][p], im[3][p]),
                ],
                [(w1.0[p], w1.1[p]), (w2.0[p], w2.1[p]), (w3.0[p], w3.1[p])],
            );
            out_re[p] = [y[0].0, y[1].0, y[2].0, y[3].0];
            out_im[p] = [y[0].1, y[1].1, y[2].1, y[3].1];
        }
    }
    pass::<FMA, 4>(1, spare, x);
    pass::<FMA, 16>(2, x, spare);
    pass::<FMA, 64>(3, spare, x);
    pass::<FMA, 256>(4, x, spare);
    std::mem::swap(x, spare);
}

/// A later pass: groups of `GROUP` points that share their twiddles.
#[inline(always)]
fn pass<const FMA: bool, const GROUP: usize>(pass: usize, from: &Spectrum, to: &mut Spectrum) {
    let w = &tables().passes[pass];
    let (from_re, _) = from.re.as_chunks::<GROUP>();
    let (from_im, _) = from.im.as_chunks::<GROUP>();
    let (to_re, _) = to.re.as_chunks_mut::<GROUP>();
    let (to_im, _) = to.im.as_chunks_mut::<GROUP>();
    let groups = BLOCK / GROUP / 4;
    for p in 0..groups {
        let w = w.each_ref().map(|[re, im]| (re[p], im[p]));
        let re: [_; 4] = std::array::from_fn(|i| &from_re[p + i * groups]);
        let im: [_; 4] = std::array::from_fn(|i| &from_im[p + i * groups]);
        let [r0, r1, r2, r3] = &mut to_re[4 * p..][..4] else {
            unreachable!()
        };
        let [i0, i1, i2, i3] = &mut to_im[4 * p..][..4] else {
            unreachable!()
        };
        for q in 0..GROUP {
            let y = butterfly::<FMA>(
                [
                    (re[0][q], im[0][q]),
                    (re[1][q], im[1][q]),
                    (re[2][q], im[2][q]),
                    (re[3][q], im[3][q]),
                ],
                w,
            );
            (r0[q], i0[q]) = y[0];
            (r1[q], i1[q]) = y[1];
            (r2[q], i2[q]) = y[2];
            (r3[q], i3[q]) = y[3];
        }
    }
}

pub struct Convolver {
    /// The response's partitions: each the bins of 2048 samples of it, of
    /// which the first 1024 are the partition's before, halved.
    ir: Vec<Spectrum>,
    /// The last `ir.len()` input spectra, the newest at `pos`.
    ring: Vec<Spectrum>,
    /// Which of them are of silence (their numbers are of an older block).
    silent: Vec<bool>,
    pos: usize,
    work: Box<[Spectrum; 3]>,
    fast: bool,
}

impl Convolver {
    /// From the title's impulse response; `None` if it holds no whole
    /// partition of response.
    pub fn new(ir: &[f32]) -> Option<Self> {
        let (mut ir, _) = ir.as_chunks::<N>();
        if let Some((last, others)) = ir.split_last()
            && last[0].to_bits() == MARKER
        {
            ir = others;
        }
        let apart = |partition: &[f32; N]| {
            let mut s = Spectrum::ZERO;
            for (b, bin) in partition.as_chunks::<2>().0.iter().enumerate() {
                [s.re[b], s.im[b]] = *bin;
            }
            s
        };
        (!ir.is_empty()).then(|| Self {
            ir: ir.iter().map(apart).collect(),
            ring: vec![Spectrum::ZERO; ir.len()],
            silent: vec![true; ir.len()],
            pos: 0,
            work: Box::new([Spectrum::ZERO; 3]),
            fast: fast(),
        })
    }

    /// The response's length.
    pub fn seconds(&self) -> f32 {
        (self.ir.len() * BLOCK) as f32 / 48_000.0
    }

    /// One block: `output` is the convolution's newest 1024 samples,
    /// scaled by the gain ramping from `gains[0]` to `gains[1]`.
    pub fn process(&mut self, input: &[f32; BLOCK], gains: [f32; 2], output: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if self.fast {
            // SAFETY: `fast` asked the processor for both.
            unsafe { self.process_avx2(input, gains, output) };
            return;
        }
        self.process_with::<false>(input, gains, output);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn process_avx2(&mut self, input: &[f32; BLOCK], gains: [f32; 2], output: &mut [f32]) {
        self.process_with::<true>(input, gains, output);
    }

    #[inline(always)]
    fn process_with<const FMA: bool>(
        &mut self,
        input: &[f32; BLOCK],
        gains: [f32; 2],
        output: &mut [f32],
    ) {
        let output = &mut output[..BLOCK];
        let partitions = self.ir.len();
        let pos = self.pos;
        self.pos = (pos + 1) % partitions;
        // (A sample that is no number is no silence.)
        self.silent[pos] = input.iter().all(|x| x.abs() <= SILENT);
        if self.silent.iter().all(|&s| s) {
            output.fill(0.0);
            return;
        }
        let [work, spare, sum] = &mut *self.work;
        if !self.silent[pos] {
            spectrum::<FMA>(input, work, spare, &mut self.ring[pos]);
        }

        *sum = Spectrum::ZERO;
        for (k, h) in self.ir.iter().enumerate() {
            let t = (pos + partitions - k) % partitions;
            if !self.silent[t] {
                add_products::<FMA>(sum, &self.ring[t], h);
            }
        }

        samples::<FMA>(sum, work, spare);
        let scale = 2.0 / N as f32;
        let [g0, g1] = gains;
        for (i, out) in output.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let gain = |i: usize| g0 + (g1 - g0) * i as f32 / BLOCK as f32;
            *out = [
                work.re[BLOCK / 2 + i] * scale * gain(2 * i),
                work.im[BLOCK / 2 + i] * scale * gain(2 * i + 1),
            ];
        }
    }
}

/// `sum += x * h`, bin by bin.
#[inline(always)]
fn add_products<const FMA: bool>(sum: &mut Spectrum, x: &Spectrum, h: &Spectrum) {
    for b in 0..BLOCK {
        let (xr, xi, hr, hi) = (x.re[b], x.im[b], h.re[b], h.im[b]);
        let re = add_product::<FMA>(xr, hr, sum.re[b]);
        let im = add_product::<FMA>(xr, hi, sum.im[b]);
        sum.re[b] = add_product::<FMA>(-xi, hi, re);
        sum.im[b] = add_product::<FMA>(xi, hr, im);
    }
}

/// Bins 0..1024 of the 2048-point transform of `input` and as many zeros,
/// by one of half the size: the even samples as its real parts and the odd
/// ones as its imaginary.
#[inline(always)]
fn spectrum<const FMA: bool>(
    input: &[f32; BLOCK],
    work: &mut Spectrum,
    spare: &mut Spectrum,
    out: &mut Spectrum,
) {
    for (i, pair) in input.as_chunks::<2>().0.iter().enumerate() {
        [work.re[i], work.im[i]] = *pair;
    }
    work.re[BLOCK / 2..].fill(0.0);
    work.im[BLOCK / 2..].fill(0.0);
    transform::<FMA>(work, spare);
    let w = &tables().halves;
    out.re[0] = work.re[0] + work.im[0];
    out.im[0] = 0.0;
    for k in 1..BLOCK {
        let (zr, zi) = (work.re[k], work.im[k]);
        let (yr, yi) = (work.re[BLOCK - k], work.im[BLOCK - k]);
        // Of the even samples, and of the odd ones.
        let (er, ei) = (0.5 * (zr + yr), 0.5 * (zi - yi));
        let (or, oi) = (0.5 * (zi + yi), 0.5 * (yr - zr));
        let (r, i) = product::<FMA>(or, oi, w.re[k], w.im[k]);
        out.re[k] = er + r;
        out.im[k] = ei + i;
    }
}

/// [`spectrum`] back, unnormalized: the 2048 samples that bins 0..1024 of
/// `bins` give (bin 0's real part; no bin 1024), the even ones as `work`'s
/// real parts and the odd ones as its imaginary.
#[inline(always)]
fn samples<const FMA: bool>(bins: &Spectrum, work: &mut Spectrum, spare: &mut Spectrum) {
    let w = &tables().halves;
    // Real and imaginary exchanged, for the inverse.
    work.im[0] = bins.re[0];
    work.re[0] = bins.re[0];
    for k in 1..BLOCK {
        let (yr, yi) = (bins.re[k], bins.im[k]);
        let (cr, ci) = (bins.re[BLOCK - k], -bins.im[BLOCK - k]);
        let (er, ei) = (yr + cr, yi + ci);
        // (The twiddle's conjugate.)
        let (or, oi) = product::<FMA>(yr - cr, yi - ci, w.re[k], -w.im[k]);
        work.im[k] = er - oi;
        work.re[k] = ei + or;
    }
    transform::<FMA>(work, spare);
    std::mem::swap(&mut work.re, &mut work.im);
}

#[cfg(target_arch = "x86_64")]
fn fast() -> bool {
    std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
}

#[cfg(not(target_arch = "x86_64"))]
fn fast() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise, the same each time.
    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        (0..n).map(|_| next()).collect()
    }

    /// What the module's text says, word for word and in f64: the bins of a
    /// block and as many zeros, by a sum for each.
    fn bins(x: &[f64]) -> Vec<(f64, f64)> {
        let turns: Vec<_> = (0..N)
            .map(|i| (-2.0 * std::f64::consts::PI * i as f64 / N as f64).sin_cos())
            .collect();
        let bin = |k: usize| {
            x.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, x)| {
                let (sin, cos) = turns[k * n % N];
                (re + x * cos, im + x * sin)
            })
        };
        (0..BLOCK).map(bin).collect()
    }

    /// The impulse response of `parts` partitions in the asset's layout, and
    /// its samples: partition `k` has the bins of the samples from 1024
    /// before `k` blocks to 1024 after, halved (so the last block of them is
    /// none).
    fn response(parts: usize) -> (Vec<f32>, Vec<f64>) {
        let mut samples = vec![0.0; BLOCK];
        samples.extend(noise((parts - 1) * BLOCK, 7).iter().map(|&x| f64::from(x)));
        samples.extend([0.0; BLOCK]);
        // Bin 1024 of a partition is not stored, so it is none here.
        for block in samples.chunks_mut(BLOCK) {
            let (even, odd) = (block.iter().step_by(2), block.iter().skip(1).step_by(2));
            block[0] -= even.sum::<f64>() - odd.sum::<f64>();
        }
        let ir = (0..parts).flat_map(|k| bins(&samples[k * BLOCK..][..N]));
        let ir = ir
            .flat_map(|(re, im)| [re / 2.0, im / 2.0].map(|x| x as f32))
            .collect();
        (ir, samples.split_off(BLOCK))
    }

    fn both_builds() -> Vec<bool> {
        if fast() {
            vec![false, true]
        } else {
            vec![false]
        }
    }

    /// The output is the convolution of the samples, as a sum of products
    /// gives it, over silence between sounds and the gain's ramp.
    #[test]
    fn a_block_is_the_convolution_of_the_samples() {
        const PARTS: usize = 3;
        let (mut ir, h) = response(PARTS);
        ir.extend([f32::from_bits(MARKER); N]);
        let mut input = noise(8 * BLOCK, 99);
        input[2 * BLOCK..3 * BLOCK].fill(0.0);
        input[4 * BLOCK..].fill(0.0);
        for build in both_builds() {
            let mut c = Convolver::new(&ir).unwrap();
            assert_eq!(c.ir.len(), PARTS);
            c.fast = build;
            for (block, x) in input.as_chunks::<BLOCK>().0.iter().enumerate() {
                let mut out = [9.0; BLOCK];
                c.process(x, [1.0, 0.5], &mut out);
                for i in (0..BLOCK).step_by(37) {
                    let at = block * BLOCK + i;
                    let sum: f64 = (0..h.len().min(at + 1))
                        .map(|j| h[j] * f64::from(input[at - j]))
                        .sum();
                    let want = sum * (1.0 - 0.5 * i as f64 / BLOCK as f64);
                    let got = f64::from(out[i]);
                    assert!(
                        (got - want).abs() < 2e-3,
                        "block {block}, sample {i}: {got} for {want}"
                    );
                }
            }
        }
    }

    /// After the response's length of silence there is nothing, exactly, and
    /// a response of no whole partition is none.
    #[test]
    fn silence_ends_in_silence() {
        let (ir, _) = response(2);
        let mut c = Convolver::new(&ir).unwrap();
        let sound: [f32; BLOCK] = noise(BLOCK, 5).try_into().unwrap();
        let mut out = [9.0; BLOCK];
        c.process(&sound, [1.0; 2], &mut out);
        assert!(out.iter().any(|&x| x != 0.0));
        for _ in 0..2 {
            c.process(&[1e-30; BLOCK], [1.0; 2], &mut out);
        }
        assert_eq!(out, [0.0; BLOCK]);
        assert!(Convolver::new(&ir[..N - 1]).is_none());
        assert!(Convolver::new(&[f32::from_bits(MARKER); N]).is_none());
    }
}
