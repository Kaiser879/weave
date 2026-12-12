use serde::{Deserialize, Serialize};
use std::io::Write;

use anyhow::Result;
use crossterm::{
    cursor, queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
};

use crate::layout::{Chrome, Layout, Rect, Tile};
use crate::model::{Fixture, Model, Presentation, Scope};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Charcoal,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text,
    Muted,
    Focus,
    Success,
    Warning,
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub character: char,
    pub ink: Ink,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub cells: Vec<Cell>,
}

impl Frame {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            cells: vec![
                Cell {
                    character: ' ',
                    ink: Ink::Text
                };
                usize::from(width) * usize::from(height)
            ],
        }
    }

    fn put(&mut self, x: i32, y: i32, character: char, ink: Ink, clip: Rect) {
        if x >= 0
            && y >= 0
            && x < i32::from(self.width)
            && y < i32::from(self.height)
            && clip.contains(x, y)
        {
            self.cells[y as usize * usize::from(self.width) + x as usize] = Cell { character, ink };
        }
    }

    fn text(&mut self, x: i32, y: i32, text: &str, ink: Ink, clip: Rect) {
        for (index, character) in text.chars().enumerate() {
            self.put(x + index as i32, y, character, ink, clip);
        }
    }

    pub fn plain(&self) -> String {
        if self.width == 0 {
            return String::new();
        }
        self.cells
            .chunks(usize::from(self.width))
            .map(|row| {
                let mut line: String = row.iter().map(|cell| cell.character).collect();
                line.push('\n');
                line
            })
            .collect()
    }

    pub fn write(&self, output: &mut impl Write, theme: Theme) -> Result<()> {
        let (background, _) = colors(theme, Ink::Text);
        queue!(output, SetBackgroundColor(background), cursor::Hide)?;
        let mut previous = None;
        for y in 0..self.height {
            queue!(output, cursor::MoveTo(0, y))?;
            for x in 0..self.width {
                let cell = self.cells[usize::from(y) * usize::from(self.width) + usize::from(x)];
                if previous != Some(cell.ink) {
                    queue!(output, SetForegroundColor(colors(theme, cell.ink).1))?;
                    previous = Some(cell.ink);
                }
                queue!(output, Print(cell.character))?;
            }
        }
        queue!(output, ResetColor)?;
        output.flush()?;
        Ok(())
    }
}

fn colors(theme: Theme, ink: Ink) -> (Color, Color) {
    let (background, text, muted, focus) = match theme {
        Theme::Charcoal => (
            Color::Rgb {
                r: 20,
                g: 23,
                b: 29,
            },
            Color::Rgb {
                r: 230,
                g: 227,
                b: 218,
            },
            Color::Rgb {
                r: 120,
                g: 130,
                b: 145,
            },
            Color::Rgb {
                r: 102,
                g: 150,
                b: 255,
            },
        ),
        Theme::Light => (
            Color::Rgb {
                r: 246,
                g: 244,
                b: 238,
            },
            Color::Rgb {
                r: 33,
                g: 39,
                b: 49,
            },
            Color::Rgb {
                r: 100,
                g: 110,
                b: 124,
            },
            Color::Rgb {
                r: 37,
                g: 82,
                b: 195,
            },
        ),
    };
    let foreground = match ink {
        Ink::Text => text,
        Ink::Muted => muted,
        Ink::Focus => focus,
        Ink::Success => {
            if theme == Theme::Light {
                Color::Rgb {
                    r: 34,
                    g: 110,
                    b: 65,
                }
            } else {
                Color::Rgb {
                    r: 130,
                    g: 190,
                    b: 150,
                }
            }
        }
        Ink::Warning => {
            if theme == Theme::Light {
                Color::Rgb {
                    r: 130,
                    g: 85,
                    b: 10,
                }
            } else {
                Color::Rgb {
                    r: 221,
                    g: 180,
                    b: 103,
                }
            }
        }
        Ink::Background => background,
    };
    (background, foreground)
}

pub fn compose(
    model: &Model,
    layout: &Layout,
    tiles: &[Tile],
    ascii: bool,
    overlay: Option<&str>,
    notice: &str,
) -> Frame {
    compose_internal(model, layout, tiles, ascii, overlay, notice, true)
}

pub fn compose_chrome(
    model: &Model,
    layout: &Layout,
    tiles: &[Tile],
    ascii: bool,
    notice: &str,
) -> Frame {
    compose_internal(model, layout, tiles, ascii, None, notice, false)
}

fn compose_internal(
    model: &Model,
    layout: &Layout,
    tiles: &[Tile],
    ascii: bool,
    overlay: Option<&str>,
    notice: &str,
    fixtures: bool,
) -> Frame {
    let mut frame = Frame::new(layout.width, layout.height);
    let screen = Rect::new(0, 0, i32::from(layout.width), i32::from(layout.height));
    for tile in tiles {
        let Some(workspace) = model.workspace(tile.workspace) else {
            continue;
        };
        let Some(window) = workspace
            .columns
            .iter()
            .flat_map(|c| &c.windows)
            .find(|w| w.id == tile.window)
        else {
            continue;
        };
        let active = model.focused_window() == Some(window.id);
        let ink = if active { Ink::Focus } else { Ink::Muted };
        let content = layout.chrome.content(tile.rect);
        let clip = tile.clip.intersection(screen).intersection(tile.rect);
        let final_tile = layout
            .tiles
            .iter()
            .find(|t| t.window == tile.window)
            .unwrap_or(tile);
        let logical_content = layout.chrome.content(final_tile.rect);
        let content_clip = clip.intersection(content);
        for y in content_clip.y..content_clip.y + content_clip.height {
            if !fixtures {
                break;
            }
            let row = y - content.y;
            let (text, text_ink) =
                fixture_line(window.fixture, row, logical_content.width, window.id.0);
            // A final-size fake grid is clipped, never stretched, during motion.
            let grid_clip = content_clip.intersection(Rect::new(
                content.x,
                content.y,
                logical_content.width,
                logical_content.height,
            ));
            frame.text(content.x, y, &text, text_ink, grid_clip);
        }
        if layout.chrome == Chrome::Framed && tile.rect.width >= 4 && tile.rect.height >= 4 {
            let (horizontal, vertical, tl, tr, bl, br) = if ascii {
                ('-', '|', '+', '+', '+', '+')
            } else {
                (
                    if active { '━' } else { '─' },
                    if active { '┃' } else { '│' },
                    '╭',
                    '╮',
                    '╰',
                    '╯',
                )
            };
            for x in tile.rect.x..tile.rect.x + tile.rect.width {
                frame.put(x, tile.rect.y, horizontal, ink, clip);
                frame.put(x, tile.rect.y + tile.rect.height - 1, horizontal, ink, clip);
            }
            for y in tile.rect.y..tile.rect.y + tile.rect.height {
                frame.put(tile.rect.x, y, vertical, ink, clip);
                frame.put(tile.rect.x + tile.rect.width - 1, y, vertical, ink, clip);
            }
            frame.put(tile.rect.x, tile.rect.y, tl, ink, clip);
            frame.put(
                tile.rect.x + tile.rect.width - 1,
                tile.rect.y,
                tr,
                ink,
                clip,
            );
            frame.put(
                tile.rect.x,
                tile.rect.y + tile.rect.height - 1,
                bl,
                ink,
                clip,
            );
            frame.put(
                tile.rect.x + tile.rect.width - 1,
                tile.rect.y + tile.rect.height - 1,
                br,
                ink,
                clip,
            );
            let marker = if active { "*" } else { " " };
            let title = format!(" {marker} {} / {} ", workspace.name, window.fixture.title());
            let title_clip = clip.intersection(Rect::new(
                tile.rect.x + 1,
                tile.rect.y,
                tile.rect.width - 2,
                1,
            ));
            frame.text(tile.rect.x + 2, tile.rect.y, &title, ink, title_clip);
        } else if layout.chrome == Chrome::Minimal {
            let x = tile.rect.x + tile.rect.width;
            for y in tile.rect.y..tile.rect.y + tile.rect.height {
                frame.put(x, y, if ascii { '|' } else { '│' }, ink, tile.clip);
            }
            let y = tile.rect.y + tile.rect.height;
            for x in tile.rect.x..tile.rect.x + tile.rect.width {
                frame.put(x, y, if ascii { '-' } else { '─' }, ink, tile.clip);
            }
        }
    }
    if layout.tiles.is_empty() {
        let label = if model.focused.is_some() {
            if fixtures {
                "Empty workspace. n creates a fixture window."
            } else {
                "Empty workspace. Prefix+n opens a shell."
            }
        } else {
            if fixtures {
                "No workspaces displayed. a reveals dev and ops."
            } else {
                "No workspaces displayed. Prefix+w opens the picker."
            }
        };
        frame.text(
            2,
            3.min(i32::from(layout.height) - 1),
            label,
            Ink::Muted,
            screen,
        );
    }
    if layout.height > 2 && layout.width < 40 {
        let current = model.current().map_or("empty", |ws| ws.name.as_str());
        frame.text(
            0,
            0,
            &format!("*{current} | h/l columns H/L workspaces"),
            Ink::Focus,
            screen,
        );
    } else if layout.height > 2 {
        frame.text(1, 0, "weave", Ink::Focus, screen);
        let mut x = 8;
        for workspace in &model.workspaces {
            let selected = model.focused == Some(workspace.id);
            let marker = if selected {
                "*"
            } else if model.shown.contains(&workspace.id) {
                "+"
            } else {
                "-"
            };
            let presentation = if workspace.presentation == Presentation::Focused {
                "one"
            } else {
                "tile"
            };
            let text = format!("{marker}{}:{presentation}  ", workspace.name);
            frame.text(
                x,
                0,
                &text,
                if selected { Ink::Focus } else { Ink::Muted },
                screen,
            );
            x += text.len() as i32;
        }
        let scope = match model.scope {
            Scope::Overview => "columns / workspaces",
            Scope::Workspace(_) => "workspace zoom",
            Scope::Window(..) => "window zoom",
        };
        let badge = format!("FIXTURE | {scope} | ?");
        if x + badge.len() as i32 + 2 < i32::from(layout.width) {
            frame.text(
                i32::from(layout.width) - badge.len() as i32 - 1,
                0,
                &badge,
                Ink::Muted,
                screen,
            );
        }
    }
    for view in &layout.workspaces {
        if view.clip.width > 0 {
            let y = view.rect.y;
            if view.left_overflow {
                frame.put(
                    view.clip.x,
                    y,
                    if ascii { '<' } else { '‹' },
                    Ink::Warning,
                    view.clip,
                );
            }
            if view.right_overflow {
                frame.put(
                    view.clip.x + view.clip.width - 1,
                    y,
                    if ascii { '>' } else { '›' },
                    Ink::Warning,
                    view.clip,
                );
            }
            if model.focused == Some(view.id)
                && model
                    .workspace(view.id)
                    .is_some_and(|ws| ws.columns.is_empty())
            {
                frame.text(
                    view.clip.x + 1,
                    view.clip.y + 1,
                    if fixtures {
                        "* Empty. n opens a window."
                    } else {
                        "* Empty. Prefix+n opens a shell."
                    },
                    Ink::Focus,
                    view.clip,
                );
            }
        }
    }
    if !notice.is_empty() {
        let y = i32::from(layout.height) - 1;
        for x in 0..i32::from(layout.width) {
            frame.put(x, y, ' ', Ink::Background, screen);
        }
        frame.text(1, y, notice, Ink::Warning, screen);
    }
    if let Some(overlay) = overlay {
        panel(&mut frame, overlay, screen, ascii);
    }
    if ascii {
        for cell in &mut frame.cells {
            if !cell.character.is_ascii() {
                cell.character = if cell.character == '·' { ':' } else { '-' };
            }
        }
    }
    frame
}

fn panel(frame: &mut Frame, text: &str, screen: Rect, ascii: bool) {
    let lines: Vec<_> = text.lines().collect();
    let width = 64.min(screen.width.saturating_sub(4)).max(1);
    let height = (lines.len() as i32 + 4)
        .min(screen.height.saturating_sub(2))
        .max(1);
    let rect = Rect::new(
        (screen.width - width) / 2,
        (screen.height - height) / 2,
        width,
        height,
    );
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            frame.put(x, y, ' ', Ink::Text, screen);
        }
    }
    for x in rect.x..rect.x + rect.width {
        frame.put(x, rect.y, if ascii { '-' } else { '─' }, Ink::Focus, screen);
        frame.put(
            x,
            rect.y + rect.height - 1,
            if ascii { '-' } else { '─' },
            Ink::Focus,
            screen,
        );
    }
    for y in rect.y + 1..rect.y + rect.height - 1 {
        frame.put(rect.x, y, if ascii { '|' } else { '│' }, Ink::Focus, screen);
        frame.put(
            rect.x + rect.width - 1,
            y,
            if ascii { '|' } else { '│' },
            Ink::Focus,
            screen,
        );
    }
    for (row, line) in lines.iter().enumerate() {
        frame.text(
            rect.x + 2,
            rect.y + 2 + row as i32,
            line,
            if row == 0 { Ink::Focus } else { Ink::Text },
            rect.intersection(screen),
        );
    }
}

fn fixture_line(fixture: Fixture, row: i32, width: i32, id: u64) -> (String, Ink) {
    let text = match fixture {
        Fixture::Editor => {
            let lines = [
                "  1  use weave::layout;",
                "  2",
                "  3  fn main() {",
                "  4      let view = layout::scrolling();",
                "  5      view.focus(\"dev\");",
                "  6  }",
                "  7",
                "  8  // One strip. Stable column widths.",
            ];
            lines.get(row as usize).copied().unwrap_or("~").to_owned()
        }
        Fixture::Shell => match row {
            0 => "~/projects/weave  main".into(),
            1 => "$ cargo test".into(),
            2 => "   Compiling weave v0.1.0".into(),
            4 => "running layout fixtures".into(),
            5 => "test scrolling ... ok".into(),
            6 => "test stack ... ok".into(),
            8 => "test result: ok".into(),
            10 => "$ _".into(),
            _ => String::new(),
        },
        Fixture::Logs => match row {
            0 => "service / api-gateway".into(),
            1 => format!("window {id} | deterministic fixture"),
            2 => "------------------------------------".into(),
            row if row >= 3 => format!(
                "12:{:02}:00  INFO  request={}  status=200",
                (row - 3) % 60,
                1400 + row
            ),
            _ => String::new(),
        },
    };
    let ink = match fixture {
        Fixture::Editor if [0, 2, 3, 4, 5].contains(&row) => Ink::Focus,
        Fixture::Editor => Ink::Muted,
        Fixture::Shell if [5, 6, 8].contains(&row) => Ink::Success,
        Fixture::Logs if row >= 3 => Ink::Success,
        _ => Ink::Text,
    };
    (text.chars().take(width.max(0) as usize).collect(), ink)
}
