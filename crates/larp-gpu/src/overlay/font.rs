//! The panels' text: Archivo (`assets/fonts`, SIL Open Font License 1.1, cut
//! down to Latin letters, digits all equally wide), read from its TrueType
//! tables and drawn with smoothed edges for [`super::canvas`]. The files are
//! ours and fixed, so what is not in them (scaled parts, other table
//! formats) is not read; a test goes through every glyph.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Face {
    Regular = 0,
    Bold = 1,
}

/// The fonts' units to the size of a letter.
const EM: f32 = 1000.0;
/// The height of a capital, as a part of the size.
pub(super) const CAPITAL: f32 = 0.686;

struct Font {
    data: &'static [u8],
    glyf: usize,
    loca: usize,
    hmtx: usize,
    widths: u16,
    glyphs: HashMap<char, u16>,
    kern: HashMap<(u16, u16), i16>,
}

static FONTS: LazyLock<[Font; 2]> = LazyLock::new(|| {
    [
        Font::read(include_bytes!("../../assets/fonts/Regular.ttf")),
        Font::read(include_bytes!("../../assets/fonts/Bold.ttf")),
    ]
});

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([d[at], d[at + 1]])
}

fn i16_at(d: &[u8], at: usize) -> i16 {
    u16_at(d, at) as i16
}

fn u32_at(d: &[u8], at: usize) -> usize {
    (usize::from(u16_at(d, at)) << 16) | usize::from(u16_at(d, at + 2))
}

impl Font {
    fn read(data: &'static [u8]) -> Font {
        let table = |name: &[u8]| {
            (0..usize::from(u16_at(data, 4)))
                .map(|i| 12 + 16 * i)
                .find(|&at| &data[at..at + 4] == name)
                .map(|at| u32_at(data, at + 8))
                .expect("a table of the built-in font")
        };
        let kern_at = table(b"kern");
        let pairs = usize::from(u16_at(data, kern_at + 10));
        let kern = (0..pairs).map(|i| kern_at + 18 + 6 * i).map(|at| {
            (
                (u16_at(data, at), u16_at(data, at + 2)),
                i16_at(data, at + 4),
            )
        });
        // The first character table, of format 4.
        let cmap = table(b"cmap");
        let cmap = cmap + u32_at(data, cmap + 8);
        let segments = usize::from(u16_at(data, cmap + 6) / 2);
        let mut glyphs = HashMap::new();
        for i in 0..segments {
            let end = cmap + 14 + 2 * i;
            let start = end + 2 * segments + 2;
            let delta = start + 2 * segments;
            let range = delta + 2 * segments;
            let first = u16_at(data, start);
            for code in first..=u16_at(data, end) {
                let offset = usize::from(u16_at(data, range));
                let mut glyph = code;
                if offset != 0 {
                    glyph = u16_at(data, range + offset + 2 * usize::from(code - first));
                }
                if code == u16::MAX || (offset != 0 && glyph == 0) {
                    continue;
                }
                if let Some(c) = char::from_u32(u32::from(code)) {
                    glyphs.insert(c, glyph.wrapping_add(u16_at(data, delta)));
                }
            }
        }
        Font {
            data,
            glyf: table(b"glyf"),
            loca: table(b"loca"),
            hmtx: table(b"hmtx"),
            widths: u16_at(data, table(b"hhea") + 34),
            glyphs,
            kern: kern.collect(),
        }
    }

    fn glyph(&self, c: char) -> u16 {
        self.glyphs
            .get(&c)
            .or_else(|| self.glyphs.get(&'?'))
            .copied()
            .unwrap_or(0)
    }

    fn advance(&self, glyph: u16) -> f32 {
        let at = usize::from(glyph.min(self.widths - 1));
        f32::from(u16_at(self.data, self.hmtx + 4 * at))
    }

    /// Adds the glyph's lines, moved by `by`, in the font's units, up
    /// positive.
    fn lines(&self, glyph: u16, by: (f32, f32), to: &mut Vec<[(f32, f32); 2]>) {
        let d = self.data;
        let place = |g: usize| self.glyf + 2 * usize::from(u16_at(d, self.loca + 2 * g));
        let (mut at, end) = (place(glyph.into()), place(usize::from(glyph) + 1));
        if at == end {
            return;
        }
        let contours = i16_at(d, at);
        at += 10;
        if contours < 0 {
            // Made of other glyphs: a letter and its accent.
            loop {
                let flags = u16_at(d, at);
                let part = u16_at(d, at + 2);
                let (x, y) = if flags & 1 != 0 {
                    (i16_at(d, at + 4), i16_at(d, at + 6))
                } else {
                    (i16::from(d[at + 4] as i8), i16::from(d[at + 5] as i8))
                };
                at += if flags & 1 != 0 { 8 } else { 6 };
                self.lines(part, (by.0 + f32::from(x), by.1 + f32::from(y)), to);
                if flags & 0x20 == 0 {
                    return;
                }
            }
        }
        let ends: Vec<usize> = (0..contours as usize)
            .map(|i| usize::from(u16_at(d, at + 2 * i)))
            .collect();
        at += 2 * ends.len();
        at += 2 + usize::from(u16_at(d, at));
        let count = ends.last().map_or(0, |e| e + 1);
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let flag = d[at];
            at += 1;
            flags.push(flag);
            if flag & 8 != 0 {
                flags.extend(std::iter::repeat_n(flag, d[at].into()));
                at += 1;
            }
        }
        let mut along = |short: u8, same: u8| -> Vec<f32> {
            let mut v = 0i16;
            let mut all = Vec::with_capacity(count);
            for f in &flags {
                if f & short != 0 {
                    v += if f & same != 0 {
                        i16::from(d[at])
                    } else {
                        -i16::from(d[at])
                    };
                    at += 1;
                } else if f & same == 0 {
                    v += i16_at(d, at);
                    at += 2;
                }
                all.push(f32::from(v));
            }
            all
        };
        let xs = along(2, 16);
        let ys = along(4, 32);
        let mut first = 0;
        for end in ends {
            let n = end + 1 - first;
            let point = |i: usize| {
                let i = first + i % n;
                ((xs[i] + by.0, ys[i] + by.1), flags[i] & 1 != 0)
            };
            let middle = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            // From a point on the curve, or halfway between two off it.
            let begin = (0..n).find(|&i| point(i).1);
            let start = begin.map_or_else(|| middle(point(n - 1).0, point(0).0), |i| point(i).0);
            let from = begin.map_or(0, |i| i + 1);
            let mut pen = start;
            let mut bend: Option<(f32, f32)> = None;
            let mut curve = |pen: &mut (f32, f32), c: (f32, f32), end: (f32, f32)| {
                const STEPS: usize = 8;
                let a = *pen;
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let on = |a: f32, c: f32, b: f32| u * u * a + 2.0 * u * t * c + t * t * b;
                    let next = (on(a.0, c.0, end.0), on(a.1, c.1, end.1));
                    to.push([*pen, next]);
                    *pen = next;
                }
            };
            for i in from..from + n {
                let (p, on) = point(i);
                match (bend, on) {
                    (None, true) => {
                        let c = middle(pen, p);
                        curve(&mut pen, c, p);
                    }
                    (None, false) => bend = Some(p),
                    (Some(c), true) => {
                        curve(&mut pen, c, p);
                        bend = None;
                    }
                    (Some(c), false) => {
                        curve(&mut pen, c, middle(c, p));
                        bend = Some(p);
                    }
                }
            }
            if let Some(c) = bend {
                curve(&mut pen, c, start);
            }
            first = end + 1;
        }
    }
}

/// How much of each pixel a glyph covers, and where its pixels start from
/// the pen.
#[derive(Default)]
pub(super) struct Mask {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) cover: Vec<f32>,
}

impl Mask {
    fn new(face: Face, glyph: u16, size: f32, right: f32) -> Mask {
        let mut lines = Vec::new();
        FONTS[face as usize].lines(glyph, (0.0, 0.0), &mut lines);
        if lines.is_empty() {
            return Mask::default();
        }
        let k = size / EM;
        for p in lines.iter_mut().flatten() {
            *p = (p.0 * k + right, -p.1 * k);
        }
        let ends = || lines.iter().flatten();
        let left = ends().map(|p| p.0).fold(f32::INFINITY, f32::min).floor();
        let top = ends().map(|p| p.1).fold(f32::INFINITY, f32::min).floor();
        let width = (ends().map(|p| p.0).fold(left, f32::max).ceil() - left) as usize + 1;
        let height = (ends().map(|p| p.1).fold(top, f32::max).ceil() - top) as usize;
        // Slices of each row; the shape is where the lines wind around.
        const SLICES: usize = 5;
        let mut cover = vec![0.0f32; width * height];
        let mut crossings: Vec<(f32, i32)> = Vec::new();
        for slice in 0..height * SLICES {
            let y = top + (slice as f32 + 0.5) / SLICES as f32;
            crossings.clear();
            for [a, b] in &lines {
                if (a.1 > y) != (b.1 > y) {
                    let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    crossings.push((x - left, if b.1 > a.1 { 1 } else { -1 }));
                }
            }
            crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let row = &mut cover[slice / SLICES * width..][..width];
            let mut wind = 0;
            for pair in crossings.windows(2) {
                wind += pair[0].1;
                let (a, b) = (pair[0].0, pair[1].0);
                if wind == 0 {
                    continue;
                }
                for x in a as usize..(b.ceil() as usize).min(width) {
                    let part = (b.min(x as f32 + 1.0) - a.max(x as f32)).max(0.0);
                    row[x] += part / SLICES as f32;
                }
            }
        }
        Mask {
            left: left as i32,
            top: top as i32,
            width,
            cover,
        }
    }
}

/// The width of `text` at `size`.
pub(super) fn measure(face: Face, size: f32, text: &str) -> f32 {
    let mut width = 0.0;
    walk(face, text, |_, _, end| width = end);
    width * size / EM
}

/// Each glyph of `text` with where it starts and ends, in font units.
fn walk(face: Face, text: &str, mut each: impl FnMut(u16, f32, f32)) {
    let font = &FONTS[face as usize];
    let mut at = 0.0;
    let mut before = None;
    for c in text.chars() {
        let glyph = font.glyph(c);
        if let Some(before) = before.replace(glyph) {
            at += f32::from(font.kern.get(&(before, glyph)).copied().unwrap_or(0));
        }
        let end = at + font.advance(glyph);
        each(glyph, at, end);
        at = end;
    }
}

/// Gives `paint` each glyph's mask and the pixel its pen stands on, `size`
/// and `x` in pixels.
pub(super) fn masks(face: Face, size: f32, x: f32, text: &str, mut paint: impl FnMut(&Mask, i32)) {
    /// Face, size, glyph and quarter of a pixel.
    type Key = (Face, u32, u16, u8);
    /// More than the panels need at one size: the output's size changed.
    const KEPT: usize = 2048;
    // Only the drawing thread draws text.
    thread_local! {
        static MASKS: RefCell<HashMap<Key, Mask>> = RefCell::default();
    }
    MASKS.with_borrow_mut(|kept| {
        if kept.len() > KEPT {
            kept.clear();
        }
        walk(face, text, |glyph, start, _| {
            let quarters = ((x + start * size / EM) * 4.0).round() as i32;
            let quarter = quarters.rem_euclid(4) as u8;
            let mask = kept
                .entry((face, size.to_bits(), glyph, quarter))
                .or_insert_with(|| Mask::new(face, glyph, size, f32::from(quarter) / 4.0));
            paint(mask, quarters.div_euclid(4));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_is_read_and_covers_no_pixel_twice() {
        for face in [Face::Regular, Face::Bold] {
            let font = &FONTS[face as usize];
            assert!(font.glyphs.len() > 180);
            for (&c, &glyph) in &font.glyphs {
                let mask = Mask::new(face, glyph, 20.0, 0.25);
                let blank = mask.cover.iter().all(|&v| v == 0.0);
                assert_eq!(blank, c.is_whitespace(), "{c:?} of {face:?}");
                assert!(mask.cover.iter().all(|v| (0.0..1.001).contains(v)), "{c:?}");
            }
        }
    }

    #[test]
    fn a_changing_number_keeps_its_width() {
        for face in [Face::Regular, Face::Bold] {
            let width = measure(face, 14.0, "10.0");
            assert!(width > 10.0);
            for digit in 1..10 {
                assert_eq!(measure(face, 14.0, &format!("1{digit}.0")), width);
            }
        }
    }
}
