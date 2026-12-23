//! The panels the layer draws over the frame it presents: the settings menu
//! ([`menu`], filled by `larp_hle::settings`) in the middle, the fps counter
//! ([`perf`]) in a corner, and the pipelines' progress (`crate::pipeline`) in
//! the middle of the top, each shown and hidden on its own, at the output
//! size, after the title's frame is copied into the swap chain's buffer.
//!
//! A panel is opaque. One thread of ours draws it on the processor when what
//! it shows changes, into an upload buffer in the back buffer's format, and
//! each present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain by
//! (`Host::present`, and frame generation's own presents). The presenting
//! thread draws nothing: a panel shows from the first present after its
//! drawing is done. With none shown the present reads one flag, and the
//! thread sleeps.

mod canvas;
mod font;
pub mod menu;
pub mod perf;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use canvas::Picture;

/// A place a panel is drawn at, each with a panel of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The settings menu's.
    Middle = 0,
    /// The fps counter's, the corner [`set_corner`] names.
    Corner = 1,
    /// The pipelines' progress.
    Top = 2,
}

const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];

#[derive(Debug, Clone, PartialEq)]
enum Panel {
    Menu(menu::View),
    Perf(perf::View),
    /// Pipelines made, of how many.
    Progress(u64, u64),
}

/// Whether each place's panel shows, and whether any does: the one thing
/// the present reads while none does.
static SHOWN_AT: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
static SHOWN: AtomicBool = AtomicBool::new(false);

/// What the drawing thread is given.
struct Work {
    /// What each place shows, until it is taken to be drawn again.
    panels: [Option<Panel>; 3],
    /// The places whose panel changed since it was drawn.
    changed: [bool; 3],
    /// The back buffer's width, height and format, once a present saw one.
    output: Option<Output>,
    woken: bool,
}

type Output = (u32, u32, i32);

static WORK: Mutex<Work> = Mutex::new(Work {
    panels: [None, None, None],
    changed: [false; 3],
    output: None,
    woken: false,
});
static WAKE: Condvar = Condvar::new();

fn work() -> MutexGuard<'static, Work> {
    WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Has the drawing thread look at its work, starting it the first time.
fn wake() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if let Err(error) = std::thread::Builder::new()
            .name("larp-panels".into())
            .spawn(draw_panels)
        {
            tracing::warn!(%error, "overlay: no thread to draw the panels, none is shown");
        }
    });
    work().woken = true;
    WAKE.notify_one();
}

fn show(place: Place, panel: Panel) {
    {
        let mut work = work();
        if SHOWN_AT[place as usize].load(Ordering::Relaxed)
            && work.panels[place as usize].as_ref() == Some(&panel)
        {
            return;
        }
        work.panels[place as usize] = Some(panel);
        work.changed[place as usize] = true;
        // Under the lock, as in [`hide`], so that the two flags agree.
        SHOWN_AT[place as usize].store(true, Ordering::Release);
        SHOWN.store(true, Ordering::Release);
    }
    wake();
}

fn hide(place: Place) {
    let mut work = work();
    work.panels[place as usize] = None;
    work.changed[place as usize] = false;
    SHOWN_AT[place as usize].store(false, Ordering::Release);
    SHOWN.store(
        SHOWN_AT.iter().any(|s| s.load(Ordering::Acquire)),
        Ordering::Release,
    );
    copy::forget(place);
}

/// Shows the settings menu, in place of the one shown.
pub fn show_menu(view: menu::View) {
    show(Place::Middle, Panel::Menu(view));
}

pub fn hide_menu() {
    hide(Place::Middle);
}

/// Shows how many pipelines are made, of how many.
pub(crate) fn show_progress(made: u64, of: u64) {
    show(Place::Top, Panel::Progress(made, of));
}

pub(crate) fn hide_progress() {
    hide(Place::Top);
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// The fps counter's corner: 0 top left, 1 top right, 2 bottom left, 3
/// bottom right.
static CORNER: AtomicU32 = AtomicU32::new(0);

pub fn set_corner(corner: u32) {
    CORNER.store(corner.min(3), Ordering::Relaxed);
}

/// Pixels for one of a panel's units, for a `width` x `height` output: sizes
/// follow the picture's height, never too small to read, and the menu always
/// fits.
fn scale(place: Place, width: u32, height: u32) -> f32 {
    let screen = height as f32 / 720.0;
    match place {
        Place::Middle => {
            let fits = (width as f32 / menu::WIDTH).min(height as f32 / menu::HEIGHT) * 0.96;
            (screen * 0.85).max(1.0).min(fits)
        }
        Place::Corner | Place::Top => (screen * 0.75).max(0.9),
    }
}

/// Where the menu's top left corner lies in the output.
fn menu_at(width: u32, height: u32) -> [f32; 2] {
    let k = scale(Place::Middle, width, height);
    [
        (width as f32 - menu::WIDTH * k) / 2.0,
        (height as f32 - menu::HEIGHT * k) / 2.0,
    ]
}

/// The point of the menu, in its units, at `at` of the picture (0 to 1 each
/// way); `None` before a present.
pub fn menu_point(at: [f32; 2]) -> Option<(f32, f32)> {
    let (width, height, _) = work().output?;
    let [left, top] = menu_at(width, height);
    let k = scale(Place::Middle, width, height);
    Some((
        (at[0] * width as f32 - left) / k,
        (at[1] * height as f32 - top) / k,
    ))
}

fn progress(made: u64, of: u64, scale: f32) -> Picture {
    use canvas::{ACCENT, Canvas, DIM, LINE, TEXT};
    use font::Face;
    let mut c = Canvas::new(360.0, 54.0, scale);
    c.text(16.0, 20.0, "Preparing shaders", (Face::Bold, 14.0), TEXT);
    c.right(
        344.0,
        20.0,
        &format!("{made} of {of}"),
        (Face::Regular, 13.5),
        DIM,
    );
    c.rounded([16.0, 36.0, 328.0, 5.0], 2.5, LINE);
    c.rounded(
        [
            16.0,
            36.0,
            328.0 * (made as f32 / of.max(1) as f32).min(1.0),
            5.0,
        ],
        2.5,
        ACCENT,
    );
    c.finish()
}

/// The drawing thread: draws what changed, and while the fps counter shows
/// makes its figures anew.
fn draw_panels() {
    /// How often the fps counter changes.
    const REFRESH: Duration = Duration::from_millis(250);
    let mut sampler = perf::Sampler::default();
    loop {
        let size = perf::size();
        if size == perf::Size::Off {
            sampler = perf::Sampler::default();
        } else {
            show(Place::Corner, Panel::Perf(sampler.view(size)));
            // Put away while its figures were being made.
            if perf::size() == perf::Size::Off {
                hide(Place::Corner);
            }
        }
        let mut held = work();
        // What [`show`] just asked for is drawn below.
        held.woken = false;
        let output = held.output;
        for place in PLACES {
            let Some(output) = output.filter(|_| held.changed[place as usize]) else {
                continue;
            };
            let Some(panel) = held.panels[place as usize].clone() else {
                continue;
            };
            held.changed[place as usize] = false;
            drop(held);
            let k = scale(place, output.0, output.1);
            let picture = match panel {
                Panel::Menu(view) => view.draw(k),
                Panel::Perf(view) => view.draw(k),
                Panel::Progress(made, of) => progress(made, of, k),
            };
            copy::keep(place, output, &picture);
            held = work();
        }
        while !held.woken {
            if perf::size() == perf::Size::Off {
                held = WAKE.wait(held).unwrap_or_else(|e| e.into_inner());
            } else {
                let (back, waited) = WAKE
                    .wait_timeout(held, REFRESH)
                    .unwrap_or_else(|e| e.into_inner());
                held = back;
                if waited.timed_out() {
                    break;
                }
            }
        }
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    // The float format's texel for each display value.
    let floats: [u16; 256] = if texel == Texel::Rgba16f {
        std::array::from_fn(|v| {
            let c = v as f32 / 255.0;
            half(if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            })
        })
    } else {
        [0; 256]
    };
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [r, g, b, 255].map(|v| floats[usize::from(v)]);
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// Writes `picture` as a bitmap into the folder `LARP_PANEL_PICTURES`
/// names, for a look at it; nothing without it.
fn save_picture(name: &str, picture: &Picture) {
    let Some(folder) = std::env::var_os("LARP_PANEL_PICTURES") else {
        return;
    };
    let (w, h) = (picture.width, picture.height);
    let mut out = b"BM".to_vec();
    for v in [
        54 + 4 * w * h,
        0,
        54,
        40,
        w,
        h.wrapping_neg(),
        32 << 16 | 1,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        out.extend(v.to_le_bytes());
    }
    for (i, &[r, g, b]) in picture.pixels.iter().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let inset = picture.inset(y);
        let inside = (inset..w - inset).contains(&x);
        out.extend(if inside {
            [b, g, r, 255]
        } else {
            [90, 120, 100, 255]
        });
    }
    let path = std::path::Path::new(&folder).join(format!("{name}.bmp"));
    std::fs::write(path, out).expect("the picture is written");
}

pub(crate) use copy::record;

/// The copy of the drawn panels into the back buffer (D3D12).
mod copy {
    use std::sync::atomic::Ordering;
    use std::sync::{Mutex, MutexGuard};

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{CORNER, Output, PLACES, Picture, Place, SHOWN_AT, Texel, encode, menu_at, scale};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and how far each of its first
    /// rows stands in from its sides (its rounded corners; the last rows are
    /// the same). A changed panel is drawn into a new buffer; the one before
    /// lives on with the lists that copy from it.
    struct Drawn {
        output: Output,
        buffer: ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        insets: Vec<u32>,
    }

    static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];

    fn drawn(place: Place) -> MutexGuard<'static, Option<Drawn>> {
        DRAWN[place as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The panel at `place` is hidden.
    pub(super) fn forget(place: Place) {
        *drawn(place) = None;
    }

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Puts `picture` in a buffer of its own for the presents to copy from
    /// (the drawing thread).
    pub(super) fn keep(place: Place, output: Output, picture: &Picture) {
        let format = DXGI_FORMAT(output.2);
        let Some((host, texel)) = crate::host::host().zip(texel(format)) else {
            return;
        };
        let pitch = (picture.width as u64 * texel.bytes() as u64)
            .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
        let size = pitch * u64::from(picture.height);
        let Some((buffer, data)) = host.upload_buffer(crate::hostmem::Pool::Upload, size) else {
            return;
        };
        // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
        // picture's rows, and nothing reads it yet.
        unsafe { encode(picture, texel, data, pitch as usize) };
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: format,
                Width: picture.width,
                Height: picture.height,
                Depth: 1,
                RowPitch: pitch as u32,
            },
        };
        let insets = (0..picture.corner.min(picture.height / 2))
            .map(|y| picture.inset(y))
            .collect();
        let mut drawn = drawn(place);
        // Hidden since: [`forget`] takes the same lock after the flag.
        if SHOWN_AT[place as usize].load(Ordering::Acquire) {
            *drawn = Some(Drawn {
                output,
                buffer,
                footprint,
                insets,
            });
        }
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`). Returns
    /// the buffers copied from, which the caller keeps until the list has
    /// run; `None` if nothing was recorded. An output of another size or
    /// format than the last has every panel drawn again for it.
    pub(crate) fn record(
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let output = (width, height, format.0);
        let new = {
            let mut work = super::work();
            let new = work.output != Some(output);
            if new {
                work.output = Some(output);
                work.changed = [true; 3];
            }
            new
        };
        if new {
            super::wake();
        }
        let buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| SHOWN_AT[place as usize].load(Ordering::Acquire))
            .filter_map(|&place| record_one(list, back, output, place))
            .collect();
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    fn record_one(
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        output: Output,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let drawn = drawn(place);
        let d = drawn.as_ref().filter(|d| d.output == output)?;
        let (width, height) = (output.0, output.1);
        let (w, h) = (d.footprint.Footprint.Width, d.footprint.Footprint.Height);
        // The corner's and the top's panel stand in from the edges.
        let inset = (scale(place, width, height) * 14.0).round() as u32;
        if w + inset > width || h + inset > height {
            return None;
        }
        let (far_x, far_y) = (width - w - inset, height - h - inset);
        let (x, y) = match place {
            Place::Middle => {
                let [x, y] = menu_at(width, height).map(|v| v.round() as u32);
                (x.min(width - w), y.min(height - h))
            }
            Place::Corner => match CORNER.load(Ordering::Relaxed) {
                1 => (far_x, inset),
                2 => (inset, far_y),
                3 => (far_x, far_y),
                _ => (inset, inset),
            },
            Place::Top => ((width - w) / 2, inset),
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&d.buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: d.footprint,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let copy = |inset: u32, top: u32, bottom: u32| {
            let part = D3D12_BOX {
                left: inset,
                top,
                front: 0,
                right: w - inset,
                bottom,
                back: 1,
            };
            // SAFETY: an open list; the back buffer is a copy destination
            // and holds the footprint at (x, y); the caller keeps the buffer
            // until the list has run.
            unsafe { list.CopyTextureRegion(&to, x + inset, y + top, 0, &from, Some(&part)) };
        };
        // The rows of the rounded corners each by its own width.
        let corner = d.insets.len() as u32;
        copy(0, corner, h - corner);
        for (row, &inset) in d.insets.iter().enumerate() {
            copy(inset, row as u32, row as u32 + 1);
            copy(inset, h - row as u32 - 1, h - row as u32);
        }
        Some(d.buffer.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_fits_every_output_and_the_mouse_finds_it() {
        for (w, h) in [
            (1280, 720),
            (1664, 936),
            (1920, 1080),
            (1920, 1200),
            (2560, 1440),
            (3840, 2160),
        ] {
            let k = scale(Place::Middle, w, h);
            assert!(
                menu::WIDTH * k <= w as f32 && menu::HEIGHT * k <= h as f32,
                "{w}x{h}"
            );
            work().output = Some((w, h, 0));
            let (x, y) = menu_point([0.5, 0.5]).unwrap();
            assert!((x - menu::WIDTH / 2.0).abs() < 0.01 && (y - menu::HEIGHT / 2.0).abs() < 0.01);
        }
    }

    #[test]
    fn progress_draws() {
        save_picture("progress", &progress(1200, 3574, 1.5));
    }

    /// The colours reach each of the back buffer's formats.
    #[test]
    fn a_white_and_a_black_pixel_in_each_format() {
        let picture = Picture {
            width: 2,
            height: 1,
            pixels: vec![[255; 3], [0; 3]],
            corner: 0,
        };
        let mut to = [0u8; 16];
        for (texel, white) in [
            (Texel::Rgba8, vec![255; 4]),
            (Texel::Bgra8, vec![255; 4]),
            (Texel::Rgb10a2, vec![255; 4]),
            (Texel::Rgba16f, vec![0, 0x3c, 0, 0x3c, 0, 0x3c, 0, 0x3c]),
        ] {
            // SAFETY: two texels of at most eight bytes.
            unsafe { encode(&picture, texel, to.as_mut_ptr(), 16) };
            assert_eq!(to[..texel.bytes()], white);
            assert!(
                to[texel.bytes()..][..texel.bytes() * 3 / 4 - 1]
                    .iter()
                    .all(|&v| v == 0)
            );
        }
    }
}
