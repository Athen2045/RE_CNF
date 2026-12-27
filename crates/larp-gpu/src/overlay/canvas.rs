//! What the panels are drawn with: filled shapes and text on an opaque
//! picture, in units of a 1280 x 720 screen, at any scale, on the processor.

use super::font::{self, Face};

pub(super) type Rgb = [u8; 3];

pub(super) const GROUND: Rgb = [16, 18, 24];
pub(super) const CARD: Rgb = [25, 29, 39];
pub(super) const SELECTED: Rgb = [38, 54, 84];
pub(super) const LINE: Rgb = [52, 60, 78];
pub(super) const TEXT: Rgb = [236, 240, 246];
pub(super) const DIM: Rgb = [152, 162, 178];
pub(super) const ACCENT: Rgb = [96, 176, 255];
pub(super) const WARN: Rgb = [255, 184, 92];

/// The panels' rounded corners.
const CORNER: f32 = 8.0;

/// A panel drawn: `width` x `height` pixels, rows top to bottom.
pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<Rgb>,
    /// The corners' radius in pixels: what is outside is not the panel's.
    pub(super) corner: u32,
}

impl Picture {
    /// How many pixels row `y` stands in from the panel's sides.
    pub(super) fn inset(&self, y: u32) -> u32 {
        let r = self.corner as f32;
        let up = r - y.min(self.height - 1 - y) as f32 - 0.5;
        if up <= 0.0 {
            0
        } else {
            (r - (r * r - up * up).max(0.0).sqrt()).round() as u32
        }
    }
}

/// A style of text: its face and size.
pub(super) type Style = (Face, f32);

pub(super) struct Canvas {
    scale: f32,
    picture: Picture,
}

fn overlap(from: f32, to: f32, pixel: i32) -> f32 {
    (to.min(pixel as f32 + 1.0) - from.max(pixel as f32)).clamp(0.0, 1.0)
}

impl Canvas {
    pub(super) fn new(width: f32, height: f32, scale: f32) -> Canvas {
        let px = |v: f32| ((v * scale).round() as u32).clamp(1, 8192);
        let (width, height) = (px(width), px(height));
        let pixels = vec![GROUND; (width * height) as usize];
        Canvas {
            scale,
            picture: Picture {
                width,
                height,
                pixels,
                corner: px(CORNER),
            },
        }
    }

    fn blend(&mut self, x: i32, y: i32, colour: Rgb, cover: f32) {
        let p = &mut self.picture;
        if x < 0 || y < 0 || x >= p.width as i32 || y >= p.height as i32 || cover <= 0.0 {
            return;
        }
        let pixel = &mut p.pixels[y as usize * p.width as usize + x as usize];
        for (under, over) in pixel.iter_mut().zip(colour) {
            let (a, b) = (f32::from(*under), f32::from(over));
            *under = (a + (b - a) * cover.min(1.0)).round() as u8;
        }
    }

    pub(super) fn fill(&mut self, x: f32, y: f32, width: f32, height: f32, colour: Rgb) {
        self.rounded([x, y, width, height], 0.0, colour);
    }

    /// The rectangle `[x, y, width, height]` with its corners rounded.
    pub(super) fn rounded(&mut self, rect: [f32; 4], radius: f32, colour: Rgb) {
        let [left, top, width, height] = rect.map(|v| v * self.scale);
        let (right, bottom) = (left + width, top + height);
        let r = (radius * self.scale)
            .min(width / 2.0)
            .min(height / 2.0)
            .max(0.0);
        for y in top.floor() as i32..bottom.ceil() as i32 {
            let tall = overlap(top, bottom, y);
            let middle = y as f32 + 0.5;
            let dy = (top + r - middle).max(middle - (bottom - r));
            for x in left.floor() as i32..right.ceil() as i32 {
                let centre = x as f32 + 0.5;
                let dx = (left + r - centre).max(centre - (right - r));
                let cover = if dx > 0.0 && dy > 0.0 && r > 0.0 {
                    (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
                } else {
                    tall * overlap(left, right, x)
                };
                self.blend(x, y, colour, cover);
            }
        }
    }

    /// An arrow head around `(x, y)`, pointing left or right.
    pub(super) fn arrow(&mut self, x: f32, y: f32, left: bool, colour: Rgb) {
        const HALF: f32 = 5.0;
        let step = 1.0 / self.scale;
        let mut dy = -HALF;
        while dy < HALF {
            let long = (HALF - dy.abs()) * 1.3;
            let from = if left { x + 3.0 - long } else { x - 3.0 };
            self.fill(from, y + dy, long, step, colour);
            dy += step;
        }
    }

    /// `text` from `x`, its capitals centred on `middle`; where it ends.
    pub(super) fn text(
        &mut self,
        x: f32,
        middle: f32,
        text: &str,
        style: Style,
        colour: Rgb,
    ) -> f32 {
        let (face, size) = style;
        let line = ((middle + size * font::CAPITAL / 2.0) * self.scale).round() as i32;
        font::masks(
            face,
            size * self.scale,
            x * self.scale,
            text,
            |mask, pen| {
                for (i, &cover) in mask.cover.iter().enumerate() {
                    let (dx, dy) = ((i % mask.width) as i32, (i / mask.width) as i32);
                    self.blend(pen + mask.left + dx, line + mask.top + dy, colour, cover);
                }
            },
        );
        x + measure(text, style)
    }

    /// `text` ending at `right`; where it starts.
    pub(super) fn right(
        &mut self,
        right: f32,
        middle: f32,
        text: &str,
        style: Style,
        colour: Rgb,
    ) -> f32 {
        let x = right - measure(text, style);
        self.text(x, middle, text, style, colour);
        x
    }

    pub(super) fn finish(self) -> Picture {
        self.picture
    }
}

pub(super) fn measure(text: &str, (face, size): Style) -> f32 {
    font::measure(face, size, text)
}

/// `text` in lines no wider than `width`, broken at spaces.
pub(super) fn wrap(text: &str, style: Style, width: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(line) = lines.last_mut() {
            let longer = format!("{line} {word}");
            if measure(&longer, style) <= width {
                *line = longer;
                continue;
            }
        }
        lines.push(word.to_owned());
    }
    lines
}
