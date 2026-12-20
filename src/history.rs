//! A frozen, client-local view. Logical line starts and grapheme boundaries are
//! byte offsets in one immutable snapshot. Only the display rows change on resize.
use crate::{
    ui,
    wire::{Cell, Grid, Paint},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const MAX_TEXT: usize = 4 * 1024 * 1024;
pub const MAX_COPY: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub text: String,
    pub top: usize,
}

pub enum Effect {
    Stay,
    Live,
    Copy { text: String, clipboard: bool },
}

pub struct View {
    text: String,
    rows: Vec<usize>,
    width: u16,
    height: usize,
    first: usize,
    cursor: usize,
    anchor: Option<usize>,
    linewise: bool,
    query: String,
    editing: bool,
    matched: Option<Range<usize>>,
    message: String,
}

impl View {
    pub fn new(snapshot: Snapshot, width: u16, height: u16) -> Self {
        let mut view = Self {
            cursor: snapshot.top,
            text: snapshot.text,
            rows: vec![],
            width: 0,
            height: 0,
            first: 0,
            anchor: None,
            linewise: false,
            query: String::new(),
            editing: false,
            matched: None,
            message: String::new(),
        };
        view.resize(width, height);
        view.first = view.row().min(view.rows.len().saturating_sub(view.height));
        view
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.height = usize::from(height.saturating_sub(1)).max(1);
        if self.width != width {
            self.width = width;
            self.rows.clear();
            self.rows.push(0);
            let mut col = 0;
            for (i, g) in self.text.grapheme_indices(true) {
                if g == "\n" {
                    self.rows.push(i + 1);
                    col = 0;
                } else {
                    if col + g.width() > usize::from(width) && col > 0 {
                        self.rows.push(i);
                        col = 0;
                    }
                    col += g.width();
                }
            }
            // A soft wrap in the source may have split a grapheme.
            let start = self.rows[self.row()];
            self.cursor = start
                + self.text[start..]
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .take_while(|i| start + i <= self.cursor)
                    .last()
                    .unwrap_or(0);
        }
        self.reveal();
    }

    fn row(&self) -> usize {
        self.rows
            .partition_point(|&i| i <= self.cursor)
            .saturating_sub(1)
    }
    fn span(&self, row: usize) -> Range<usize> {
        let start = self.rows[row];
        let end = self.rows.get(row + 1).copied().unwrap_or(self.text.len());
        start..start + self.text[start..end].trim_end_matches('\n').len()
    }
    fn reveal(&mut self) {
        let row = self.row();
        self.first = self
            .first
            .min(row)
            .max((row + 1).saturating_sub(self.height))
            .min(self.rows.len().saturating_sub(self.height));
    }
    fn vertical(&mut self, delta: isize) {
        let row = self.row();
        let col = self.text[self.rows[row]..self.cursor].width();
        let span = self.span(row.saturating_add_signed(delta).min(self.rows.len() - 1));
        self.cursor = span.start;
        let mut x = 0;
        for (i, g) in self.text[span.clone()].grapheme_indices(true) {
            self.cursor = span.start + i;
            x += g.width();
            if x > col {
                break;
            }
        }
    }
    fn after(&self, i: usize) -> usize {
        i + self.text[i..].graphemes(true).next().map_or(0, str::len)
    }
    fn whole_lines(&self, start: usize, end: usize) -> Range<usize> {
        let left = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
        let right = self.text[end..]
            .find('\n')
            .map_or(self.text.len(), |i| end + i);
        left..right
    }
    fn selection(&self) -> Option<Range<usize>> {
        if let Some(a) = self.anchor {
            let (start, end) = (a.min(self.cursor), a.max(self.cursor));
            return Some(if self.linewise {
                self.whole_lines(start, end)
            } else {
                start..self.after(end)
            });
        }
        self.matched.clone()
    }
    pub fn selected_text(&self) -> Option<&str> {
        self.selection()
            .map(|range| &self.text[range])
            .filter(|s| !s.is_empty() && s.len() <= MAX_COPY)
    }

    fn search(&mut self, reverse: bool, initial: bool) {
        if self.query.is_empty() {
            return;
        }
        let boundary = if initial {
            self.cursor
        } else {
            self.after(self.cursor)
        };
        let found = if reverse {
            self.text[..self.cursor]
                .rfind(&self.query)
                .or_else(|| self.text.rfind(&self.query))
        } else {
            self.text[boundary..]
                .find(&self.query)
                .map(|i| boundary + i)
                .or_else(|| self.text.find(&self.query))
        };
        self.matched = None;
        if let Some(index) = found {
            // Expand a substring hit to whole graphemes, including combining marks.
            self.cursor = index;
            let start = self.rows[self.row()];
            self.cursor = start
                + self.text[start..]
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .take_while(|i| start + i <= index)
                    .last()
                    .unwrap_or(0);
            let mut end = self.cursor;
            while end < index + self.query.len() {
                end = self.after(end);
            }
            self.matched = Some(self.cursor..end);
            self.reveal();
        } else {
            self.message = "No matches".into();
        }
    }
    pub fn append(&mut self, text: &str) {
        if self.editing {
            for c in text.chars().filter(|c| !c.is_control()) {
                if self.query.len() + c.len_utf8() > 1024 {
                    break;
                }
                self.query.push(c);
            }
        }
    }
    pub fn key(&mut self, key: KeyEvent) -> Effect {
        use KeyCode::*;
        if matches!(key.code, Char('y' | 'Y')) && self.message == "No matches" {
            return Effect::Stay;
        }
        self.message.clear();
        if self.editing {
            match key.code {
                Esc => {
                    self.editing = false;
                    self.query.clear();
                }
                Enter => {
                    self.editing = false;
                    self.search(false, true);
                }
                Backspace => {
                    let n = self
                        .query
                        .grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(i, _)| i);
                    self.query.truncate(n);
                }
                Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.append(&c.to_string())
                }
                _ => {}
            }
            return Effect::Stay;
        }
        match key.code {
            Esc | Char('q') => return Effect::Live,
            Char('/') => {
                self.query.clear();
                self.matched = None;
                self.anchor = None;
                self.editing = true;
            }
            Char('n' | 'N') => self.search(key.code == Char('N'), false),
            Char('v' | 'V') => {
                self.linewise = key.code == Char('V');
                self.anchor = if self.anchor.is_some() {
                    None
                } else {
                    Some(self.cursor)
                };
                self.matched = None;
            }
            Char('y' | 'Y') => {
                let range = self
                    .selection()
                    .unwrap_or_else(|| self.whole_lines(self.cursor, self.cursor));
                if range.is_empty() {
                    self.message = "Empty selection".into();
                } else if range.len() > MAX_COPY {
                    self.message = "Selection exceeds 64 KiB".into();
                } else {
                    return Effect::Copy {
                        text: self.text[range].into(),
                        clipboard: key.code == Char('y'),
                    };
                }
            }
            code => {
                let span = self.span(self.row());
                match code {
                    Up | Char('k') => self.vertical(-1),
                    Down | Char('j') => self.vertical(1),
                    PageUp => self.vertical(-(self.height as isize)),
                    PageDown => self.vertical(self.height as isize),
                    Left | Char('h') => {
                        if let Some((i, _)) =
                            self.text[..self.cursor].grapheme_indices(true).next_back()
                        {
                            self.cursor = i;
                        }
                    }
                    Right | Char('l') => {
                        let next = self.after(self.cursor);
                        if next < self.text.len() {
                            self.cursor = next;
                        }
                    }
                    Home | Char('0') => self.cursor = span.start,
                    End | Char('$') => {
                        self.cursor = span.start
                            + self.text[span.clone()]
                                .grapheme_indices(true)
                                .next_back()
                                .map_or(0, |(i, _)| i)
                    }
                    Char('g') => self.cursor = 0,
                    Char('G') => self.cursor = *self.rows.last().unwrap(),
                    _ => return Effect::Stay,
                }
                self.matched = None;
                self.reveal();
            }
        }
        Effect::Stay
    }

    pub fn render(&self, grid: &mut Grid) {
        grid.image_assets.clear();
        grid.image_placements.clear();
        grid.cells.fill(Cell::blank());
        grid.cursor = None;
        let label = if self.editing {
            format!(" SEARCH /{}_", self.query)
        } else if !self.message.is_empty() {
            format!(" COPY  {}   / search   Esc live", self.message)
        } else if self.anchor.is_some() {
            " SELECT   arrows move   y copy   Y buffer only   Esc live".into()
        } else if self.matched.is_some() {
            format!(
                " MATCH   n/N next/prev   y copy   v select   Esc live   /{}",
                self.query
            )
        } else {
            " COPY   / search   v select   V lines   y copy   Y buffer only   Esc live".into()
        };
        ui::text(
            grid,
            (0, 0),
            grid.width,
            &label,
            &Paint::Indexed(0),
            &Paint::Indexed(6),
            true,
        );
        let selected = self.selection();
        for (y, row) in (self.first..self.rows.len()).take(self.height).enumerate() {
            let span = self.span(row);
            let line = &self.text[span.clone()];
            ui::text(
                grid,
                (0, y as u16 + 1),
                grid.width,
                line,
                &Paint::Default,
                &Paint::Default,
                false,
            );
            let mut x = 0;
            for (i, g) in line.grapheme_indices(true) {
                if x < usize::from(grid.width)
                    && selected
                        .as_ref()
                        .is_some_and(|r| r.contains(&(span.start + i)))
                {
                    let cell = &mut grid.cells[(y + 1) * usize::from(grid.width) + x];
                    cell.attrs |= 8;
                }
                x += g.width();
            }
            if row == self.row() {
                let col = self.text[span.start..self.cursor]
                    .width()
                    .min(usize::from(grid.width - 1));
                grid.cursor = Some((col as u16, y as u16 + 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(text: &str) -> View {
        View::new(
            Snapshot {
                text: text.into(),
                top: 0,
            },
            12,
            4,
        )
    }
    fn press(v: &mut View, c: char) -> Effect {
        v.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }
    fn find(v: &mut View, q: &str) {
        press(v, '/');
        v.append(q);
        v.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    #[test]
    fn matches_cycle_and_selection_survives_reflow() {
        let mut v = view("one 界e\u{301}\nnext 界e\u{301}\nend");
        find(&mut v, "界e");
        assert_eq!(v.selected_text(), Some("界e\u{301}"));
        let first = v.cursor;
        press(&mut v, 'n');
        assert!(v.cursor > first);
        press(&mut v, 'N');
        assert_eq!(v.cursor, first);
        press(&mut v, 'v');
        press(&mut v, 'l');
        v.resize(3, 2);
        assert_eq!(v.selected_text(), Some("界e\u{301}"));
        press(&mut v, 'l');
        press(&mut v, 'l');
        v.resize(80, 24);
        assert_eq!(v.selected_text(), Some("界e\u{301}\nn"));
        assert!(matches!(
            press(&mut v, 'Y'),
            Effect::Copy {
                clipboard: false,
                ..
            }
        ));
    }
    #[test]
    fn line_selection_uses_logical_lines_and_copies_in_order() {
        let mut v = view("first long wrapped line\nsecond\nlast");
        find(&mut v, "second");
        press(&mut v, 'V');
        press(&mut v, 'k');
        assert_eq!(v.selected_text(), Some("first long wrapped line\nsecond"));
        assert!(matches!(
            press(&mut v, 'y'),
            Effect::Copy {
                clipboard: true,
                ..
            }
        ));
        find(&mut v, "absent");
        assert!(v.selected_text().is_none());
        assert_eq!(v.message, "No matches");
        assert!(matches!(press(&mut v, 'y'), Effect::Stay));
    }
    #[test]
    fn oversized_copy_stays_in_view() {
        let mut v = view(&"x".repeat(MAX_COPY + 1));
        assert!(matches!(press(&mut v, 'y'), Effect::Stay));
        assert!(v.message.contains("64 KiB"));
    }
}
