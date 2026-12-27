//! The settings menu's look: its tabs, one list of options, and under it a
//! box that says how the selected option works. What the options are and do
//! is `larp_hle::settings`' part, which fills a [`View`]; [`View::hit`]
//! tells it what the mouse is on.

use super::canvas::{
    ACCENT, CARD, Canvas, DIM, LINE, Picture, SELECTED, Style, TEXT, WARN, measure, wrap,
};
use super::font::Face;

pub(super) const WIDTH: f32 = 820.0;
pub(super) const HEIGHT: f32 = 612.0;
const EDGE: f32 = 24.0;
const TITLE_HEIGHT: f32 = 50.0;
const TAB_HEIGHT: f32 = 34.0;
const LIST_TOP: f32 = 96.0;
const ROW_HEIGHT: f32 = 33.0;
/// The rows shown at once.
pub const ROWS: usize = 11;
const HELP_TOP: f32 = LIST_TOP + ROW_HEIGHT * ROWS as f32 + 8.0;
const HELP_HEIGHT: f32 = 106.0;
/// A note's lines, at most.
const HELP_LINES: usize = 3;
/// The value's box at the right of a row, an arrow at either end.
const VALUE_WIDTH: f32 = 230.0;
const VALUE_LEFT: f32 = WIDTH - EDGE - VALUE_WIDTH;
const ARROW_WIDTH: f32 = 34.0;

const LABEL: Style = (Face::Regular, 15.5);
const STRONG: Style = (Face::Bold, 15.5);
const SMALL: Style = (Face::Regular, 13.5);
const NOTE: Style = (Face::Regular, 14.5);

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Heading(&'static str),
    Option {
        label: &'static str,
        value: String,
        /// Where the value stands in its choices and how many there are;
        /// `None` for one not changed here.
        steps: Option<(usize, usize)>,
        /// Not at its default.
        changed: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    pub tabs: Vec<&'static str>,
    pub tab: usize,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// The first row shown.
    pub top: usize,
    /// How the selected option works.
    pub note: String,
    /// When it takes effect, and its default.
    pub facts: String,
    /// Why the choice does nothing now, in place of the facts.
    pub problem: Option<String>,
    pub fps: Option<u32>,
}

/// What the mouse is on; rows are numbers in [`View::rows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    Row(usize),
    Less(usize),
    More(usize),
}

impl View {
    /// Where each tab starts and its width.
    fn tab_places(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        let mut x = EDGE;
        self.tabs.iter().map(move |name| {
            let width = measure(name, STRONG) + 32.0;
            let at = (x, width);
            x += width + 4.0;
            at
        })
    }

    /// The first row to show so that the selected one is seen, with its
    /// heading where that is right above it.
    pub fn follow(&mut self) {
        let heading = |i: usize| i > 0 && matches!(self.rows.get(i - 1), Some(Row::Heading(_)));
        let first = if heading(self.selected) {
            self.selected - 1
        } else {
            self.selected
        };
        let last = self.rows.len().saturating_sub(ROWS);
        self.top = self
            .top
            .min(first)
            .max((self.selected + 1).saturating_sub(ROWS))
            .min(last);
    }

    /// What is at `(x, y)` of the panel, in its units.
    pub fn hit(&self, (x, y): (f32, f32)) -> Option<Hit> {
        if (TITLE_HEIGHT..TITLE_HEIGHT + TAB_HEIGHT).contains(&y) {
            let on = |(from, width): (f32, f32)| (from..from + width).contains(&x);
            return self.tab_places().position(on).map(Hit::Tab);
        }
        if y < LIST_TOP || !(0.0..WIDTH).contains(&x) {
            return None;
        }
        let row = ((y - LIST_TOP) / ROW_HEIGHT) as usize;
        let i = self.top + row;
        let Some(Row::Option { steps, .. }) = self.rows.get(i).filter(|_| row < ROWS) else {
            return None;
        };
        Some(if steps.is_none() || x < VALUE_LEFT {
            Hit::Row(i)
        } else if x < VALUE_LEFT + ARROW_WIDTH {
            Hit::Less(i)
        } else if (WIDTH - EDGE - ARROW_WIDTH..WIDTH - EDGE).contains(&x) {
            Hit::More(i)
        } else {
            Hit::Row(i)
        })
    }

    pub(super) fn draw(&self, scale: f32) -> Picture {
        let mut c = Canvas::new(WIDTH, HEIGHT, scale);
        c.text(EDGE, 27.0, "Settings", (Face::Bold, 20.0), TEXT);
        if let Some(fps) = self.fps {
            let x = c.right(WIDTH - EDGE, 27.0, "FPS", SMALL, DIM) - 5.0;
            c.right(x, 27.0, &fps.to_string(), (Face::Bold, 20.0), TEXT);
        }
        for (i, (x, width)) in self.tab_places().enumerate() {
            let middle = TITLE_HEIGHT + TAB_HEIGHT / 2.0 - 1.0;
            let colour = if i == self.tab { TEXT } else { DIM };
            c.text(x + 16.0, middle, self.tabs[i], STRONG, colour);
            if i == self.tab {
                c.fill(x, TITLE_HEIGHT + TAB_HEIGHT - 3.0, width, 3.0, ACCENT);
            }
        }
        c.fill(0.0, TITLE_HEIGHT + TAB_HEIGHT, WIDTH, 1.0, LINE);
        for (slot, row) in self.rows.iter().skip(self.top).take(ROWS).enumerate() {
            let y = LIST_TOP + slot as f32 * ROW_HEIGHT;
            self.row(&mut c, y, row, self.top + slot == self.selected);
        }
        self.scroll_bar(&mut c);
        self.help(&mut c);
        let hints = "Up / Down: move     Left / Right: change     Tab: next page     \
                     Del or X: default     F10: close";
        c.text(EDGE, HEIGHT - 17.0, hints, SMALL, DIM);
        c.finish()
    }

    fn row(&self, c: &mut Canvas, y: f32, row: &Row, selected: bool) {
        let middle = y + ROW_HEIGHT / 2.0;
        let Row::Option {
            label,
            value,
            steps,
            changed,
        } = row
        else {
            if let Row::Heading(title) = row {
                c.text(EDGE, middle + 4.0, title, (Face::Bold, 13.5), ACCENT);
            }
            return;
        };
        if selected {
            c.rounded(
                [
                    EDGE - 10.0,
                    y + 1.0,
                    WIDTH - 2.0 * EDGE + 20.0,
                    ROW_HEIGHT - 2.0,
                ],
                6.0,
                SELECTED,
            );
        }
        c.text(
            EDGE,
            middle,
            label,
            if selected { STRONG } else { LABEL },
            TEXT,
        );
        let centre = VALUE_LEFT + VALUE_WIDTH / 2.0;
        let x = centre - measure(value, STRONG) / 2.0;
        let colour = match (steps, changed) {
            (None, _) => DIM,
            (_, true) => ACCENT,
            _ => TEXT,
        };
        c.text(x, middle, value, STRONG, colour);
        if let Some((at, count)) = steps {
            let ends = [
                (VALUE_LEFT, true, *at > 0),
                (WIDTH - EDGE - ARROW_WIDTH, false, at + 1 < *count),
            ];
            for (x, left, more) in ends {
                c.arrow(
                    x + ARROW_WIDTH / 2.0,
                    middle,
                    left,
                    if more { TEXT } else { LINE },
                );
            }
        }
    }

    fn scroll_bar(&self, c: &mut Canvas) {
        if self.rows.len() <= ROWS {
            return;
        }
        let height = ROW_HEIGHT * ROWS as f32;
        let part = |rows: usize| height * rows as f32 / self.rows.len() as f32;
        c.rounded(
            [WIDTH - 9.0, LIST_TOP + part(self.top), 4.0, part(ROWS)],
            2.0,
            LINE,
        );
    }

    fn help(&self, c: &mut Canvas) {
        c.rounded(
            [
                EDGE - 10.0,
                HELP_TOP,
                WIDTH - 2.0 * EDGE + 20.0,
                HELP_HEIGHT,
            ],
            6.0,
            CARD,
        );
        let width = WIDTH - 2.0 * EDGE - 8.0;
        let mut y = HELP_TOP + 19.0;
        for line in wrap(&self.note, NOTE, width).iter().take(HELP_LINES) {
            c.text(EDGE + 4.0, y, line, NOTE, TEXT);
            y += 21.0;
        }
        let (text, colour) = match &self.problem {
            Some(problem) => (problem, WARN),
            None => (&self.facts, DIM),
        };
        if let Some(line) = wrap(text, SMALL, width).first() {
            c.text(
                EDGE + 4.0,
                HELP_TOP + HELP_HEIGHT - 18.0,
                line,
                SMALL,
                colour,
            );
        }
    }
}

/// Draws `view`, for tests of what fills it; written as a bitmap into the
/// folder `LARP_PANEL_PICTURES` names, if it does.
pub fn draw_for_test(name: &str, view: &View) {
    super::save_picture(name, &view.draw(1.5));
}

/// Whether the menu's box holds the whole of `note`.
pub fn note_fits(note: &str) -> bool {
    wrap(note, NOTE, WIDTH - 2.0 * EDGE - 8.0).len() <= HELP_LINES
}

/// Whether a row holds `label`, and its value box `value`.
pub fn row_fits(label: &str, value: &str) -> bool {
    measure(label, STRONG) < VALUE_LEFT - EDGE - 10.0
        && measure(value, STRONG) < VALUE_WIDTH - 2.0 * ARROW_WIDTH
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(options: usize) -> View {
        let option = |i: usize| Row::Option {
            label: "Upscaling",
            value: "DLSS".into(),
            steps: i.is_multiple_of(2).then_some((1, 3)),
            changed: false,
        };
        let mut rows = vec![Row::Heading("Speed")];
        rows.extend((0..options).map(option));
        View {
            tabs: vec!["Graphics", "General"],
            rows,
            selected: 1,
            ..View::default()
        }
    }

    #[test]
    fn the_mouse_finds_tabs_rows_and_arrows() {
        let v = view(20);
        assert_eq!(v.hit((EDGE + 5.0, TITLE_HEIGHT + 10.0)), Some(Hit::Tab(0)));
        assert_eq!(v.hit((EDGE + 5.0, LIST_TOP + 5.0)), None, "a heading");
        let y = LIST_TOP + ROW_HEIGHT * 1.5;
        assert_eq!(v.hit((EDGE, y)), Some(Hit::Row(1)));
        assert_eq!(v.hit((VALUE_LEFT + 5.0, y)), Some(Hit::Less(1)));
        assert_eq!(v.hit((WIDTH - EDGE - 5.0, y)), Some(Hit::More(1)));
        assert_eq!(
            v.hit((WIDTH - EDGE - 5.0, y + ROW_HEIGHT)),
            Some(Hit::Row(2)),
            "not changed here"
        );
        assert_eq!(v.hit((EDGE, HELP_TOP + 5.0)), None);
    }

    #[test]
    fn the_list_follows_the_selected_row() {
        let mut v = view(20);
        for selected in (1..=20).chain((1..=20).rev()) {
            v.selected = selected;
            v.follow();
            assert!((v.top..v.top + ROWS).contains(&selected));
        }
        assert_eq!(v.top, 0, "the heading above the first option shows");
    }
}
