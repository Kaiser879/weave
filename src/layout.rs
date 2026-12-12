use crate::model::{ColumnId, Model, Presentation, Scope, Width, WindowId, WorkspaceId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn intersection(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self::new(
            x,
            y,
            (self.x + self.width)
                .min(other.x + other.width)
                .saturating_sub(x)
                .max(0),
            (self.y + self.height)
                .min(other.y + other.height)
                .saturating_sub(y)
                .max(0),
        )
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    Minimal,
    Framed,
}

impl Chrome {
    pub fn for_viewport(self, width: u16, height: u16) -> Self {
        if width < 20 || height < 8 {
            Self::Minimal
        } else {
            self
        }
    }

    pub fn minimum_height(self) -> i32 {
        match self {
            Self::Minimal => 3,
            Self::Framed => 5,
        }
    }

    pub fn content(self, rect: Rect) -> Rect {
        match self {
            Self::Minimal => rect,
            Self::Framed if rect.width >= 4 && rect.height >= 4 => {
                Rect::new(rect.x + 1, rect.y + 1, rect.width - 2, rect.height - 2)
            }
            Self::Framed => rect,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Tile {
    pub window: WindowId,
    pub workspace: WorkspaceId,
    pub column: ColumnId,
    pub rect: Rect,
    pub clip: Rect,
}

#[derive(Clone, Debug)]
pub struct WorkspaceView {
    pub id: WorkspaceId,
    pub rect: Rect,
    pub clip: Rect,
    pub left_overflow: bool,
    pub right_overflow: bool,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub width: u16,
    pub height: u16,
    pub chrome: Chrome,
    pub tiles: Vec<Tile>,
    pub workspaces: Vec<WorkspaceView>,
}

pub fn reveal(start: i32, extent: i32, viewport: i32, offset: i32, center: bool) -> i32 {
    if center {
        start - (viewport - extent) / 2
    } else if extent > viewport || start < offset {
        start
    } else if start + extent > offset + viewport {
        start + extent - viewport
    } else {
        offset
    }
}

pub fn heights(weights: &[u32], height: i32, minimum: i32) -> Vec<i32> {
    if weights.is_empty() {
        return Vec::new();
    }
    let available = (height - weights.len() as i32 + 1).max(minimum * weights.len() as i32);
    let extras = available - minimum * weights.len() as i32;
    let total: u64 = weights.iter().map(|w| u64::from(*w)).sum();
    let mut result: Vec<i32> = weights
        .iter()
        .map(|w| minimum + (i64::from(extras) * i64::from(*w) / total as i64) as i32)
        .collect();
    let leftovers = available - result.iter().sum::<i32>();
    for value in result.iter_mut().take(leftovers as usize) {
        *value += 1;
    }
    result
}

fn widths(specs: &[Width], parent: i32) -> Vec<i32> {
    let automatic = specs.iter().filter(|w| **w == Width::Auto).count() as i32;
    let fixed: i32 = specs
        .iter()
        .filter(|w| **w != Width::Auto)
        .map(|w| w.cells(parent))
        .sum();
    let remaining = (parent - specs.len().saturating_sub(1) as i32 - fixed).max(0);
    let mut extra = if automatic > 0 {
        remaining % automatic
    } else {
        0
    };
    specs
        .iter()
        .map(|width| {
            if *width != Width::Auto {
                return width.cells(parent);
            }
            let bonus = i32::from(extra > 0);
            extra = (extra - 1).max(0);
            (remaining / automatic + bonus).max(12)
        })
        .collect()
}

pub fn compute(
    model: &mut Model,
    width: u16,
    height: u16,
    chrome: Chrome,
    always_center: bool,
) -> Layout {
    let chrome = chrome.for_viewport(width, height);
    let mut layout = Layout {
        width,
        height,
        chrome,
        tiles: Vec::new(),
        workspaces: Vec::new(),
    };
    let top = i32::from(height > 2);
    let viewport = Rect::new(0, top, i32::from(width), (i32::from(height) - top).max(1));
    if width == 0 || height == 0 {
        return layout;
    }
    if let Scope::Window(workspace, window) = model.scope {
        if let Some(ws) = model.workspace(workspace) {
            if let Some(column) = ws
                .columns
                .iter()
                .find(|c| c.windows.iter().any(|w| w.id == window))
            {
                layout.tiles.push(Tile {
                    window,
                    workspace,
                    column: column.id,
                    rect: viewport,
                    clip: viewport,
                });
                return layout;
            }
        }
    }
    let mut starts = Vec::new();
    let mut cursor: i32 = 0;
    let outer_specs: Vec<_> = model
        .shown
        .iter()
        .map(|id| model.workspace(*id).unwrap().width)
        .collect();
    let outer_widths = widths(&outer_specs, viewport.width);
    for (id, allocated) in model.shown.iter().zip(outer_widths) {
        let workspace_width = if model.scope == Scope::Workspace(*id) {
            viewport.width
        } else {
            allocated
        };
        starts.push((*id, cursor, workspace_width));
        cursor = cursor.saturating_add(workspace_width).saturating_add(1);
    }
    if model.scope == Scope::Overview {
        if outer_specs.contains(&Width::Auto) {
            model.outer_offset = model
                .outer_offset
                .clamp(0, (cursor - 1 - viewport.width).max(0));
        }
        if let Some((_, start, size)) = starts.iter().find(|(id, _, _)| Some(*id) == model.focused)
        {
            model.outer_offset = reveal(*start, *size, viewport.width, model.outer_offset, false);
        }
    }
    for (id, start, workspace_width) in starts {
        if model.scope != Scope::Overview && model.scope != Scope::Workspace(id) {
            continue;
        }
        let workspace_rect = if model.scope == Scope::Workspace(id) {
            viewport
        } else {
            Rect::new(
                start - model.outer_offset,
                viewport.y,
                workspace_width,
                viewport.height,
            )
        };
        let clip = workspace_rect.intersection(viewport);
        let workspace = model.workspaces.iter_mut().find(|ws| ws.id == id).unwrap();
        if workspace.presentation == Presentation::Focused && model.scope == Scope::Overview {
            if let Some(window) = workspace.window() {
                layout.tiles.push(Tile {
                    window: window.id,
                    workspace: id,
                    column: workspace.focused.unwrap(),
                    rect: workspace_rect,
                    clip,
                });
            }
            layout.workspaces.push(WorkspaceView {
                id,
                rect: workspace_rect,
                clip,
                left_overflow: false,
                right_overflow: false,
            });
            continue;
        }
        let mut column_starts = Vec::new();
        let mut column_x: i32 = 0;
        let column_specs: Vec<_> = workspace
            .columns
            .iter()
            .map(|column| column.width)
            .collect();
        for column_width in widths(&column_specs, workspace_width) {
            column_starts.push((column_x, column_width));
            column_x = column_x.saturating_add(column_width).saturating_add(1);
        }
        if column_specs.contains(&Width::Auto) && !always_center && !workspace.center_requested {
            workspace.offset = workspace
                .offset
                .clamp(0, (column_x - 1 - workspace_width).max(0));
        }
        if let Some(index) = workspace.column_index() {
            let (start, size) = column_starts[index];
            workspace.offset = reveal(
                start,
                size,
                workspace_width,
                workspace.offset,
                always_center || workspace.center_requested,
            );
            workspace.center_requested = false;
        }
        layout.workspaces.push(WorkspaceView {
            id,
            rect: workspace_rect,
            clip,
            left_overflow: workspace.offset > 0,
            right_overflow: column_x.saturating_sub(1) > workspace.offset + workspace_width,
        });
        for (column, (start, column_width)) in workspace.columns.iter_mut().zip(column_starts) {
            let weights: Vec<_> = column.windows.iter().map(|w| w.weight).collect();
            let sizes = heights(&weights, viewport.height, chrome.minimum_height());
            let mut y = 0;
            let focus_index = column
                .windows
                .iter()
                .position(|w| w.id == column.focused)
                .unwrap();
            let focus_y = sizes
                .iter()
                .take(focus_index)
                .map(|height| height + 1)
                .sum();
            column.vertical_offset = reveal(
                focus_y,
                sizes[focus_index],
                viewport.height,
                column.vertical_offset,
                false,
            );
            for (window, height) in column.windows.iter().zip(sizes) {
                layout.tiles.push(Tile {
                    window: window.id,
                    workspace: id,
                    column: column.id,
                    rect: Rect::new(
                        workspace_rect.x + start - workspace.offset,
                        viewport.y + y - column.vertical_offset,
                        column_width,
                        height,
                    ),
                    clip,
                });
                y += height + 1;
            }
        }
    }
    layout
}
