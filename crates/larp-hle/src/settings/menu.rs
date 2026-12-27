//! The settings menu over the game: what it lists and what its keys do. It
//! opens and closes with F10. Up and Down (the d-pad, the left stick, the
//! wheel) move, Left and Right change the value, Tab and the page keys (the
//! shoulders) turn the page, Delete (X) goes back to the default; the mouse
//! points, and clicks tabs and arrows (`crate::modules::gameinput` gives all
//! of it). While it is open, and until everything is let go after it closes,
//! the title is given no input. `larp_gpu::overlay::menu` draws it.
//!
//! A changed value is written and applied once it was left alone for a
//! moment ([`SETTLE`]), as some have the title make its targets again.
//!
//! The options, their names and notes are `larp_game::settings`' own;
//! [`TABS`] says which are listed and where. Those few would want to change
//! by hand, and those nothing in the title reads, are in the file alone
//! ([`FILE_ONLY`]).

use std::time::{Duration, Instant};

use larp_game::settings::{Page, Setting, Target, When};
use larp_gpu::overlay::{self, menu::Hit, menu::Row, menu::View, perf};

use super::{Opt, Pick, QUEUED, State, save, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
pub const RESET: u32 = 0x200;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// How long a value stands before it is applied.
const SETTLE: Duration = Duration::from_millis(500);
/// How often the menu's frame rate changes.
const RATE_EVERY: Duration = Duration::from_millis(500);

/// A tab's name and its options' keys, by heading.
type Tab = (
    &'static str,
    &'static [(&'static str, &'static [&'static str])],
);

const TABS: [Tab; 4] = [
    (
        "Graphics",
        &[
            (
                "PICTURE",
                &[
                    "upscaler",
                    "upscaler_mode",
                    "upscaler_sharpening",
                    "texture_detail",
                    "texture_sharpness",
                    "gamma",
                ],
            ),
            ("MOTION", &["motion_blur", "motion_blur_scale"]),
        ],
    ),
    (
        "Display",
        &[
            ("SCREEN", &["resolution", "frame_rate"]),
            ("FRAME GENERATION", &["frame_generation", "frame_generator"]),
            ("RESPONSE", &["reflex"]),
        ],
    ),
    (
        "General",
        &[
            ("FPS COUNTER", &["fps_counter", "fps_counter_position"]),
            ("CONTROLLER", &["controller_vibration"]),
        ],
    ),
    (
        "Advanced",
        &[
            (
                "LIGHT AND SHADOW",
                &[
                    "lighting_quality",
                    "global_illumination_quality",
                    "directional_shadow_quality",
                    "directional_screen_space_shadow_quality",
                    "local_shadow_quality",
                    "shadow_soft_shadows",
                    "shadow_long_shadows",
                    "shadow_grass_shadows",
                    "shadow_particle_shadows",
                    "volumetrics_quality",
                    "volumetrics_lighting_quality",
                    "alpha_transmission",
                    "timecycle_quality",
                ],
            ),
            (
                "RAY TRACING",
                &[
                    "bvh_quality",
                    "rt_directional_shadows",
                    "rt_local_shadows",
                    "rt_lod_light_shadows",
                    "rt_dynamic_shadows",
                ],
            ),
            (
                "REFLECTIONS AND WATER",
                &[
                    "reflection_quality",
                    "mirror_quality",
                    "water_quality",
                    "water_lighting_quality",
                    "water_reflection_ssr",
                    "water_simulation_quality",
                ],
            ),
            (
                "DETAIL AND DISTANCE",
                &[
                    "lod_scale",
                    "grass_lod",
                    "tree_quality",
                    "imposter_quality",
                    "tessellation",
                    "pom_quality",
                    "decal_quality",
                    "deepsurface_quality",
                    "particle_quality",
                ],
            ),
            (
                "TEXTURES",
                &[
                    "texture_streaming_quality",
                    "tex_lod_scale_global",
                    "manual_mip_bias",
                ],
            ),
            (
                "PEOPLE AND VEHICLES",
                &[
                    "ped_max_texture_quality",
                    "subsurface_scatter_quality",
                    "hair_simulation_quality",
                    "fur_display_quality",
                    "vehicle_max_texture_quality",
                    "vehicle_hd_count",
                    "damage_models_enabled",
                ],
            ),
            (
                "GAME RENDERER",
                &[
                    "scaling_mode",
                    "taa",
                    "motion_blur_limit",
                    "async_compute_enabled",
                    "vrs_enabled",
                ],
            ),
        ],
    ),
];

/// The options in the file alone.
#[cfg(test)]
const FILE_ONLY: &[&str] = &[
    // No reader of them was found, or only with a cap of 0.
    "desired_fps",
    "graphics_quality_preset",
    "texture_quality",
    "sharpen_intensity",
    "sync_interval",
    // Fine tuning.
    "decoration_resolution_shift",
    "hair_gpu_memory_budget",
    "tex_lod_scale_mat_high",
    "tex_lod_scale_mat_med",
    "tex_lod_scale_mat_low",
    "tex_lod_scale_buildings",
    "tex_lod_scale_objects",
    "tex_lod_scale_hd",
    "tex_lod_scale_orphan_hd",
    "tex_lod_scale_lod",
    "tex_lod_scale_slod1",
    "tex_lod_scale_slod2",
    "tex_lod_scale_slod3",
    "tex_lod_scale_slod4",
    "small_cull_threshold",
    "max_tex_upgrades_per_frame",
    "lens_flares_screen_res_div_exponent",
    "ped_prop_max_texture_quality",
    "shadow_alpha_shadow_quality",
    "shadow_alpha_tinted_shadows",
    "ssro_sample_count",
    "transfer_queues_enabled",
    "tree_tessellation_enabled",
    "vehicle_lod_bias",
    "volumetrics_raymarch_resolution_unclamped",
    "water_reflection_res_x",
    "water_reflection_res_y",
    "water_surface_wave_sim_quality",
    "water_tessellation_quality",
    "weapon_max_texture_quality",
    "world_height_shadow_quality",
    "map_msaa",
];

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    tab: usize,
    /// Per tab: the selected row and the first one shown.
    at: [(usize, usize); TABS.len()],
    /// A value chosen and not applied yet: the option, and when to.
    pending: Option<(usize, Pick, Instant)>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// Closed, and the title gets nothing until all is let go.
    swallow: bool,
    /// Where the mouse was last.
    mouse: Option<[f32; 2]>,
    /// The title's frames at a time, and the rate since the one before.
    counted: Option<(Instant, u64)>,
    fps: Option<u32>,
    /// The file could not be written.
    unsaved: Option<String>,
}

/// An option's choices from the least to the most, where the file's order
/// is another.
fn order(def: &Setting) -> Vec<usize> {
    let mut order: Vec<usize> = (0..def.choices.len()).collect();
    match def.target {
        Target::UpscalerScale | Target::TextureDetail => order.reverse(),
        // Its first is the whole size.
        _ if def.key == "scaling_mode" => order.rotate_left(1),
        _ => {}
    }
    order
}

/// The choice an option's default comes to, where it is one of them.
fn default_choice(o: &Opt) -> Option<usize> {
    let v = o.def.target.layer_value().or(o.title)?;
    o.def
        .choices
        .iter()
        .position(|c| (c.value - v).abs() < 1e-4)
}

/// What Left and Right go through: the choices, the default in the place of
/// the one it comes to, or before them all.
fn picks(o: &Opt) -> Vec<Pick> {
    let default = default_choice(o);
    let mut picks: Vec<Pick> = order(o.def)
        .into_iter()
        .map(|i| (default != Some(i)).then_some(i))
        .collect();
    if default.is_none() {
        picks.insert(0, None);
    }
    picks
}

/// A choice's text in the file as the menu says it.
fn words(text: &str) -> String {
    match text {
        "dlss" => "DLSS".into(),
        "fsr" => "FSR".into(),
        "native" => "Native (100%)".into(),
        "quality" => "Quality (67%)".into(),
        "balanced" => "Balanced (58%)".into(),
        "performance" => "Performance (50%)".into(),
        "ultra performance" => "Ultra (33%)".into(),
        "boost" => "On + Boost".into(),
        "1/1" => "Full".into(),
        _ => {
            let mut chars = text.chars();
            chars
                .next()
                .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
        }
    }
}

fn shown(o: &Opt, pick: Pick) -> String {
    match (pick.or_else(|| default_choice(o)), o.title) {
        (Some(i), _) => words(o.def.choices[i].text),
        (None, Some(v)) => words(&o.number(v)),
        (None, None) if o.def.target.in_block() => "Game default".into(),
        (None, None) => "Automatic".into(),
    }
}

/// Whether the option is not changed here: given at the launch.
fn fixed(o: &Opt) -> bool {
    o.env.is_some() || o.def.at_launch()
}

/// The options of the open tab by row, `None` for a heading.
fn listed(s: &State) -> Vec<(Option<usize>, &'static str)> {
    let mut rows = Vec::new();
    for (heading, keys) in TABS[s.menu.tab].1 {
        rows.push((None, *heading));
        for key in *keys {
            if let Some(o) = s.opts.iter().position(|o| o.def.key == *key) {
                rows.push((Some(o), *key));
            }
        }
    }
    rows
}

/// The option selected.
fn selected(s: &State) -> Option<usize> {
    listed(s).get(s.menu.at[s.menu.tab].0)?.0
}

/// The value of option `o` as last chosen, applied or not yet.
fn chosen(s: &State, o: usize) -> Pick {
    s.menu
        .pending
        .filter(|p| p.0 == o)
        .map_or(s.opts[o].wanted, |p| p.1)
}

/// Why option `o` does nothing now, if so.
fn problem(s: &State, o: &Opt) -> Option<String> {
    if let Some(why) = &s.menu.unsaved {
        return Some(format!("Not saved for the next start: {why}"));
    }
    if fixed(o) {
        return None;
    }
    if s.manager.is_none() && o.def.target.in_block() {
        return Some("This version of the game is not supported by this option.".into());
    }
    let status = super::ours_status(o.def.target);
    let bad = ["ot there", "Needs", "refused", "failed", "not sharpened"];
    bad.iter().any(|b| status.contains(b)).then_some(status)
}

/// When a change works, and the default.
fn facts(s: &State, o: &Opt) -> String {
    if o.def.at_launch() || o.def.env == Some("LARP_FRAME_RATE") && o.env.is_some() {
        return format!(
            "To change it, set {} in options.ini and start the game again.",
            o.def.key
        );
    }
    if let (Some(_), Some(var)) = (&o.env, o.def.env) {
        return format!("Set by {var} for this run, so it can't be changed here.");
    }
    let when = match o.when(s.live) {
        When::Now => "Works at once.",
        When::Reset => "Works at once, after a short pause.",
        When::Start(_) => "Works after a restart.",
    };
    let untested = if o.def.page == Page::Untested {
        "Not tested on PC: it may do nothing. "
    } else {
        ""
    };
    format!("{untested}{when} Default: {}.", shown(o, None))
}

fn view(s: &State) -> View {
    let rows = listed(s).into_iter().map(|(o, heading)| {
        let Some(i) = o else {
            return Row::Heading(heading);
        };
        let o = &s.opts[i];
        let value = chosen(s, i);
        let picks = picks(o);
        let default = value.is_none() || value == default_choice(o);
        let at = picks
            .iter()
            .position(|p| if default { p.is_none() } else { *p == value });
        Row::Option {
            label: o.def.label,
            value: match &o.env {
                Some((_, v)) => words(&o.number(*v)),
                None => shown(o, value),
            },
            steps: (!fixed(o)).then_some((at.unwrap_or(0), picks.len())),
            changed: !default,
        }
    });
    let (row, top) = s.menu.at[s.menu.tab];
    let mut view = View {
        tabs: TABS.iter().map(|t| t.0).collect(),
        tab: s.menu.tab,
        rows: rows.collect(),
        selected: row,
        top,
        fps: s.menu.fps,
        ..View::default()
    };
    if let Some(o) = selected(s).map(|o| &s.opts[o]) {
        view.note = o.def.about.to_owned();
        view.facts = facts(s, o);
        view.problem = problem(s, o);
    }
    view
}

fn show(s: &State) {
    overlay::show_menu(view(s));
}

/// The menu's share of a poll of the input: `held`, the actions held now,
/// and whether anything at all is pressed. True if the title is to get no
/// input from this poll.
pub fn input(held: u32, anything: bool) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            s.menu.swallow = false;
            (s.menu.counted, s.menu.fps) = (None, None);
            turn(s, 0);
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        s.menu.swallow &= anything;
        return s.menu.swallow;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    let mut new = act != 0;
    if act & BACK != 0 {
        close(s);
        return true;
    }
    if act & (PREV_PAGE | NEXT_PAGE) != 0 {
        turn(
            s,
            if act & NEXT_PAGE != 0 {
                1
            } else {
                TABS.len() - 1
            },
        );
    } else if act & (UP | DOWN) != 0 {
        step_row(s, act & DOWN != 0);
    } else if act & (LEFT | RIGHT) != 0 {
        step_value(s, act & RIGHT != 0, false);
    } else if act & CONFIRM != 0 {
        step_value(s, true, true);
    } else if act & RESET != 0
        && let Some(o) = selected(s).filter(|&o| !fixed(&s.opts[o]))
    {
        choose(s, o, None);
    }
    if s.menu.pending.is_some_and(|p| now >= p.2) {
        settle(s);
        new = true;
    }
    match s.menu.counted {
        Some((at, _)) if now.duration_since(at) < RATE_EVERY => {}
        before => {
            let frames = perf::frames();
            s.menu.fps = before.map(|(at, was)| {
                ((frames - was) as f32 / now.duration_since(at).as_secs_f32()).round() as u32
            });
            s.menu.counted = Some((now, frames));
            new = true;
        }
    }
    if new {
        show(s);
    }
    true
}

/// What the mouse did, at a point of the picture (0 to 1 each way).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mouse {
    Move([f32; 2]),
    Click([f32; 2]),
    /// The wheel's turn, 120 a notch, away from the player above 0.
    Wheel(i32),
    /// The right button.
    Back,
}

/// The menu's mouse, from the window's thread; nothing while it is closed.
pub fn mouse(what: Mouse) {
    let mut guard = state();
    let Some(s) = guard.as_mut().filter(|s| s.menu.open) else {
        return;
    };
    let hit = |s: &State, at| overlay::menu_point(at).and_then(|p| view(s).hit(p));
    match what {
        // Windows says so without a move too, as when the picture changes.
        Mouse::Move(at) if s.menu.mouse == Some(at) => return,
        Mouse::Move(at) => {
            s.menu.mouse = Some(at);
            match hit(s, at) {
                Some(Hit::Row(i) | Hit::Less(i) | Hit::More(i)) if i != s.menu.at[s.menu.tab].0 => {
                    settle(s);
                    s.menu.at[s.menu.tab].0 = i;
                }
                _ => return,
            }
        }
        Mouse::Click(at) => match hit(s, at) {
            Some(Hit::Tab(tab)) => turn(s, tab + TABS.len() - s.menu.tab),
            Some(Hit::Less(i) | Hit::More(i) | Hit::Row(i)) => {
                if i != s.menu.at[s.menu.tab].0 {
                    settle(s);
                    s.menu.at[s.menu.tab].0 = i;
                }
                match hit(s, at) {
                    Some(Hit::Less(_)) => step_value(s, false, false),
                    Some(Hit::More(_)) => step_value(s, true, false),
                    _ => {}
                }
            }
            None => return,
        },
        Mouse::Wheel(turn) => step_row(s, turn < 0),
        Mouse::Back => return close(s),
    }
    show(s);
}

/// F9: the fps counter's next size, kept as the menu keeps it.
pub fn next_fps_size() {
    let next = perf::size().next();
    let mut guard = state();
    if let Some(s) = guard.as_mut()
        && let Some(o) = s
            .opts
            .iter()
            .position(|o| o.def.target == Target::FpsCounter)
        && s.opts[o].env.is_none()
    {
        s.menu.pending = s.menu.pending.filter(|p| p.0 != o);
        change(s, o, Some(next as usize).filter(|&i| i != 0));
        if s.menu.open {
            show(s);
        }
    }
    // Fixed by its variable at the start, F9 still changes it.
    perf::set_size(next);
}

fn close(s: &mut State) {
    settle(s);
    s.menu.open = false;
    s.menu.repeat = None;
    s.menu.swallow = true;
    overlay::hide_menu();
}

/// Turns to the tab `by` further, its first option selected if none was.
fn turn(s: &mut State, by: usize) {
    settle(s);
    s.menu.tab = (s.menu.tab + by) % TABS.len();
    if selected(s).is_none() {
        s.menu.at[s.menu.tab] = (1, 0);
    }
}

/// Selects the next option down or up, around the ends.
fn step_row(s: &mut State, down: bool) {
    settle(s);
    let rows = listed(s);
    let mut row = s.menu.at[s.menu.tab].0;
    for _ in 0..rows.len() {
        row = (row + if down { 1 } else { rows.len() - 1 }) % rows.len();
        if rows[row].0.is_some() {
            break;
        }
    }
    s.menu.at[s.menu.tab].0 = row;
    let mut view = view(s);
    view.follow();
    s.menu.at[s.menu.tab].1 = view.top;
}

/// The selected option's next value, `around` the end if asked.
fn step_value(s: &mut State, more: bool, around: bool) {
    let Some(o) = selected(s).filter(|&o| !fixed(&s.opts[o])) else {
        return;
    };
    let picks = picks(&s.opts[o]);
    let now = chosen(s, o).filter(|&i| default_choice(&s.opts[o]) != Some(i));
    let at = picks.iter().position(|&p| p == now).unwrap_or(0);
    let to = match (more, at + 1 < picks.len()) {
        (true, true) => at + 1,
        (true, false) if around => 0,
        (true, false) => at,
        (false, _) => at.saturating_sub(1),
    };
    if to != at {
        choose(s, o, picks[to]);
    }
}

fn choose(s: &mut State, o: usize, to: Pick) {
    s.menu.pending = Some((o, to, Instant::now() + SETTLE));
}

/// Applies the value chosen last, if it still waits.
fn settle(s: &mut State) {
    if let Some((o, to, _)) = s.menu.pending.take() {
        change(s, o, to);
    }
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    let result = save(&s.path, &s.file.text());
    s.menu.unsaved = result.as_ref().err().map(ToString::to_string);
    let saved = match result {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }
            .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now {
                "at once"
            } else {
                "at once, by the title's frame reset"
            }
            .to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

#[cfg(test)]
mod tests {
    use larp_game::settings::SETTINGS;

    use super::*;

    fn opt(key: &str) -> Opt {
        let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
        Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: None,
        }
    }

    fn state() -> State {
        State {
            path: Default::default(),
            file: super::super::file::File::parse(""),
            opts: SETTINGS.iter().map(|d| opt(d.key)).collect(),
            menu: Menu::default(),
            manager: None,
            live: true,
            applied: false,
        }
    }

    #[test]
    fn every_option_is_in_one_place() {
        let listed = TABS.iter().flat_map(|t| t.1).flat_map(|g| g.1);
        let mut all: Vec<&str> = listed.chain(FILE_ONLY).copied().collect();
        let mut keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
        all.sort_unstable();
        keys.sort_unstable();
        assert_eq!(all, keys);
    }

    #[test]
    fn every_name_value_and_note_fits() {
        for key in TABS.iter().flat_map(|t| t.1).flat_map(|g| g.1) {
            let o = opt(key);
            assert!(
                overlay::menu::note_fits(o.def.about),
                "{key}: {}",
                o.def.about
            );
            for pick in picks(&o) {
                assert!(
                    overlay::menu::row_fits(o.def.label, &shown(&o, pick)),
                    "{key} {pick:?}"
                );
            }
        }
    }

    #[test]
    fn left_and_right_go_from_least_to_most() {
        let said = |key: &str, title: Option<f64>| {
            let o = Opt { title, ..opt(key) };
            picks(&o)
                .into_iter()
                .map(|p| shown(&o, p))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            said("upscaler_mode", None),
            [
                "Ultra (33%)",
                "Performance (50%)",
                "Balanced (58%)",
                "Quality (67%)",
                "Native (100%)"
            ]
        );
        assert_eq!(said("upscaler", None), ["Automatic", "Off", "DLSS", "FSR"]);
        assert_eq!(said("motion_blur", Some(1.0)), ["Off", "On"]);
        assert_eq!(said("motion_blur", None), ["Game default", "Off", "On"]);
        assert_eq!(said("scaling_mode", Some(2.0)).last().unwrap(), "Full");
    }

    #[test]
    fn a_step_starts_at_the_default_and_the_default_comes_back() {
        let mut s = state();
        turn(&mut s, 0);
        while s.opts[selected(&s).unwrap()].def.key != "upscaler_mode" {
            step_row(&mut s, true);
        }
        let o = selected(&s).unwrap();
        step_value(&mut s, true, false);
        assert_eq!(shown(&s.opts[o], chosen(&s, o)), "Balanced (58%)");
        step_value(&mut s, false, false);
        assert_eq!(chosen(&s, o), None);
        // At the ends it stays, or goes around if asked.
        for _ in 0..9 {
            step_value(&mut s, true, false);
        }
        assert_eq!(shown(&s.opts[o], chosen(&s, o)), "Native (100%)");
        step_value(&mut s, true, true);
        assert_eq!(shown(&s.opts[o], chosen(&s, o)), "Ultra (33%)");
        s.menu.pending = None;
    }

    #[test]
    fn a_fixed_option_does_not_change() {
        let mut s = state();
        turn(&mut s, 1);
        step_row(&mut s, true);
        let o = selected(&s).unwrap();
        assert_eq!(s.opts[o].def.key, "frame_rate");
        s.opts[o].env = Some(("60".into(), 60.0));
        step_value(&mut s, true, false);
        assert!(s.menu.pending.is_none());
        let Row::Option { value, steps, .. } = &view(&s).rows[2] else {
            panic!()
        };
        assert_eq!((value.as_str(), steps), ("60", &None));
    }

    /// The pages' pictures, where `LARP_PANEL_PICTURES` names a folder.
    #[test]
    fn every_page_draws() {
        let mut s = state();
        s.menu.fps = Some(31);
        for (tab, row) in [(0, 1), (1, 1), (2, 1), (3, 1)] {
            s.menu.tab = tab;
            s.menu.at[tab].0 = row;
            overlay::menu::draw_for_test(&format!("menu-{tab}"), &view(&s));
        }
    }
}
