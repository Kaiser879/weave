use crate::{
    config::Config,
    model::{Model, Scope, WindowId},
    wire::{Cell, Grid, Navigation, Paint},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn sidebar_width(config: &Config, width: u16, height: u16) -> u16 {
    if config.sidebar && config.chrome == "framed" && width >= 96 && height >= 12 {
        24
    } else {
        0
    }
}

pub fn footer_height(config: &Config, height: u16) -> u16 {
    u16::from(config.chrome == "framed" && height >= 8)
}

pub struct Terminal {
    pub id: WindowId,
    pub workspace: crate::model::WorkspaceId,
    pub title: String,
    pub hidden: bool,
    pub status: Option<String>,
    pub attention: Option<String>,
}

pub struct Row {
    label: String,
    args: Vec<String>,
    active: bool,
    heading: bool,
}

pub fn text(
    grid: &mut Grid,
    position: (u16, u16),
    width: u16,
    value: &str,
    fg: &Paint,
    bg: &Paint,
    bold: bool,
) {
    let (x, y) = position;
    if y >= grid.height {
        return;
    }
    let fitted = crate::text::fit(value, usize::from(width.min(grid.width.saturating_sub(x))));
    let mut col = x;
    for grapheme in fitted.graphemes(true) {
        let cells = grapheme.width() as u16;
        if cells == 0 {
            continue;
        }
        for offset in 0..cells {
            grid.cells[usize::from(y) * usize::from(grid.width) + usize::from(col + offset)] =
                Cell {
                    text: if offset == 0 {
                        grapheme.to_owned()
                    } else {
                        String::new()
                    },
                    fg: fg.clone(),
                    bg: bg.clone(),
                    attrs: u16::from(bold),
                    wide: cells == 2 && offset == 0,
                    spacer: offset > 0,
                };
        }
        col += cells;
    }
}

fn rows(model: &Model, titles: &[Terminal]) -> Vec<Row> {
    let mut rows = vec![];
    for ws in &model.workspaces {
        if !rows.is_empty() {
            rows.push(Row {
                label: String::new(),
                args: vec![],
                active: false,
                heading: false,
            });
        }
        let count = ws.columns.iter().map(|c| c.windows.len()).sum::<usize>()
            + titles
                .iter()
                .filter(|t| t.workspace == ws.id && t.hidden)
                .count();
        let attention = titles
            .iter()
            .filter(|t| t.workspace == ws.id && t.attention.is_some())
            .count();
        rows.push(Row {
            label: format!(
                "{} {}  {}{}",
                if model.focused == Some(ws.id) {
                    "*"
                } else if model.shown.contains(&ws.id) {
                    "+"
                } else {
                    " "
                },
                ws.name,
                count,
                if attention > 0 {
                    format!(" !{attention}")
                } else {
                    String::new()
                }
            ),
            args: vec!["workspace".into(), "focus".into(), format!("w{}", ws.id.0)],
            active: model.focused == Some(ws.id),
            heading: true,
        });
        for column in &ws.columns {
            for window in &column.windows {
                let terminal = titles.iter().find(|t| t.id == window.id);
                let title = terminal.map(|t| t.title.as_str()).unwrap_or("terminal");
                let status = terminal
                    .and_then(|t| t.status.as_deref())
                    .map(|status| format!(" [{status}]"))
                    .unwrap_or_default();
                rows.push(Row {
                    label: format!(
                        " {} {} t{} {}{status}",
                        if terminal.is_some_and(|t| t.attention.is_some()) {
                            "!"
                        } else {
                            " "
                        },
                        if model.focused_window() == Some(window.id) {
                            ">"
                        } else {
                            " "
                        },
                        window.id.0,
                        title
                    ),
                    args: vec!["window".into(), "focus".into(), format!("t{}", window.id.0)],
                    active: model.focused_window() == Some(window.id),
                    heading: false,
                });
            }
        }
        for terminal in titles.iter().filter(|t| t.hidden && t.workspace == ws.id) {
            let status = terminal
                .status
                .as_deref()
                .map(|status| format!(" [{status}]"))
                .unwrap_or_default();
            rows.push(Row {
                label: format!(
                    " {}   t{} {} [hidden]{status}",
                    if terminal.attention.is_some() {
                        "!"
                    } else {
                        " "
                    },
                    terminal.id.0,
                    terminal.title
                ),
                args: vec![
                    "window".into(),
                    "show".into(),
                    format!("t{}", terminal.id.0),
                ],
                active: false,
                heading: false,
            });
        }
    }
    rows
}

pub fn decorate(grid: &mut Grid, model: &Model, config: &Config, name: &str, titles: &[Terminal]) {
    let light = config.theme == "light";
    let indexed = matches!(config.theme.as_str(), "ansi16" | "inherit");
    let bg = if indexed {
        Paint::Default
    } else if light {
        Paint::Rgb(239, 242, 247)
    } else {
        Paint::Rgb(21, 25, 35)
    };
    let fg = if indexed {
        Paint::Indexed(7)
    } else if light {
        Paint::Rgb(35, 43, 58)
    } else {
        Paint::Rgb(209, 218, 234)
    };
    let muted = if indexed {
        Paint::Indexed(8)
    } else if light {
        Paint::Rgb(100, 112, 131)
    } else {
        Paint::Rgb(107, 123, 149)
    };
    let accent = if indexed {
        Paint::Indexed(6)
    } else if light {
        Paint::Rgb(22, 100, 135)
    } else {
        Paint::Rgb(112, 211, 218)
    };
    let selected_bg = if indexed {
        Paint::Indexed(4)
    } else if light {
        Paint::Rgb(210, 227, 238)
    } else {
        Paint::Rgb(33, 55, 68)
    };
    let key = |name| crate::actions::configured_key(&config.keybindings, name);
    let prefix = format!("^{}", char::from(b'A' + config.prefix - 1));
    let hint_for = |name, label| key(name).map(|k| format!("{prefix} {k} {label}"));
    let sidebar = sidebar_width(config, grid.width, grid.height);
    let rows = rows(model, titles);
    let cap = usize::from(grid.height.saturating_sub(8));
    let selected = rows
        .iter()
        .position(|r| r.active && !r.heading)
        .or_else(|| rows.iter().position(|r| r.active))
        .unwrap_or(0);
    let start = selected.saturating_sub(cap.saturating_sub(1));
    if grid.height > 2 {
        text(
            grid,
            (0, 0),
            grid.width,
            &format!(" weave / {name}"),
            &fg,
            &bg,
            true,
        );
        let mode = match model.scope {
            Scope::Overview => "TILE",
            Scope::Workspace(_) => "WORKSPACE",
            Scope::Window(..) => "ZOOM",
        };
        let hint = key("help").map_or_else(
            || format!(" {mode} "),
            |k| format!(" {mode}  |  {prefix} {k} "),
        );
        let hint_width = hint.width() as u16;
        if grid.width > 48 {
            text(
                grid,
                (grid.width - hint_width, 0),
                hint_width,
                &hint,
                &accent,
                &bg,
                false,
            );
        }
        if sidebar == 0 && grid.width > 48 {
            let label = model.current().map(|w| w.name.as_str()).unwrap_or("empty");
            text(
                grid,
                (24, 0),
                grid.width.saturating_sub(48),
                label,
                &accent,
                &bg,
                true,
            );
        }
    }
    if sidebar > 0 {
        for y in 1..grid.height {
            text(grid, (0, y), sidebar, "", &muted, &bg, false);
        }
        text(grid, (2, 2), sidebar - 4, "WORKSPACES", &muted, &bg, true);
        for (i, row) in rows.iter().skip(start).take(cap).enumerate() {
            let y = 4 + i as u16;
            text(
                grid,
                (1, y),
                sidebar - 2,
                &row.label,
                if row.active {
                    &accent
                } else if row.heading {
                    &fg
                } else {
                    &muted
                },
                if row.active && !row.heading {
                    &selected_bg
                } else {
                    &bg
                },
                row.heading,
            );
        }

        text(
            grid,
            (2, grid.height - 3),
            sidebar - 4,
            &hint_for("spawn", " new terminal").unwrap_or_default(),
            &muted,
            &bg,
            false,
        );
        text(
            grid,
            (2, grid.height - 2),
            sidebar - 4,
            &hint_for("navigator", " navigate").unwrap_or_default(),
            &muted,
            &bg,
            false,
        );
    }
    for (i, row) in rows.iter().enumerate() {
        if row.args.is_empty() {
            continue;
        }
        let visible = sidebar > 0 && i >= start && i < start + cap;
        grid.navigation.push(Navigation {
            label: row.label.clone(),
            x: 0,
            y: if visible { 4 + (i - start) as u16 } else { 0 },
            width: sidebar,
            height: u16::from(visible),
            args: row.args.clone(),
        });
    }

    if footer_height(config, grid.height) > 0 {
        let mut hints: Vec<_> = [
            hint_for("spawn", "new"),
            hint_for("navigator", "navigate"),
            hint_for("palette", "actions"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if titles.iter().any(|terminal| terminal.attention.is_some()) {
            if let Some(hint) = hint_for("next-attention", "attention") {
                hints.push(hint);
            }
        }
        let hints = hints.join("  ");
        let mut label = format!(" {} terminals", titles.len());
        if !hints.is_empty() {
            label.push_str("  |  ");
            label.push_str(&hints);
        }
        text(
            grid,
            (0, grid.height - 1),
            grid.width,
            &label,
            &muted,
            &bg,
            false,
        );
    }
    if config.ascii {
        for y in 0..grid.height {
            for x in 0..grid.width {
                if y == 0
                    || x < sidebar
                    || (footer_height(config, grid.height) > 0 && y == grid.height - 1)
                {
                    let c =
                        &mut grid.cells[usize::from(y) * usize::from(grid.width) + usize::from(x)];
                    if c.spacer {
                        c.text = " ".into();
                    } else {
                        c.text = if c.text.is_ascii() {
                            c.text.clone()
                        } else {
                            "?".into()
                        };
                    }
                    c.wide = false;
                    c.spacer = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Action;

    #[test]
    fn sidebar_keeps_the_focused_terminal_clickable_when_the_list_overflows() {
        let mut model = Model::demo();
        for _ in 0..20 {
            model.apply(Action::Spawn, 24).unwrap();
        }
        let target = format!("t{}", model.focused_window().unwrap().0);
        let mut grid = Grid {
            width: 100,
            height: 24,
            cells: vec![Cell::blank(); 2400],
            cursor: None,
            mode: 0,
            focused: model.focused_window(),
            scrollback: None,
            history_available: false,
            workspaces: vec![],
            regions: vec![],
            navigation: vec![],
            image_assets: vec![],
            image_placements: vec![],
        };
        let config = Config {
            theme: "ansi16".into(),
            ..Config::default()
        };
        decorate(&mut grid, &model, &config, "test", &[]);
        assert!(
            grid.navigation
                .iter()
                .any(|r| r.args == ["window", "focus", target.as_str()])
        );
        assert!(
            grid.navigation
                .iter()
                .all(|r| (r.height == 0 || (r.y >= 4 && r.y < grid.height - 3))
                    && r.x + r.width <= grid.width)
        );
        assert!(
            grid.cells
                .iter()
                .all(|c| !matches!(c.fg, Paint::Rgb(..)) && !matches!(c.bg, Paint::Rgb(..)))
        );
        assert_eq!(sidebar_width(&config, 80, 24), 0);
        assert_eq!(sidebar_width(&config, 100, 24), 24);
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn wide_labels_reserve_cells_and_rtl_stays_in_logical_order() {
        let mut grid = Grid {
            width: 8,
            height: 1,
            cells: vec![Cell::blank(); 8],
            cursor: None,
            mode: 0,
            focused: None,
            scrollback: None,
            history_available: false,
            workspaces: vec![],
            regions: vec![],
            navigation: vec![],
            image_assets: vec![],
            image_placements: vec![],
        };
        text(
            &mut grid,
            (0, 0),
            8,
            "中文 e\u{301}",
            &Paint::Default,
            &Paint::Default,
            false,
        );
        assert_eq!(grid.cells[0].text, "中");
        assert!(grid.cells[0].wide && grid.cells[1].spacer);
        assert_eq!(grid.cells[2].text, "文");
        assert!(grid.cells[2].wide && grid.cells[3].spacer);
        assert_eq!(grid.cells[5].text, "e\u{301}");
        text(
            &mut grid,
            (0, 0),
            8,
            "مرحبا",
            &Paint::Default,
            &Paint::Default,
            false,
        );
        assert_eq!(
            grid.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>(),
            "مرحبا   "
        );
        assert!(grid.cells.iter().all(|c| !c.spacer && !c.wide));
    }
}
