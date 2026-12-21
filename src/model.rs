use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkspaceId(pub u64);
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ColumnId(pub u64);
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WindowId(pub u64);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Auto,
    Fraction(u16, u16),
    Cells(u16),
}

impl Width {
    pub fn cells(self, parent: i32) -> i32 {
        match self {
            Self::Auto => parent.max(12),
            Self::Fraction(n, d) if n == d => parent.max(12),
            Self::Fraction(n, d) => ((parent - 1).max(0) * i32::from(n) / i32::from(d)).max(12),
            Self::Cells(cells) => i32::from(cells).max(12),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixture {
    Editor,
    Shell,
    Logs,
}

impl Fixture {
    pub fn title(self) -> &'static str {
        match self {
            Self::Editor => "nvim · src/main.rs",
            Self::Shell => "shell",
            Self::Logs => "service logs",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Window {
    pub id: WindowId,
    pub fixture: Fixture,
    pub weight: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Column {
    pub id: ColumnId,
    pub windows: Vec<Window>,
    pub focused: WindowId,
    pub width: Width,
    pub saved_width: Option<Width>,
    pub vertical_offset: i32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presentation {
    Tiled,
    Focused,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub columns: Vec<Column>,
    pub focused: Option<ColumnId>,
    pub width: Width,
    pub presentation: Presentation,
    pub offset: i32,
    pub center_requested: bool,
}

impl Workspace {
    pub fn column_index(&self) -> Option<usize> {
        self.columns
            .iter()
            .position(|col| Some(col.id) == self.focused)
    }

    pub fn window(&self) -> Option<&Window> {
        let column = &self.columns[self.column_index()?];
        column
            .windows
            .iter()
            .find(|window| window.id == column.focused)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Overview,
    Workspace(WorkspaceId),
    Window(WorkspaceId, WindowId),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RestorePoint {
    pub scope: Scope,
    pub focused: Option<WorkspaceId>,
    pub outer_offset: i32,
    pub offsets: Vec<WorkspaceOffsets>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WorkspaceOffsets {
    pub workspace: WorkspaceId,
    pub horizontal: i32,
    pub focused_window: Option<WindowId>,
    pub columns: Vec<(ColumnId, i32)>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Model {
    pub workspaces: Vec<Workspace>,
    pub shown: Vec<WorkspaceId>,
    pub focused: Option<WorkspaceId>,
    pub outer_offset: i32,
    pub scope: Scope,
    pub restore: Vec<RestorePoint>,
    pub(crate) next_id: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub enum Action {
    Column(i32),
    Window(i32),
    Workspace(i32),
    Spawn,
    Close,
    Consume,
    Expel,
    MoveColumn(i32),
    MoveWindow(i32),
    CycleWidth,
    SetWidth(Width),
    WorkspaceWidth(Width),
    Height(i32),
    Maximize,
    Center,
    Present,
    ZoomWindow,
    ZoomWorkspace,
    Restore,
    ShowAll,
    HideWorkspace,
    Attention(i32),
    Acknowledge,
    Popup,
    DismissPopup,
}

impl Model {
    pub fn empty() -> Self {
        Self {
            workspaces: Vec::new(),
            shown: Vec::new(),
            focused: None,
            outer_offset: 0,
            scope: Scope::Overview,
            restore: Vec::new(),
            next_id: 1,
        }
    }
    pub fn demo() -> Self {
        let mut model = Self::empty();
        for (name, fixture) in [("dev", Fixture::Editor), ("ops", Fixture::Logs)] {
            let id = WorkspaceId(model.id());
            model.workspaces.push(Workspace {
                id,
                name: name.into(),
                columns: Vec::new(),
                focused: None,
                width: Width::Fraction(1, 2),
                presentation: Presentation::Tiled,
                offset: 0,
                center_requested: false,
            });
            model.shown.push(id);
            model.focused = Some(id);
            model.spawn(fixture);
            model.spawn(Fixture::Shell);
            for column in &mut model.current_mut().unwrap().columns {
                column.width = Width::Fraction(1, 2);
            }
            let workspace = model.current_mut().unwrap();
            workspace.focused = Some(workspace.columns[0].id);
        }
        model.focused = model.shown.first().copied();
        model
    }

    pub(crate) fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    pub fn current(&self) -> Option<&Workspace> {
        self.workspace(self.focused?)
    }

    pub fn current_mut(&mut self) -> Option<&mut Workspace> {
        let id = self.focused?;
        self.workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
    }

    pub fn focused_window(&self) -> Option<WindowId> {
        self.current()?.window().map(|window| window.id)
    }

    pub(crate) fn spawn(&mut self, fixture: Fixture) {
        if self.current().is_none() {
            return;
        }
        let window = Window {
            id: WindowId(self.id()),
            fixture,
            weight: 1,
        };
        let column = Column {
            id: ColumnId(self.id()),
            focused: window.id,
            windows: vec![window],
            width: Width::Auto,
            saved_width: None,
            vertical_offset: 0,
        };
        let workspace = self.current_mut().unwrap();
        let insert = workspace.column_index().map_or(0, |index| index + 1);
        workspace.focused = Some(column.id);
        workspace.columns.insert(insert, column);
    }

    pub fn apply(&mut self, action: Action, available_height: i32) -> Result<()> {
        match action {
            Action::SetWidth(width) | Action::WorkspaceWidth(width) => match width {
                Width::Fraction(n, d) => {
                    ensure!(n > 0 && d > 0 && n <= d, "invalid width fraction")
                }
                Width::Cells(n) => ensure!((12..=400).contains(&n), "cell width must be 12..400"),
                Width::Auto => {}
            },
            Action::Column(n)
            | Action::Window(n)
            | Action::Workspace(n)
            | Action::MoveColumn(n)
            | Action::MoveWindow(n)
            | Action::Attention(n) => {
                ensure!((-1..=1).contains(&n), "navigation direction must be -1..1")
            }
            Action::Height(n) => {
                ensure!((-100..=100).contains(&n), "height delta must be -100..100")
            }
            _ => {}
        }
        match action {
            Action::Workspace(direction) => {
                if let Some(index) = self.shown.iter().position(|id| Some(*id) == self.focused) {
                    let next = (index as i32 + direction).clamp(0, self.shown.len() as i32 - 1);
                    self.focused = Some(self.shown[next as usize]);
                    if self.scope != Scope::Overview {
                        self.scope = Scope::Workspace(self.focused.unwrap());
                    }
                }
            }
            Action::Spawn => self.spawn(Fixture::Shell),
            Action::ZoomWindow | Action::ZoomWorkspace => {
                if let Some(workspace) = self.current() {
                    let scope = if matches!(action, Action::ZoomWindow) {
                        let Some(window) = workspace.window() else {
                            return Ok(());
                        };
                        Scope::Window(workspace.id, window.id)
                    } else {
                        Scope::Workspace(workspace.id)
                    };
                    if scope == self.scope {
                        self.restore_view();
                    } else {
                        self.restore.push(RestorePoint {
                            scope: self.scope,
                            focused: self.focused,
                            outer_offset: self.outer_offset,
                            offsets: self
                                .workspaces
                                .iter()
                                .map(|ws| WorkspaceOffsets {
                                    workspace: ws.id,
                                    horizontal: ws.offset,
                                    focused_window: ws.window().map(|window| window.id),
                                    columns: ws
                                        .columns
                                        .iter()
                                        .map(|c| (c.id, c.vertical_offset))
                                        .collect(),
                                })
                                .collect(),
                        });
                        self.scope = scope;
                    }
                }
            }
            Action::Restore => self.restore_view(),
            Action::ShowAll => {
                self.shown = self.workspaces.iter().map(|ws| ws.id).collect();
                self.focused = self.focused.or_else(|| self.shown.first().copied());
                self.scope = Scope::Overview;
            }
            Action::HideWorkspace => {
                if let Some(index) = self.shown.iter().position(|id| Some(*id) == self.focused) {
                    self.shown.remove(index);
                    self.focused = self.shown.get(index).or_else(|| self.shown.last()).copied();
                    self.scope = Scope::Overview;
                }
            }
            _ => self.apply_inner(action, available_height)?,
        }
        self.repair_scope();
        self.validate()
    }

    fn apply_inner(&mut self, action: Action, available_height: i32) -> Result<()> {
        let can_expel = self
            .current()
            .and_then(|ws| {
                ws.column_index()
                    .map(|index| ws.columns[index].windows.len() > 1)
            })
            .unwrap_or(false);
        let expel_id = if matches!(action, Action::Expel) && can_expel {
            Some(ColumnId(self.id()))
        } else {
            None
        };
        let Some(workspace) = self.current_mut() else {
            return Ok(());
        };
        if matches!(action, Action::Present) {
            workspace.presentation = match workspace.presentation {
                Presentation::Tiled => Presentation::Focused,
                Presentation::Focused => Presentation::Tiled,
            };
            return Ok(());
        }
        if let Action::WorkspaceWidth(width) = action {
            workspace.width = width;
            return Ok(());
        }
        let Some(index) = workspace.column_index() else {
            return Ok(());
        };
        let column_count = workspace.columns.len();
        let column = &mut workspace.columns[index];
        let window_index = column
            .windows
            .iter()
            .position(|w| w.id == column.focused)
            .unwrap();
        match action {
            Action::Column(direction) => {
                let next = (index as i32 + direction).clamp(0, workspace.columns.len() as i32 - 1);
                workspace.focused = Some(workspace.columns[next as usize].id);
            }
            Action::Window(direction) => {
                let next =
                    (window_index as i32 + direction).clamp(0, column.windows.len() as i32 - 1);
                column.focused = column.windows[next as usize].id;
            }
            Action::MoveColumn(direction) => {
                let next = (index as i32 + direction).clamp(0, workspace.columns.len() as i32 - 1);
                workspace.columns.swap(index, next as usize);
            }
            Action::MoveWindow(direction) => {
                let next =
                    (window_index as i32 + direction).clamp(0, column.windows.len() as i32 - 1);
                column.windows.swap(window_index, next as usize);
            }
            Action::CycleWidth => {
                column.width = match column.width {
                    Width::Fraction(1, 3) => Width::Fraction(1, 2),
                    Width::Fraction(1, 2) => Width::Fraction(1, 1),
                    _ => Width::Fraction(1, 3),
                };
                column.saved_width = None;
            }
            Action::SetWidth(width) => {
                column.width = width;
                column.saved_width = None;
            }
            Action::Height(delta) => {
                let weight = &mut column.windows[window_index].weight;
                *weight = (i64::from(*weight) + i64::from(delta)).clamp(1, 100) as u32;
            }
            Action::Maximize => {
                if let Some(width) = column.saved_width.take() {
                    column.width = width;
                } else {
                    column.saved_width = Some(column.width);
                    column.width = Width::Fraction(1, 1);
                }
            }
            Action::Center => workspace.center_requested = true,
            Action::Close => {
                column.windows.remove(window_index);
                if column.windows.is_empty() {
                    workspace.columns.remove(index);
                    workspace.focused = workspace
                        .columns
                        .get(index)
                        .or_else(|| workspace.columns.last())
                        .map(|c| c.id);
                } else {
                    column.focused = column.windows[window_index.min(column.windows.len() - 1)].id;
                }
            }
            Action::Consume if index + 1 < column_count => {
                let count = column.windows.len() + 1;
                ensure!(
                    available_height >= count as i32 * 3 + count as i32 - 1,
                    "stack would be shorter than the minimum window height"
                );
                let source = &mut workspace.columns[index + 1];
                let window = source.windows.remove(0);
                if !source.windows.is_empty() && source.focused == window.id {
                    source.focused = source.windows[0].id;
                }
                let empty = source.windows.is_empty();
                workspace.columns[index].windows.push(window);
                if empty {
                    workspace.columns.remove(index + 1);
                }
            }
            Action::Expel if column.windows.len() > 1 => {
                let window = column.windows.remove(window_index);
                column.focused = column.windows[window_index.min(column.windows.len() - 1)].id;
                let new = Column {
                    id: expel_id.unwrap(),
                    focused: window.id,
                    windows: vec![window],
                    width: column.width,
                    saved_width: None,
                    vertical_offset: 0,
                };
                workspace.focused = Some(new.id);
                workspace.columns.insert(index + 1, new);
            }
            _ => {}
        }
        Ok(())
    }

    fn restore_view(&mut self) {
        if let Some(saved) = self.restore.pop() {
            self.scope = saved.scope;
            self.focused = saved
                .focused
                .filter(|id| self.shown.contains(id))
                .or(self.focused);
            self.outer_offset = saved.outer_offset;
            for offsets in saved.offsets {
                if let Some(workspace) = self
                    .workspaces
                    .iter_mut()
                    .find(|ws| ws.id == offsets.workspace)
                {
                    workspace.offset = offsets.horizontal;
                    if let Some(window) = offsets.focused_window {
                        if let Some(column) = workspace.columns.iter_mut().find(|column| {
                            column
                                .windows
                                .iter()
                                .any(|candidate| candidate.id == window)
                        }) {
                            column.focused = window;
                            workspace.focused = Some(column.id);
                        }
                    }
                    for (id, offset) in offsets.columns {
                        if let Some(column) = workspace.columns.iter_mut().find(|col| col.id == id)
                        {
                            column.vertical_offset = offset;
                        }
                    }
                }
            }
        } else {
            self.scope = Scope::Overview;
        }
    }

    pub(crate) fn repair_scope(&mut self) {
        self.scope = match self.scope {
            Scope::Workspace(id) if !self.shown.contains(&id) => Scope::Overview,
            Scope::Window(id, window) => {
                match self.workspace(id).filter(|_| self.shown.contains(&id)) {
                    Some(ws)
                        if ws
                            .columns
                            .iter()
                            .any(|c| c.windows.iter().any(|w| w.id == window)) =>
                    {
                        self.scope
                    }
                    Some(_) => Scope::Workspace(id),
                    None => Scope::Overview,
                }
            }
            scope => scope,
        };
        if let Scope::Window(workspace, _) = self.scope {
            if self.focused == Some(workspace) {
                if let Some(window) = self.focused_window() {
                    self.scope = Scope::Window(workspace, window);
                }
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        use std::collections::BTreeSet;
        let mut ids = BTreeSet::new();
        for workspace in &self.workspaces {
            ensure!(ids.insert(workspace.id.0), "duplicate workspace ID");
            ensure!(
                workspace.columns.is_empty() == workspace.focused.is_none(),
                "invalid workspace focus"
            );
            ensure!(
                workspace.focused.is_none() || workspace.column_index().is_some(),
                "stale column focus"
            );
            for column in &workspace.columns {
                ensure!(ids.insert(column.id.0), "duplicate column ID");
                ensure!(!column.windows.is_empty(), "empty displayed column");
                ensure!(
                    column.windows.iter().any(|w| w.id == column.focused),
                    "stale window focus"
                );
                for window in &column.windows {
                    ensure!(ids.insert(window.id.0), "duplicate window ID");
                    ensure!(window.weight > 0, "zero height weight");
                }
            }
        }
        let shown: BTreeSet<_> = self.shown.iter().copied().collect();
        ensure!(
            shown.len() == self.shown.len(),
            "duplicate displayed workspace"
        );
        ensure!(
            self.shown.iter().all(|id| self.workspace(*id).is_some()),
            "stale displayed workspace"
        );
        ensure!(
            self.shown.is_empty() == self.focused.is_none(),
            "invalid outer focus"
        );
        ensure!(
            self.focused.is_none_or(|id| shown.contains(&id)),
            "hidden workspace focused"
        );
        Ok(())
    }
}
