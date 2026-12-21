use crate::{
    config::Config,
    events::{Delivery, EventLog},
    layout::{self, Chrome, Layout},
    model::*,
    motion::Motion,
    render::{self, Ink},
    runtime::{Runtime, Size},
    wire::{self, Cell, EventKind, Grid, Paint},
};
use alacritty_terminal::term::TermMode;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub mod recovery;

struct Launch {
    argv: Vec<String>,
    cwd: String,
    env: Vec<(String, String)>,
    restart: Restart,
}

enum Restart {
    Empty,
    Shell,
}

pub struct Job {
    launch: Launch,
    pub runtime: Runtime,
    pub title: String,
    pub closing: Option<Instant>,
    pub size: (u16, u16),
    pub exited: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopupLifetime {
    Transient,
    Persistent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopupMeasure {
    Cells(u16),
    Percent(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PopupGeometry {
    pub width: PopupMeasure,
    pub height: PopupMeasure,
    pub x: Option<PopupMeasure>,
    pub y: Option<PopupMeasure>,
}

impl Default for PopupGeometry {
    fn default() -> Self {
        Self {
            width: PopupMeasure::Percent(60),
            height: PopupMeasure::Percent(70),
            x: None,
            y: None,
        }
    }
}

pub struct Popup {
    pub lifetime: PopupLifetime,
    pub geometry: PopupGeometry,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Hidden {
    workspace: WorkspaceId,
    column: ColumnId,
    index: usize,
    window: Window,
    width: Width,
}
pub struct Session {
    pub id: String,
    pub name: String,
    pub model: Model,
    pub jobs: BTreeMap<WindowId, Job>,
    hidden: BTreeMap<WindowId, Hidden>,
    pub exits: Vec<Value>,
    pub size: (u16, u16),
    pub revision: u64,
    pub layout: Layout,
    pub motion: Motion,
    pub config: Config,
    pub dirty: bool,
    pub copy: Option<WindowId>,
    pub last_frame: Option<Grid>,
    reports: BTreeMap<WindowId, Report>,
    popups: BTreeMap<WindowId, Popup>,
    popup_order: Vec<WindowId>,
    events: EventLog,
}

pub struct PaneRead {
    pub sequence: u64,
    pub revision: u64,
    pub grid: Grid,
    pub text: String,
}
impl Session {
    pub fn new(
        id: String,
        name: String,
        config: Config,
        socket: &str,
        cwd: Option<&str>,
    ) -> Result<Self> {
        let mut result = Self::blank(id, name, config)?;
        let workspace = result.create_workspace("main")?;
        result.model.shown.push(workspace);
        result.model.focused = Some(workspace);
        result.spawn(workspace, &[], socket, cwd, true)?;
        result.reflow(true)?;
        Ok(result)
    }
    fn blank(id: String, name: String, config: Config) -> Result<Self> {
        valid_name(&name)?;
        let mut model = Model::empty();
        let layout = layout::compute(&mut model, 80, 24, Chrome::Framed, false);
        let mut result = Self {
            id,
            name,
            model,
            jobs: BTreeMap::new(),
            hidden: BTreeMap::new(),
            exits: vec![],
            size: (80, 24),
            revision: 0,
            layout,
            motion: Motion::new(config.reduced_motion),
            config,
            dirty: true,
            copy: None,
            last_frame: None,
            reports: BTreeMap::new(),
            popups: BTreeMap::new(),
            popup_order: Vec::new(),
            events: EventLog::default(),
        };
        result.motion.transition_duration =
            Duration::from_millis(u64::from(result.config.motion_ms));
        Ok(result)
    }
    fn chrome(&self) -> Chrome {
        if self.config.chrome == "minimal" {
            Chrome::Minimal
        } else {
            Chrome::Framed
        }
    }
    pub fn reflow(&mut self, snap: bool) -> Result<()> {
        self.model.repair_scope();
        self.model.validate()?;
        let chrome = self.chrome();
        let sidebar = crate::ui::sidebar_width(&self.config, self.size.0, self.size.1);
        let footer = crate::ui::footer_height(&self.config, self.size.1);
        self.layout = layout::compute(
            &mut self.model,
            self.size.0 - sidebar,
            self.size.1 - footer,
            chrome,
            self.config.always_center,
        );
        self.layout.width = self.size.0;
        self.layout.height = self.size.1;
        for tile in &mut self.layout.tiles {
            tile.rect.x += i32::from(sidebar);
            tile.clip.x += i32::from(sidebar);
        }
        for workspace in &mut self.layout.workspaces {
            workspace.rect.x += i32::from(sidebar);
            workspace.clip.x += i32::from(sidebar);
        }
        for tile in &self.layout.tiles {
            let rect = self.layout.chrome.content(tile.rect);
            let size = (rect.width.max(2) as u16, rect.height.max(1) as u16);
            if let Some(job) = self.jobs.get_mut(&tile.window) {
                if job.size != size {
                    job.runtime.resize(Size::new(size.1, size.0)?)?;
                    job.size = size;
                }
            }
        }
        self.sync_popup_sizes()?;
        self.motion.retarget(&self.layout, Instant::now(), snap);
        self.revision += 1;
        self.dirty = true;
        Ok(())
    }
    pub fn resize(&mut self, width: u16, height: u16) -> Result<()> {
        wire::dimensions(width, height)?;
        if self.size != (width, height) {
            self.size = (width, height);
            self.reflow(true)?;
        }
        Ok(())
    }
    fn create_workspace(&mut self, name: &str) -> Result<WorkspaceId> {
        valid_name(name)?;
        ensure!(
            self.model.workspaces.len() < 128,
            "workspace limit (128) reached"
        );
        ensure!(
            !self.model.workspaces.iter().any(|w| w.name == name),
            "workspace already exists"
        );
        let id = WorkspaceId(self.model.id());
        self.model.workspaces.push(Workspace {
            id,
            name: name.into(),
            columns: vec![],
            focused: None,
            width: Width::Auto,
            presentation: Presentation::Tiled,
            offset: 0,
            center_requested: false,
        });
        Ok(id)
    }
    fn workspace(&self, target: &str) -> Result<WorkspaceId> {
        self.model
            .workspaces
            .iter()
            .find(|w| w.name == target || format!("w{}", w.id.0) == target)
            .map(|w| w.id)
            .context("unknown workspace")
    }
    fn target_window(&self, target: Option<&str>) -> Result<WindowId> {
        match target {
            Some(target) => {
                let id = WindowId(
                    target
                        .trim_start_matches('t')
                        .parse()
                        .context("window must be a stable tID")?,
                );
                ensure!(self.owner(id).is_some(), "unknown window");
                Ok(id)
            }
            None => self.model.focused_window().context("no focused window"),
        }
    }
    fn owner(&self, id: WindowId) -> Option<WorkspaceId> {
        self.model
            .workspaces
            .iter()
            .find(|w| {
                w.columns
                    .iter()
                    .any(|c| c.windows.iter().any(|t| t.id == id))
            })
            .map(|w| w.id)
            .or_else(|| self.hidden.get(&id).map(|h| h.workspace))
    }
    fn spawn(
        &mut self,
        workspace: WorkspaceId,
        args: &[String],
        socket: &str,
        cwd: Option<&str>,
        follow: bool,
    ) -> Result<WindowId> {
        ensure!(self.windows().count() < 128, "window limit (128) reached");
        let previous = self.model.focused;
        let mut candidate = self.model.clone();
        candidate.focused = Some(workspace);
        candidate.spawn(Fixture::Shell);
        let id = candidate
            .focused_window()
            .context("spawn target disappeared")?;
        self.launch(id, args, socket, cwd)?;
        if !follow {
            candidate.focused = previous;
        }
        self.model = candidate;
        Ok(id)
    }
    fn launch(
        &mut self,
        id: WindowId,
        args: &[String],
        socket: &str,
        cwd: Option<&str>,
    ) -> Result<()> {
        let mut argv = args.to_vec();
        let restart = if argv.is_empty() {
            argv.push(self.config.shell.clone());
            argv.extend(
                shell_arguments(&self.config.shell)
                    .into_iter()
                    .map(String::from),
            );
            if self.config.restart_shells {
                Restart::Shell
            } else {
                Restart::Empty
            }
        } else {
            Restart::Empty
        };
        let cwd = std::env::current_dir()?
            .join(cwd.unwrap_or(""))
            .to_string_lossy()
            .into_owned();
        let env = vec![
            ("WEAVE_SOCKET".into(), socket.into()),
            ("WEAVE_SESSION".into(), self.id.clone()),
            ("WEAVE_WINDOW".into(), id.0.to_string()),
        ];
        let launch = Launch {
            argv,
            cwd,
            env,
            restart,
        };
        let program = &launch.argv[0];
        let arguments: Vec<_> = launch.argv[1..].iter().map(String::as_str).collect();
        // Reserve against maximum supported width, so future resizes cannot grow history without a bound.
        let history = self
            .config
            .history_lines
            .min(self.config.history_bytes / (usize::from(wire::MAX_COLUMNS) * 128));
        let runtime = Runtime::spawn_with(
            program,
            &arguments,
            Size::new(24, 80)?,
            &launch.env,
            Some(&launch.cwd),
            history,
        )?;
        self.jobs.insert(
            id,
            Job {
                runtime,
                title: program.rsplit('/').next().unwrap_or(program).into(),
                launch,
                closing: None,
                size: (80, 24),
                exited: None,
            },
        );
        Ok(())
    }
    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.model
            .workspaces
            .iter()
            .flat_map(|w| &w.columns)
            .flat_map(|c| &c.windows)
            .map(|w| w.id)
            .chain(self.hidden.keys().copied())
    }
    fn remove(&mut self, id: WindowId) -> Option<Hidden> {
        if let Some(hidden) = self.hidden.remove(&id) {
            return Some(hidden);
        }
        for ws in &mut self.model.workspaces {
            for ci in 0..ws.columns.len() {
                if let Some(index) = ws.columns[ci].windows.iter().position(|w| w.id == id) {
                    let column = &mut ws.columns[ci];
                    let hidden = Hidden {
                        workspace: ws.id,
                        column: column.id,
                        index,
                        window: column.windows.remove(index),
                        width: column.width,
                    };
                    if column.windows.is_empty() {
                        let focused = ws.focused == Some(column.id);
                        ws.columns.remove(ci);
                        if focused {
                            ws.focused = ws
                                .columns
                                .get(ci)
                                .or_else(|| ws.columns.last())
                                .map(|c| c.id);
                        }
                    } else if column.focused == id {
                        column.focused = column.windows[index.min(column.windows.len() - 1)].id;
                    }
                    return Some(hidden);
                }
            }
        }
        None
    }
    fn insert(&mut self, mut hidden: Hidden, workspace: WorkspaceId, restore_column: bool) {
        hidden.workspace = workspace;
        let column_id = if restore_column {
            hidden.column
        } else {
            ColumnId(self.model.id())
        };
        let ws = self
            .model
            .workspaces
            .iter_mut()
            .find(|w| w.id == workspace)
            .unwrap();
        if restore_column {
            if let Some(column) = ws.columns.iter_mut().find(|c| c.id == hidden.column) {
                column.focused = hidden.window.id;
                column
                    .windows
                    .insert(hidden.index.min(column.windows.len()), hidden.window);
                ws.focused = Some(column.id);
                return;
            }
        }
        let index = ws.column_index().map_or(0, |i| i + 1);
        ws.focused = Some(column_id);
        ws.columns.insert(
            index,
            Column {
                id: column_id,
                focused: hidden.window.id,
                windows: vec![hidden.window],
                width: hidden.width,
                saved_width: None,
                vertical_offset: 0,
            },
        );
    }
    fn focus(&mut self, id: WindowId) -> Result<()> {
        self.dismiss_all_popups(false)?;
        if let Some(hidden) = self.hidden.remove(&id) {
            let ws = hidden.workspace;
            self.insert(hidden, ws, true);
        }
        let owner = self.owner(id).context("unknown window")?;
        if !self.model.shown.contains(&owner) {
            self.model.shown.push(owner);
        }
        self.model.focused = Some(owner);
        self.model.scope = Scope::Overview;
        let ws = self.model.current_mut().unwrap();
        let column = ws
            .columns
            .iter_mut()
            .find(|c| c.windows.iter().any(|w| w.id == id))
            .unwrap();
        column.focused = id;
        ws.focused = Some(column.id);
        Ok(())
    }
    pub fn act(&mut self, action: Action, socket: &str) -> Result<()> {
        match action {
            Action::Spawn => {
                let ws = self.model.focused.context("no focused workspace")?;
                let cwd = self
                    .model
                    .focused_window()
                    .and_then(|id| self.jobs.get(&id))
                    .and_then(|j| j.runtime.pid().ok())
                    .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
                    .map(|p| p.to_string_lossy().into_owned());
                self.spawn(ws, &[], socket, cwd.as_deref(), true)?;
            }
            Action::Close => {
                if let Some(id) = self.active_popup() {
                    self.remove_popup(id, false)?;
                    return Ok(());
                }
                let id = self.model.focused_window().context("no focused window")?;
                self.close(id, false)?;
            }
            Action::Popup => {
                self.open_popup(
                    &[],
                    PopupGeometry::default(),
                    PopupLifetime::Transient,
                    socket,
                    None,
                )?;
                return Ok(());
            }
            Action::DismissPopup => {
                let id = self.active_popup().context("no popup open")?;
                self.remove_popup(id, false)?;
                return Ok(());
            }
            Action::Attention(direction) => self.focus_attention(direction)?,
            Action::Acknowledge => {
                if let Some(id) = self.model.focused_window() {
                    self.acknowledge(&[id])?;
                }
            }
            _ => {
                let count = self
                    .model
                    .current()
                    .and_then(|w| w.column_index().map(|i| w.columns[i].windows.len() + 1))
                    .unwrap_or(1) as i32;
                let chrome = self.chrome().for_viewport(self.size.0, self.size.1);
                let height = i32::from(self.size.1)
                    - 1
                    - if chrome == Chrome::Framed {
                        count * 2
                    } else {
                        0
                    };
                self.model.apply(action, height)?;
            }
        }
        self.reflow(false)
    }
    fn close(&mut self, id: WindowId, force: bool) -> Result<()> {
        let Some(job) = self.jobs.get_mut(&id) else {
            self.remove(id).context("unknown window")?;
            self.reports.remove(&id);
            return Ok(());
        };
        job.runtime.hangup(force)?;
        job.closing = Some(Instant::now());
        Ok(())
    }
    pub fn pump(&mut self) -> Result<()> {
        let mut changed = false;
        let mut failures = vec![];
        let mut exited = vec![];
        for (id, job) in &mut self.jobs {
            if job.exited.is_some() {
                continue;
            }
            match job.runtime.pump() {
                Ok(output) => changed |= output,
                Err(error) => failures.push((*id, error.to_string(), job.runtime.pid().ok())),
            }
            if job
                .closing
                .is_some_and(|time| time.elapsed() > Duration::from_secs(2))
            {
                job.runtime.hangup(true)?;
            }
            if let Some(status) = job.runtime.exited()? {
                exited.push((*id, status, job.runtime.pid().ok()));
            }
        }
        for (id, error, pid) in failures {
            self.exits
                .push(json!({"window":format!("t{}",id.0),"error":&error}));
            self.events.record(EventKind::Exit {
                window: id,
                status: None,
                error: Some(error),
                pid,
            });
        }
        for (id, status, pid) in exited {
            // The bounded reader queue is drained before removing the final snapshot.
            if let Some(job) = self.jobs.get_mut(&id) {
                let _ = job.runtime.pump();
            }
            let lifetime = self.popups.get(&id).map(|popup| popup.lifetime);
            match lifetime {
                Some(PopupLifetime::Transient) => {
                    self.popups.remove(&id);
                    self.popup_order.retain(|candidate| *candidate != id);
                    self.reports.remove(&id);
                    if self.copy == Some(id) {
                        self.copy = None;
                    }
                    self.jobs.remove(&id);
                    self.exits
                        .push(json!({"window":format!("t{}",id.0),"status":&status}));
                    self.events.record(EventKind::Exit {
                        window: id,
                        status: Some(status),
                        error: None,
                        pid,
                    });
                    self.revision += 1;
                    self.dirty = true;
                }
                Some(PopupLifetime::Persistent) => {
                    if let Some(job) = self.jobs.get_mut(&id) {
                        job.exited = Some(status.clone());
                        job.closing = None;
                    }
                    self.exits
                        .push(json!({"window":format!("t{}",id.0),"status":&status}));
                    self.events.record(EventKind::Exit {
                        window: id,
                        status: Some(status),
                        error: None,
                        pid,
                    });
                    self.revision += 1;
                    self.dirty = true;
                }
                None => {
                    let removed = self.remove(id).is_some();
                    self.jobs.remove(&id);
                    self.reports.remove(&id);
                    if self.copy == Some(id) {
                        self.copy = None;
                    }
                    self.exits
                        .push(json!({"window":format!("t{}",id.0),"status":&status}));
                    self.events.record(EventKind::Exit {
                        window: id,
                        status: Some(status),
                        error: None,
                        pid,
                    });
                    if removed {
                        self.reflow(false)?;
                    } else {
                        self.revision += 1;
                        self.dirty = true;
                    }
                }
            }
        }
        if self.exits.len() > 64 {
            self.exits.drain(..self.exits.len() - 64);
        }
        if changed {
            self.dirty = true;
            self.events.record(EventKind::Output {
                revision: self.revision,
            });
        }
        Ok(())
    }
    fn accepts_application_input(&self) -> bool {
        self.copy.is_none()
    }
    pub fn paste(&mut self, target: WindowId, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= 65536, "paste chunk exceeds limit");
        if !self.accepts_application_input() {
            return Ok(());
        }
        if let Some(job) = self.jobs.get_mut(&target) {
            if job.closing.is_none() && job.exited.is_none() {
                job.runtime.write(bytes)?;
            }
        }
        Ok(())
    }
    pub fn mouse(
        &mut self,
        target: WindowId,
        x: u16,
        y: u16,
        button: u8,
        release: bool,
    ) -> Result<()> {
        ensure!(button <= 127, "invalid mouse button");
        if !self.accepts_application_input() {
            return Ok(());
        }
        if let Some(job) = self.jobs.get_mut(&target) {
            if x == 0
                || y == 0
                || x > job.size.0
                || y > job.size.1
                || job.closing.is_some()
                || job.exited.is_some()
            {
                return Ok(());
            }
            let mode = job.runtime.mode();
            if !mode.intersects(
                TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
            ) {
                return Ok(());
            }
            if button & 32 != 0 && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                return Ok(());
            }
            if button & 35 == 35 && !mode.contains(TermMode::MOUSE_MOTION) {
                return Ok(());
            }
            let bytes = if mode.contains(TermMode::SGR_MOUSE) {
                format!("\x1b[<{button};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
            } else if x <= 223 && y <= 223 {
                vec![
                    27,
                    b'[',
                    b'M',
                    if release { 35 } else { 32 + button },
                    32 + x as u8,
                    32 + y as u8,
                ]
            } else {
                return Ok(());
            };
            job.runtime.write(&bytes)?;
        }
        Ok(())
    }
    pub fn input(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= 65536, "input exceeds 64 KiB");
        if !self.accepts_application_input() {
            return Ok(());
        }
        if let Some(job) = self
            .effective_focused()
            .and_then(|id| self.jobs.get_mut(&id))
        {
            if job.closing.is_none() && job.exited.is_none() {
                job.runtime.write(bytes)?;
            }
        }
        Ok(())
    }
    pub fn scroll(&mut self, lines: i32) {
        let target = self.copy.or_else(|| self.effective_focused());
        if let Some(id) = target {
            if let Some(job) = self.jobs.get_mut(&id) {
                job.runtime.scroll(lines.clamp(-10000, 10000));
                self.copy = Some(id);
                self.dirty = true;
            }
        }
    }
    pub fn live(&mut self) {
        for job in self.jobs.values_mut() {
            job.runtime.live();
        }
        self.copy = None;
        self.dirty = true;
    }
    pub fn event_sequence(&self) -> u64 {
        self.events.sequence()
    }
    pub fn events_after(&self, after: u64, limit: usize) -> Delivery {
        self.events.after(after, limit)
    }
    pub fn read_pane(&mut self) -> Result<PaneRead> {
        self.pump()?;
        let grid = self.compose();
        let text = grid_text(&grid);
        Ok(PaneRead {
            sequence: self.events.sequence(),
            revision: self.revision,
            grid,
            text,
        })
    }
    fn attention_windows(&self) -> Vec<WindowId> {
        let mut ids: Vec<_> = self
            .reports
            .iter()
            .filter(|(id, report)| report.attention.is_some() && self.owner(**id).is_some())
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }
    fn report_target(&self, target: Option<&str>, origin: Option<u64>) -> Result<WindowId> {
        match target {
            Some(target) => self.target_window(Some(target)),
            None => origin
                .map(WindowId)
                .filter(|id| self.owner(*id).is_some())
                .or_else(|| self.model.focused_window())
                .context("no target window"),
        }
    }
    fn validate_report(text: &str) -> Result<()> {
        ensure!(
            !text.trim().is_empty()
                && text.chars().count() <= 256
                && !text.chars().any(char::is_control),
            "report text must be 1..256 printable characters"
        );
        Ok(())
    }
    fn set_status(&mut self, id: WindowId, status: Option<String>) -> Result<()> {
        ensure!(self.owner(id).is_some(), "unknown window");
        if let Some(text) = &status {
            Self::validate_report(text)?;
        }
        let report = self.reports.entry(id).or_default();
        report.status = status;
        if report.status.is_none() && report.attention.is_none() {
            self.reports.remove(&id);
        }
        self.dirty = true;
        Ok(())
    }
    fn request_attention(&mut self, id: WindowId, message: String) -> Result<()> {
        ensure!(self.owner(id).is_some(), "unknown window");
        Self::validate_report(&message)?;
        self.reports.entry(id).or_default().attention = Some(message);
        self.dirty = true;
        Ok(())
    }
    fn acknowledge(&mut self, targets: &[WindowId]) -> Result<Vec<WindowId>> {
        ensure!(
            targets.iter().all(|target| self.owner(*target).is_some()),
            "unknown window"
        );
        let mut acknowledged = vec![];
        for target in targets {
            if let Some(report) = self.reports.get_mut(target) {
                if report.attention.take().is_some() {
                    acknowledged.push(*target);
                }
                if report.status.is_none() && report.attention.is_none() {
                    self.reports.remove(target);
                }
            }
        }
        if !acknowledged.is_empty() {
            self.dirty = true;
        }
        Ok(acknowledged)
    }
    fn focus_attention(&mut self, direction: i32) -> Result<()> {
        ensure!(
            (-1..=1).contains(&direction),
            "attention direction must be -1..1"
        );
        let windows = self.attention_windows();
        ensure!(!windows.is_empty(), "no windows need attention");
        let current = self
            .model
            .focused_window()
            .and_then(|id| windows.iter().position(|window| *window == id));
        let next = match current {
            Some(index) => (index as i32 + direction).rem_euclid(windows.len() as i32) as usize,
            None if direction > 0 => 0,
            None => windows.len() - 1,
        };
        self.focus(windows[next])
    }
    fn active_popup(&self) -> Option<WindowId> {
        self.popup_order
            .iter()
            .rev()
            .copied()
            .find(|id| self.popups.contains_key(id))
    }
    fn effective_focused(&self) -> Option<WindowId> {
        self.active_popup().or_else(|| self.model.focused_window())
    }
    fn sync_popup_sizes(&mut self) -> Result<()> {
        let bounds = popup_bounds(self.size, &self.config);
        let sizes: Vec<_> = self
            .popups
            .iter()
            .map(|(id, popup)| {
                let rect = popup_rect(popup.geometry, bounds);
                let content = Chrome::Framed.content(rect);
                (
                    *id,
                    content.width.max(2) as u16,
                    content.height.max(1) as u16,
                )
            })
            .collect();
        for (id, columns, rows) in sizes {
            if let Some(job) = self.jobs.get_mut(&id) {
                if job.size != (columns, rows) {
                    if job.exited.is_none() {
                        job.runtime.resize(Size::new(rows, columns)?)?;
                    }
                    job.size = (columns, rows);
                }
            }
        }
        Ok(())
    }
    fn open_popup(
        &mut self,
        command: &[String],
        geometry: PopupGeometry,
        lifetime: PopupLifetime,
        socket: &str,
        cwd: Option<&str>,
    ) -> Result<Value> {
        ensure!(
            self.popups.len() < 16,
            "exceeds popup limit (16 per session)"
        );
        ensure!(
            self.windows().count() + self.popups.len() < 128,
            "window limit (128) reached"
        );
        let bounds = popup_bounds(self.size, &self.config);
        let rect = popup_rect(geometry, bounds);
        let content = Chrome::Framed.content(rect);
        let columns = content.width.max(2) as u16;
        let rows = content.height.max(1) as u16;
        let id = WindowId(self.model.id());
        let launched = (|| -> Result<()> {
            self.launch(id, command, socket, cwd)?;
            if let Some(job) = self.jobs.get_mut(&id) {
                job.launch.restart = Restart::Empty;
                job.runtime.resize(Size::new(rows, columns)?)?;
                job.size = (columns, rows);
            }
            Ok(())
        })();
        if let Err(error) = launched {
            self.jobs.remove(&id);
            return Err(error);
        }
        self.popups.insert(id, Popup { lifetime, geometry });
        self.popup_order.push(id);
        self.revision += 1;
        self.dirty = true;
        Ok(self.popup_info(id))
    }
    fn remove_popup(&mut self, id: WindowId, force: bool) -> Result<()> {
        ensure!(self.popups.contains_key(&id), "unknown popup");
        self.popups.remove(&id);
        self.popup_order.retain(|candidate| *candidate != id);
        self.reports.remove(&id);
        if self.copy == Some(id) {
            self.copy = None;
        }
        if let Some(job) = self.jobs.get(&id) {
            if job.exited.is_some() {
                self.jobs.remove(&id);
            } else {
                self.close(id, force)?;
            }
        }
        self.revision += 1;
        self.dirty = true;
        Ok(())
    }
    fn dismiss_all_popups(&mut self, force: bool) -> Result<()> {
        let ids: Vec<_> = self.popup_order.clone();
        for id in ids.into_iter().rev() {
            if self.popups.contains_key(&id) {
                self.remove_popup(id, force)?;
            }
        }
        Ok(())
    }
    fn popup_info(&self, id: WindowId) -> Value {
        let job = self.jobs.get(&id);
        let popup = self.popups.get(&id);
        json!({
            "id": format!("t{}", id.0),
            "pid": job.and_then(|j| j.runtime.pid().ok()),
            "title": job.map_or("popup", |j| j.runtime.title().unwrap_or(&j.title)),
            "lifetime": popup.map(|p| p.lifetime),
            "lifecycle": if job.is_some_and(|j| j.exited.is_some()) {
                "exited"
            } else if job.is_some_and(|j| j.closing.is_some()) {
                "closing"
            } else {
                "running"
            },
            "status": job.and_then(|j| j.exited.clone()),
            "size": job.map(|j| j.size),
            "focused": self.active_popup() == Some(id),
        })
    }
    fn popups_info(&self) -> Vec<Value> {
        self.popup_order
            .iter()
            .filter(|id| self.popups.contains_key(id))
            .map(|id| self.popup_info(*id))
            .collect()
    }
    pub fn send(&mut self, target: WindowId, text: &str, submit: bool) -> Result<usize> {
        ensure!(
            text.len() <= wire::MAX_SEND_BYTES,
            "send text exceeds 64 KiB"
        );
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        if submit {
            bytes.push(b'\r');
        }
        ensure!(
            bytes.len() <= wire::MAX_SEND_BYTES,
            "send text exceeds 64 KiB"
        );
        ensure!(
            self.accepts_application_input(),
            "session is browsing history; return live before sending"
        );
        let job = self.jobs.get_mut(&target).context("unknown window")?;
        ensure!(job.closing.is_none(), "window is closing");
        ensure!(job.exited.is_none(), "window has exited");
        job.runtime.write(&bytes)?;
        Ok(bytes.len())
    }
    pub fn command(&mut self, args: &[String], origin: Option<u64>, socket: &str) -> Result<Value> {
        let model = self.model.clone();
        let hidden = self.hidden.clone();
        let reports = self.reports.clone();
        let result = self.command_inner(args, origin, socket);
        if result.is_err() {
            self.model = model;
            self.hidden = hidden;
            self.reports = reports;
        }
        result
    }
    fn command_inner(
        &mut self,
        args: &[String],
        origin: Option<u64>,
        socket: &str,
    ) -> Result<Value> {
        ensure!(
            origin.is_none_or(|id| self.jobs.contains_key(&WindowId(id))),
            "stale invoking window"
        );
        let mut args = args.to_vec();
        let workspace_option = take_option(&mut args, "--workspace")?;
        let window_option = take_option(&mut args, "--window")?;
        let cwd = take_option(&mut args, "--cwd")?;
        let destination_option = take_option(&mut args, "--to")?;
        let column_option = take_option(&mut args, "--column")?;
        let follow = take_flag(&mut args, "--follow");
        let force = take_flag(&mut args, "--force");
        let clear = take_flag(&mut args, "--clear");
        let origin_ws = origin.and_then(|id| self.owner(WindowId(id)));
        let workspace = workspace_option
            .as_deref()
            .map(|t| self.workspace(t))
            .transpose()?
            .or(origin_ws)
            .or(self.model.focused);
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        let mut result = json!({"ok":true});
        match words.as_slice() {
            ["action", name] => {
                let spec =
                    crate::actions::find(name).context("unknown action; run weave actions")?;
                match spec.operation {
                    crate::actions::Operation::Layout(action) => self.act(action, socket)?,
                    crate::actions::Operation::Appearance(option) => {
                        return self.command_inner(
                            &["appearance".into(), option.into()],
                            origin,
                            socket,
                        );
                    }
                    _ => bail!("action requires an interactive client"),
                }
            }

            ["appearance", option] => match *option {
                "sidebar" => self.config.sidebar = !self.config.sidebar,
                "motion" => {
                    self.config.reduced_motion = !self.config.reduced_motion;
                    self.motion.reduced = self.config.reduced_motion;
                }
                "theme" => {
                    self.config.theme = match self.config.theme.as_str() {
                        "charcoal" => "light",
                        "light" => "inherit",
                        "inherit" => "ansi16",
                        _ => "charcoal",
                    }
                    .into()
                }
                "chrome" => {
                    self.config.chrome = if self.config.chrome == "framed" {
                        "minimal"
                    } else {
                        "framed"
                    }
                    .into()
                }
                _ => bail!("unknown appearance option"),
            },
            ["info"] => return Ok(self.info()),
            ["attention", "ack", targets @ ..] => {
                let ids = if targets.is_empty() {
                    vec![self.report_target(window_option.as_deref(), origin)?]
                } else {
                    targets
                        .iter()
                        .map(|target| self.target_window(Some(target)))
                        .collect::<Result<Vec<_>>>()?
                };
                let acknowledged = self.acknowledge(&ids)?;
                result = json!({
                    "acknowledged": acknowledged
                        .iter()
                        .map(|id| format!("t{}", id.0))
                        .collect::<Vec<_>>()
                });
            }
            ["attention", message @ ..] => {
                let id = self.report_target(window_option.as_deref(), origin)?;
                let message = if message.is_empty() {
                    "attention".to_owned()
                } else {
                    message.join(" ")
                };
                self.request_attention(id, message)?;
                result = json!({
                    "window": format!("t{}", id.0),
                    "attention": self.reports.get(&id).and_then(|r| r.attention.clone())
                });
            }
            ["status", text @ ..] => {
                let id = self.report_target(window_option.as_deref(), origin)?;
                let status = if clear {
                    None
                } else {
                    ensure!(!text.is_empty(), "status requires text or --clear");
                    Some(text.join(" "))
                };
                self.set_status(id, status)?;
                result = json!({
                    "window": format!("t{}", id.0),
                    "status": self.reports.get(&id).and_then(|r| r.status.clone())
                });
            }
            ["popup", rest @ ..] => {
                let mut rest: Vec<String> = rest.iter().map(|s| (*s).to_owned()).collect();
                let width = take_option(&mut rest, "--width")?;
                let height = take_option(&mut rest, "--height")?;
                let x = take_option(&mut rest, "--x")?;
                let y = take_option(&mut rest, "--y")?;
                let persistent = take_flag(&mut rest, "--persistent");
                let transient = take_flag(&mut rest, "--transient");
                ensure!(
                    !(persistent && transient),
                    "choose either --persistent or --transient"
                );
                let geometry = PopupGeometry {
                    width: width
                        .as_deref()
                        .map(parse_popup_measure)
                        .transpose()?
                        .unwrap_or(PopupGeometry::default().width),
                    height: height
                        .as_deref()
                        .map(parse_popup_measure)
                        .transpose()?
                        .unwrap_or(PopupGeometry::default().height),
                    x: x.as_deref().map(parse_popup_measure).transpose()?,
                    y: y.as_deref().map(parse_popup_measure).transpose()?,
                };
                let lifetime = if persistent {
                    PopupLifetime::Persistent
                } else {
                    PopupLifetime::Transient
                };
                let words: Vec<_> = rest.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["open", command @ ..] => {
                        let command = if command.first() == Some(&"--") {
                            &command[1..]
                        } else {
                            command
                        };
                        let command: Vec<_> = command.iter().map(|s| (*s).to_owned()).collect();
                        return self.open_popup(
                            &command,
                            geometry,
                            lifetime,
                            socket,
                            cwd.as_deref(),
                        );
                    }
                    ["list"] => return Ok(json!(self.popups_info())),
                    ["close", extra @ ..] => {
                        ensure!(extra.is_empty(), "unexpected popup close argument");
                        let id = match window_option.as_deref() {
                            Some(target) => {
                                let id = WindowId(
                                    target
                                        .trim_start_matches('t')
                                        .parse()
                                        .context("window must be a stable tID")?,
                                );
                                ensure!(self.popups.contains_key(&id), "unknown popup");
                                id
                            }
                            None => self.active_popup().context("no popup open")?,
                        };
                        self.remove_popup(id, force)?;
                        return Ok(json!({"closed": format!("t{}", id.0)}));
                    }
                    _ => bail!("unknown popup command; run weave help"),
                }
            }
            ["workspace", "current"] => {
                let id = workspace.context("no current workspace")?;
                let ws = self.model.workspace(id).unwrap();
                return Ok(json!({"id":format!("w{}",id.0),"name":ws.name}));
            }
            ["window", "current"] => {
                let id = origin
                    .map(WindowId)
                    .or_else(|| self.model.focused_window())
                    .context("no current window")?;
                ensure!(self.owner(id).is_some(), "stale window");
                return Ok(
                    json!({"id":format!("t{}",id.0),"workspace":self.owner(id).map(|id|format!("w{}",id.0))}),
                );
            }
            ["workspace", "list"] => return Ok(self.info()["workspaces"].clone()),
            ["window", "list"] => return Ok(self.info()["windows"].clone()),
            ["exits"] => return Ok(json!(self.exits)),
            ["workspace", "new", name] => {
                let id = self.create_workspace(name)?;
                result = json!({"id":format!("w{}",id.0),"name":name});
            }
            ["workspace", "rename", old, new] => {
                let id = self.workspace(old)?;
                valid_name(new)?;
                ensure!(
                    !self
                        .model
                        .workspaces
                        .iter()
                        .any(|w| w.id != id && w.name == *new),
                    "workspace already exists"
                );
                self.model
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == id)
                    .unwrap()
                    .name = (*new).into();
            }
            ["workspace", "show", names @ ..] => {
                let ids: Vec<_> = names
                    .iter()
                    .map(|n| self.workspace(n))
                    .collect::<Result<_>>()?;
                let unique: std::collections::BTreeSet<_> = ids.iter().collect();
                ensure!(unique.len() == ids.len(), "duplicate displayed workspace");
                self.model.shown = ids;
                self.model.focused = self
                    .model
                    .focused
                    .filter(|id| self.model.shown.contains(id))
                    .or_else(|| self.model.shown.first().copied());
                self.model.scope = Scope::Overview;
            }
            ["workspace", "hide", name] => {
                let id = self.workspace(name)?;
                self.model.shown.retain(|w| *w != id);
                if self.model.focused == Some(id) {
                    self.model.focused = self.model.shown.first().copied();
                }
                self.model.scope = Scope::Overview;
            }
            ["workspace", "focus", name] => {
                let id = self.workspace(name)?;
                self.dismiss_all_popups(false)?;
                if !self.model.shown.contains(&id) {
                    self.model.shown.push(id);
                }
                self.model.focused = Some(id);
                self.model.scope = Scope::Overview;
            }
            ["workspace", "present", name, mode] => {
                let id = self.workspace(name)?;
                let mode = match *mode {
                    "tiled" => Presentation::Tiled,
                    "focused" => Presentation::Focused,
                    _ => bail!("presentation must be tiled or focused"),
                };
                self.model
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == id)
                    .unwrap()
                    .presentation = mode;
            }
            ["workspace", "width", name, width] => {
                let id = self.workspace(name)?;
                let width = parse_width(width)?;
                self.model
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == id)
                    .unwrap()
                    .width = width;
            }
            ["workspace", "move", name, direction] => {
                let id = self.workspace(name)?;
                let i = self
                    .model
                    .shown
                    .iter()
                    .position(|w| *w == id)
                    .context("workspace is hidden")?;
                let next = (i as i32 + direction_delta(direction)?)
                    .clamp(0, self.model.shown.len() as i32 - 1)
                    as usize;
                self.model.shown.swap(i, next);
            }
            ["workspace", "delete", name] | ["workspace", "delete", name, "--terminate"] => {
                let id = self.workspace(name)?;
                let terminate = force || words.last() == Some(&"--terminate");
                let ids: Vec<_> = self
                    .windows()
                    .filter(|t| self.owner(*t) == Some(id))
                    .collect();
                let destination = destination_option
                    .as_deref()
                    .map(|n| self.workspace(n))
                    .transpose()?;
                ensure!(destination != Some(id), "workspace cannot move to itself");
                ensure!(
                    ids.is_empty() || terminate || destination.is_some(),
                    "workspace is not empty; move its windows or use --terminate"
                );
                for id in ids {
                    if let Some(destination) = destination {
                        let hidden = self.remove(id).unwrap();
                        self.insert(hidden, destination, false);
                    } else {
                        self.close(id, true)?;
                        self.remove(id);
                        self.jobs.remove(&id);
                    }
                }
                self.model.workspaces.retain(|w| w.id != id);
                self.model.shown.retain(|w| *w != id);
                if self.model.focused == Some(id) {
                    self.model.focused = self.model.shown.first().copied();
                }
            }
            ["window", "spawn", command @ ..] => {
                let workspace = workspace.context("no target workspace")?;
                let command = if command.first() == Some(&"--") {
                    &command[1..]
                } else {
                    command
                };
                let command: Vec<_> = command.iter().map(|s| (*s).to_owned()).collect();
                let origin_cwd = origin
                    .and_then(|id| self.jobs.get(&WindowId(id)))
                    .and_then(|j| j.runtime.pid().ok())
                    .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
                    .map(|p| p.to_string_lossy().into_owned());
                let id = self.spawn(
                    workspace,
                    &command,
                    socket,
                    cwd.as_deref().or(origin_cwd.as_deref()),
                    follow || self.model.focused == Some(workspace),
                )?;
                result = json!({"id":format!("t{}",id.0),"pid":self.jobs[&id].runtime.pid()?});
            }
            ["window", "start"] => {
                let id = self.target_window(window_option.as_deref())?;
                ensure!(!self.jobs.contains_key(&id), "window already running");
                self.launch(id, &[], socket, cwd.as_deref())?;
            }
            ["window", "close"] => {
                let id = self.target_window(window_option.as_deref())?;
                self.close(id, force)?;
            }
            ["window", "focus", target] if !["up", "down"].contains(target) => {
                let id = self.target_window(Some(target))?;
                self.focus(id)?;
            }
            ["window", "hide"] => {
                let id = self.target_window(window_option.as_deref())?;
                let hidden = self.remove(id).context("window already hidden")?;
                self.hidden.insert(id, hidden);
            }
            ["window", "show", target] => {
                let id = self.target_window(Some(target))?;
                self.focus(id)?;
            }
            ["window", "move", target, destination] => {
                let id = self.target_window(Some(target))?;
                let destination = self.workspace(destination)?;
                if self.owner(id) != Some(destination) {
                    let hidden = self.remove(id).context("unknown window")?;
                    self.insert(hidden, destination, false);
                    if follow {
                        self.focus(id)?;
                    }
                }
            }
            ["column", op, rest @ ..] | ["window", op, rest @ ..]
                if [
                    "focus", "move", "width", "height", "consume", "expel", "center", "maximize",
                ]
                .contains(op) =>
            {
                if let Some(ws) = workspace {
                    self.model.focused = Some(ws);
                    if !self.model.shown.contains(&ws) {
                        self.model.shown.push(ws);
                    }
                }
                if let Some(id) = window_option {
                    self.focus(self.target_window(Some(&id))?)?;
                }
                if let Some(target) = column_option {
                    let id = ColumnId(target.trim_start_matches('c').parse()?);
                    let ws = self.model.current_mut().context("no target workspace")?;
                    ensure!(ws.columns.iter().any(|c| c.id == id), "unknown column");
                    ws.focused = Some(id);
                }
                let inner = words[0] == "window";
                let action = match (*op, rest) {
                    ("focus", [d]) => {
                        if inner {
                            Action::Window(direction_delta(d)?)
                        } else {
                            Action::Column(direction_delta(d)?)
                        }
                    }
                    ("move", [d]) => {
                        if inner {
                            Action::MoveWindow(direction_delta(d)?)
                        } else {
                            Action::MoveColumn(direction_delta(d)?)
                        }
                    }
                    ("width", ["--preset", "next"]) => Action::CycleWidth,
                    ("width", ["--cells", n]) => Action::SetWidth(parse_width(n)?),
                    ("width", [w]) => Action::SetWidth(parse_width(w)?),
                    ("height", [n]) => Action::Height(n.parse()?),
                    ("consume", []) => Action::Consume,
                    ("expel", []) => Action::Expel,
                    ("center", []) => Action::Center,
                    ("maximize", []) => Action::Maximize,
                    _ => bail!("invalid layout command"),
                };
                return self.act(action, socket).map(|_| result);
            }
            ["view", action] => {
                let action =
                    crate::prototype::named_action(action).context("unknown view action")?;
                return self.act(action, socket).map(|_| result);
            }
            ["scroll", lines] => self.scroll(lines.parse()?),
            ["live"] => self.live(),
            _ => bail!("unknown command; run weave help"),
        }
        self.reflow(false)?;
        Ok(result)
    }
    pub fn info(&self) -> Value {
        let mut ids: Vec<_> = self.windows().collect();
        ids.sort_unstable();
        let windows: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let job = self.jobs.get(&id);
                let column = self
                    .model
                    .workspaces
                    .iter()
                    .flat_map(|w| &w.columns)
                    .find(|c| c.windows.iter().any(|w| w.id == id));
                let report = self.reports.get(&id);
                json!({
                    "id":format!("t{}",id.0),
                    "pid":job.and_then(|j|j.runtime.pid().ok()),
                    "workspace":self.owner(id).map(|w|format!("w{}",w.0)),
                    "hidden":self.hidden.contains_key(&id),
                    "size":job.map(|j|j.size),
                    "closing":job.is_some_and(|j|j.closing.is_some()),
                    "lifecycle": if job.is_none() { "empty" } else if job.is_some_and(|j|j.closing.is_some()) { "closing" } else { "running" },
                    "title":job.map_or("empty",|j|j.title.as_str()),
                    "status":report.and_then(|r|r.status.clone()),
                    "attention":report.and_then(|r|r.attention.clone()),
                    "column":column.map(|c|format!("c{}",c.id.0))
                })
            })
            .collect();
        let workspaces: Vec<_> = self
            .model
            .workspaces
            .iter()
            .map(|ws| {
                json!({
                    "id":format!("w{}",ws.id.0),
                    "name":ws.name,
                    "shown":self.model.shown.contains(&ws.id),
                    "presentation":format!("{:?}",ws.presentation),
                    "windows":self.windows().filter(|id|self.owner(*id)==Some(ws.id)).count()
                })
            })
            .collect();
        json!({"id":self.id,"name":self.name,"revision":self.revision,"sequence":self.events.sequence(),"size":self.size,
            "focused":self.effective_focused().map(|id|format!("t{}",id.0)),
            "layout_focused":self.model.focused_window().map(|id|format!("t{}",id.0)),
            "popup_focused":self.active_popup().map(|id|format!("t{}",id.0)),
            "popups":self.popups_info(),
            "attention":self.attention_windows().len(),
            "workspaces":workspaces,"windows":windows})
    }
    fn render_job(
        &self,
        grid: &mut Grid,
        id: WindowId,
        job: &Job,
        content: layout::Rect,
        clip: layout::Rect,
        focused: bool,
    ) {
        if clip.width <= 0 || clip.height <= 0 {
            return;
        }
        let frame = job.runtime.frame();
        grid.regions.push(crate::wire::HitRegion {
            window: id,
            x: clip.x as u16,
            y: clip.y as u16,
            width: clip.width as u16,
            height: clip.height as u16,
            source_x: (clip.x - content.x) as u16,
            source_y: (clip.y - content.y) as u16,
        });
        let (assets, placements) = job.runtime.image_layers(&frame, content, clip, id.0);
        let used: usize = grid.image_assets.iter().map(|a| a.png.len()).sum();
        if used + assets.iter().map(|a| a.png.len()).sum::<usize>() <= 4 * 1024 * 1024 {
            grid.image_assets.extend(assets);
            grid.image_placements.extend(placements);
        }
        for y in clip.y..clip.y + clip.height {
            for x in clip.x..clip.x + clip.width {
                let row = (y - content.y) as usize;
                let col = (x - content.x) as usize;
                let mut cell = if row < frame.rows && col < frame.columns {
                    Cell::from_runtime(frame.cell(row, col))
                } else {
                    Cell::blank()
                };
                if (cell.spacer && x == clip.x) || (cell.wide && x + 1 >= clip.x + clip.width) {
                    cell = Cell::blank();
                }
                grid.cells[y as usize * usize::from(grid.width) + x as usize] = cell;
            }
        }
        if focused && job.exited.is_none() {
            let modes = job.runtime.mode();
            grid.mode = u32::from(modes.contains(TermMode::APP_CURSOR))
                | u32::from(modes.contains(TermMode::BRACKETED_PASTE)) << 1
                | u32::from(modes.intersects(
                    TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
                )) << 2
                | u32::from(modes.contains(TermMode::SGR_MOUSE)) << 3;
            if self.copy.is_none() {
                if let Some((row, col)) = frame.cursor {
                    let x = content.x + col as i32;
                    let y = content.y + row as i32;
                    if clip.contains(x, y) {
                        grid.cursor = Some((x as u16, y as u16));
                    }
                }
            }
        }
    }
    pub fn compose(&mut self) -> Grid {
        let mut tiles = self.motion.present(Instant::now());
        let copy_popup = self.copy.filter(|id| self.popups.contains_key(id));
        if let Some(id) = self.copy {
            if copy_popup.is_some() {
                tiles.clear();
            } else if let Some(workspace) = self.owner(id) {
                let column = self
                    .model
                    .workspaces
                    .iter()
                    .flat_map(|w| &w.columns)
                    .find(|c| c.windows.iter().any(|w| w.id == id))
                    .map(|c| c.id)
                    .or_else(|| self.hidden.get(&id).map(|h| h.column))
                    .unwrap();
                let rect =
                    layout::Rect::new(0, 1, i32::from(self.size.0), i32::from(self.size.1) - 1);
                tiles = vec![layout::Tile {
                    window: id,
                    workspace,
                    column,
                    rect,
                    clip: rect,
                }];
            }
        }
        let chrome = render::compose_chrome(
            &self.model,
            &self.layout,
            &tiles,
            self.config.ascii,
            if self.copy.is_some() {
                "COPY / PgUp PgDn scroll · Esc returns live"
            } else {
                ""
            },
        );
        let (bg, text, muted, mut focus) = match self.config.theme.as_str() {
            "light" => (
                Paint::Rgb(246, 244, 238),
                Paint::Rgb(33, 39, 49),
                Paint::Rgb(100, 110, 124),
                Paint::Rgb(37, 82, 195),
            ),
            "ansi16" => (
                Paint::Default,
                Paint::Indexed(7),
                Paint::Indexed(8),
                Paint::Indexed(12),
            ),
            "inherit" => (
                Paint::Default,
                Paint::Default,
                Paint::Indexed(8),
                Paint::Indexed(4),
            ),
            _ => (
                Paint::Rgb(20, 23, 29),
                Paint::Rgb(230, 227, 218),
                Paint::Rgb(87, 104, 130),
                Paint::Rgb(112, 211, 218),
            ),
        };
        if let Paint::Rgb(r, g, b) = focus {
            let strength = self.motion.emphasis(Instant::now());
            let blend = |channel: u8| {
                (f64::from(channel) + (255.0 - f64::from(channel)) * strength * 0.55).round() as u8
            };
            focus = Paint::Rgb(blend(r), blend(g), blend(b));
        }
        let mut grid = Grid {
            width: self.size.0,
            height: self.size.1,
            cells: chrome
                .cells
                .iter()
                .map(|c| Cell {
                    text: c.character.to_string(),
                    fg: match c.ink {
                        Ink::Focus => focus.clone(),
                        Ink::Muted => muted.clone(),
                        _ => text.clone(),
                    },
                    bg: bg.clone(),
                    attrs: 0,
                    wide: false,
                    spacer: false,
                })
                .collect(),
            cursor: None,
            mode: 0,
            focused: self.copy.or_else(|| self.effective_focused()),
            scrollback: self.copy,
            history_available: self.copy.is_some(),
            regions: vec![],
            navigation: vec![],
            image_assets: vec![],
            image_placements: vec![],
            workspaces: self
                .model
                .workspaces
                .iter()
                .map(|w| {
                    (
                        w.id.0,
                        w.name.clone(),
                        self.windows()
                            .filter(|id| self.owner(*id) == Some(w.id))
                            .count(),
                    )
                })
                .collect(),
        };
        for tile in &tiles {
            let Some(job) = self.jobs.get(&tile.window) else {
                continue;
            };
            let content = self.layout.chrome.content(tile.rect);
            let clip = content
                .intersection(tile.clip)
                .intersection(layout::Rect::new(
                    0,
                    i32::from(grid.height > 2),
                    i32::from(grid.width),
                    i32::from(grid.height) - i32::from(grid.height > 2),
                ));
            let focused = Some(tile.window) == grid.focused;
            self.render_job(&mut grid, tile.window, job, content, clip, focused);
        }
        if self.layout.chrome == Chrome::Framed {
            for tile in &tiles {
                if tile.rect.width < 4 || tile.rect.height < 4 {
                    continue;
                }
                let job = self.jobs.get(&tile.window);
                let title = format!(
                    " {} {} {} ",
                    if Some(tile.window) == grid.focused {
                        "*"
                    } else {
                        " "
                    },
                    format_args!("t{}", tile.window.0),
                    job.map_or("empty · weave window start", |job| {
                        if job.title.ends_with("sh") {
                            job.title.as_str()
                        } else {
                            job.runtime.title().unwrap_or(&job.title)
                        }
                    })
                );
                let clip = tile
                    .rect
                    .intersection(tile.clip)
                    .intersection(layout::Rect::new(
                        0,
                        0,
                        i32::from(grid.width),
                        i32::from(grid.height),
                    ));
                for x in (tile.rect.x + 1).max(clip.x)
                    ..(tile.rect.x + tile.rect.width - 1).min(clip.x + clip.width)
                {
                    if clip.contains(x, tile.rect.y) {
                        let cell = &mut grid.cells
                            [tile.rect.y as usize * usize::from(grid.width) + x as usize];
                        cell.text = if self.config.ascii {
                            "-"
                        } else if Some(tile.window) == grid.focused {
                            "━"
                        } else {
                            "─"
                        }
                        .into();
                    }
                }
                for (i, c) in title
                    .chars()
                    .take(tile.rect.width.saturating_sub(4) as usize)
                    .enumerate()
                {
                    let x = tile.rect.x + 2 + i as i32;
                    let y = tile.rect.y;
                    if clip.contains(x, y) {
                        let cell =
                            &mut grid.cells[y as usize * usize::from(grid.width) + x as usize];
                        cell.text = if c.is_ascii() && !c.is_control() {
                            c
                        } else {
                            '?'
                        }
                        .to_string();
                    }
                }
            }
        }
        if let Some(id) = copy_popup {
            let rect = layout::Rect::new(0, 1, i32::from(self.size.0), i32::from(self.size.1) - 1);
            let content = self.layout.chrome.content(rect);
            let clip = content.intersection(rect).intersection(layout::Rect::new(
                0,
                i32::from(grid.height > 2),
                i32::from(grid.width),
                i32::from(grid.height) - i32::from(grid.height > 2),
            ));
            if let Some(job) = self.jobs.get(&id) {
                self.render_job(&mut grid, id, job, content, clip, true);
            }
        } else if self.copy.is_none() {
            let bounds = popup_bounds(self.size, &self.config);
            let order = self.popup_order.clone();
            for id in order {
                let (Some(popup), Some(job)) = (self.popups.get(&id), self.jobs.get(&id)) else {
                    continue;
                };
                let rect = popup_rect(popup.geometry, bounds);
                grid.image_placements.retain(|placement| {
                    let placed = layout::Rect::new(
                        i32::from(placement.x),
                        i32::from(placement.y),
                        i32::from(placement.columns),
                        i32::from(placement.rows),
                    );
                    placed.intersection(rect).width == 0 || placed.intersection(rect).height == 0
                });
                let active = self.active_popup() == Some(id);
                let content = Chrome::Framed.content(rect);
                let clip = content.intersection(layout::Rect::new(
                    0,
                    0,
                    i32::from(grid.width),
                    i32::from(grid.height),
                ));
                self.render_job(&mut grid, id, job, content, clip, active);
                let title = format!(
                    " {} t{} {}{} ",
                    if active { "*" } else { " " },
                    id.0,
                    if job.title.ends_with("sh") {
                        job.title.as_str()
                    } else {
                        job.runtime.title().unwrap_or(&job.title)
                    },
                    job.exited
                        .as_deref()
                        .map(|status| format!(" [exit {status}]"))
                        .unwrap_or_default()
                );
                draw_popup_frame(
                    &mut grid,
                    rect,
                    active,
                    &title,
                    self.config.ascii,
                    (&focus, &text, &bg),
                );
            }
        }
        let titles: Vec<_> = self
            .windows()
            .map(|id| crate::ui::Terminal {
                id,
                workspace: self.owner(id).unwrap(),
                title: self
                    .jobs
                    .get(&id)
                    .map_or_else(|| "empty".into(), |j| j.title.clone()),
                hidden: self.hidden.contains_key(&id),
                status: self.reports.get(&id).and_then(|r| r.status.clone()),
                attention: self.reports.get(&id).and_then(|r| r.attention.clone()),
            })
            .collect();
        if self.copy.is_none() {
            crate::ui::decorate(&mut grid, &self.model, &self.config, &self.name, &titles);
        } else if grid.height > 2 {
            let label = format!(
                " COPY / {}   / search   v select   y copy   PgUp PgDn   Esc live",
                self.name
            );
            crate::ui::text(&mut grid, (0, 0), self.size.0, &label, &focus, &bg, true);
        }
        let used: std::collections::BTreeSet<u64> =
            grid.image_placements.iter().map(|p| p.id).collect();
        grid.image_assets.retain(|a| used.contains(&a.id));
        grid
    }
}
fn draw_popup_frame(
    grid: &mut Grid,
    rect: layout::Rect,
    active: bool,
    title: &str,
    ascii: bool,
    colors: (&Paint, &Paint, &Paint),
) {
    let (focus, text, bg) = colors;
    if rect.width < 4 || rect.height < 4 {
        return;
    }
    let clip = rect.intersection(layout::Rect::new(
        0,
        0,
        i32::from(grid.width),
        i32::from(grid.height),
    ));
    let ink = if active { focus } else { text };
    let (horizontal, vertical, tl, tr, bl, br) = if ascii {
        ('-', '|', '+', '+', '+', '+')
    } else if active {
        ('━', '┃', '╭', '╮', '╰', '╯')
    } else {
        ('─', '│', '╭', '╮', '╰', '╯')
    };
    let mut put = |x: i32, y: i32, character: char| {
        if clip.contains(x, y) {
            let cell = &mut grid.cells[y as usize * usize::from(grid.width) + x as usize];
            cell.text = if ascii && !character.is_ascii() {
                '?'
            } else {
                character
            }
            .to_string();
            cell.fg = ink.clone();
            cell.bg = bg.clone();
            cell.attrs = 0;
            cell.wide = false;
            cell.spacer = false;
        }
    };
    for x in rect.x..rect.x + rect.width {
        put(x, rect.y, horizontal);
        put(x, rect.y + rect.height - 1, horizontal);
    }
    for y in rect.y..rect.y + rect.height {
        put(rect.x, y, vertical);
        put(rect.x + rect.width - 1, y, vertical);
    }
    put(rect.x, rect.y, tl);
    put(rect.x + rect.width - 1, rect.y, tr);
    put(rect.x, rect.y + rect.height - 1, bl);
    put(rect.x + rect.width - 1, rect.y + rect.height - 1, br);
    for (index, character) in title
        .chars()
        .take(rect.width.saturating_sub(4) as usize)
        .enumerate()
    {
        put(
            rect.x + 2 + index as i32,
            rect.y,
            if character.is_ascii() && !character.is_control() {
                character
            } else {
                '?'
            },
        );
    }
}

fn grid_text(grid: &Grid) -> String {
    let width = usize::from(grid.width);
    let lines: Vec<_> = grid
        .cells
        .chunks(width)
        .take(usize::from(grid.height))
        .map(|row| {
            let mut line = String::new();
            for cell in row {
                if !cell.spacer {
                    line.push_str(&cell.text);
                }
            }
            line.trim_end().to_string()
        })
        .collect();
    lines.join("\n")
}
fn shell_arguments(shell: &str) -> Vec<&'static str> {
    if std::path::Path::new(shell)
        .file_name()
        .is_some_and(|name| name == "fish")
    {
        vec!["-l", "--init-command", "function fish_greeting; end"]
    } else {
        vec!["-l"]
    }
}

fn popup_bounds(size: (u16, u16), config: &Config) -> layout::Rect {
    let sidebar = i32::from(crate::ui::sidebar_width(config, size.0, size.1));
    let footer = i32::from(crate::ui::footer_height(config, size.1));
    let top = i32::from(size.1 > 2);
    let width = (i32::from(size.0) - sidebar).max(2);
    let height = (i32::from(size.1) - top - footer).max(1);
    layout::Rect::new(sidebar, top, width, height)
}
fn popup_measure(measure: PopupMeasure, total: i32) -> i32 {
    match measure {
        PopupMeasure::Cells(n) => i32::from(n),
        PopupMeasure::Percent(n) => (total * i32::from(n) / 100).max(1),
    }
}
fn popup_rect(geometry: PopupGeometry, bounds: layout::Rect) -> layout::Rect {
    let width = popup_measure(geometry.width, bounds.width).clamp(2, bounds.width.max(2));
    let height = popup_measure(geometry.height, bounds.height).clamp(1, bounds.height.max(1));
    let x = geometry
        .x
        .map(|value| popup_measure(value, bounds.width))
        .unwrap_or((bounds.width - width) / 2)
        .clamp(0, (bounds.width - width).max(0));
    let y = geometry
        .y
        .map(|value| popup_measure(value, bounds.height))
        .unwrap_or((bounds.height - height) / 2)
        .clamp(0, (bounds.height - height).max(0));
    layout::Rect::new(bounds.x + x, bounds.y + y, width, height)
}
fn parse_popup_measure(value: &str) -> Result<PopupMeasure> {
    if let Some(percent) = value.strip_suffix('%') {
        let n: u16 = percent.parse().context("invalid popup percentage")?;
        ensure!((1..=100).contains(&n), "popup percentage must be 1..100");
        Ok(PopupMeasure::Percent(n))
    } else {
        let n: u16 = value.parse().context("invalid popup size")?;
        ensure!((1..=400).contains(&n), "popup cells must be 1..400");
        Ok(PopupMeasure::Cells(n))
    }
}

pub fn valid_name(name: &str) -> Result<()> {
    let reserved = name
        .get(1..)
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && name.starts_with(['s', 'w', 't', 'c']);
    ensure!(
        !reserved,
        "names of the form sN, wN, tN or cN are reserved for IDs"
    );
    ensure!(
        !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)),
        "name must contain 1..64 letters, digits, '-' or '_'"
    );
    Ok(())
}
pub fn take_option(args: &mut Vec<String>, option: &str) -> Result<Option<String>> {
    if let Some(index) = args
        .iter()
        .take_while(|s| s.as_str() != "--")
        .position(|s| s == option)
    {
        ensure!(index + 1 < args.len(), "{option} requires a value");
        let value = args.remove(index + 1);
        args.remove(index);
        Ok(Some(value))
    } else {
        Ok(None)
    }
}
pub fn take_flag(args: &mut Vec<String>, option: &str) -> bool {
    if let Some(index) = args
        .iter()
        .take_while(|s| s.as_str() != "--")
        .position(|s| s == option)
    {
        args.remove(index);
        true
    } else {
        false
    }
}
fn direction_delta(direction: &str) -> Result<i32> {
    match direction {
        "left" | "up" | "previous" => Ok(-1),
        "right" | "down" | "next" => Ok(1),
        _ => bail!("direction must be left/right/up/down/previous/next"),
    }
}
fn parse_width(value: &str) -> Result<Width> {
    if value == "auto" {
        return Ok(Width::Auto);
    }
    if let Some((n, d)) = value.split_once('/') {
        let (n, d): (u16, u16) = (n.parse()?, d.parse()?);
        ensure!(n > 0 && d > 0 && n <= d, "invalid width fraction");
        Ok(Width::Fraction(n, d))
    } else {
        let n: u16 = value.parse()?;
        ensure!((12..=400).contains(&n), "cell width must be 12..400");
        Ok(Width::Cells(n))
    }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    #[test]
    fn quiet_startup_is_scoped_to_default_fish_shells() {
        assert_eq!(
            shell_arguments("/usr/bin/fish"),
            ["-l", "--init-command", "function fish_greeting; end"]
        );
        assert_eq!(shell_arguments("fish"), shell_arguments("/usr/bin/fish"));
        assert_eq!(shell_arguments("/bin/bash"), ["-l"]);
        assert_eq!(shell_arguments("/bin/sh"), ["-l"]);
    }

    #[test]
    #[ignore = "requires Fish installed on PATH"]
    fn fish_loads_configuration_without_greeting_and_keeps_manual_fastfetch() -> Result<()> {
        let root = std::env::temp_dir().join(format!("weave-fish-startup-{}", std::process::id()));
        std::fs::create_dir_all(root.join("fish"))?;
        std::fs::write(
            root.join("fish/config.fish"),
            "set -gx WEAVE_CONFIG_LOADED yes\nfunction fastfetch; echo MANUAL_FASTFETCH; end\nfunction fish_greeting; fastfetch; end\nfunction fish_prompt; printf 'READY> '; end\n",
        )?;
        let env = vec![(
            "XDG_CONFIG_HOME".into(),
            root.to_string_lossy().into_owned(),
        )];
        let result = (|| -> Result<()> {
            let mut normal =
                Runtime::spawn_with("fish", &["-l"], Size::new(24, 100)?, &env, None, 100)?;
            normal.wait_for("normal Fish greeting", |r| {
                r.screen().contains("MANUAL_FASTFETCH")
            })?;
            drop(normal);
            let mut quiet = Runtime::spawn_with(
                "fish",
                &shell_arguments("fish"),
                Size::new(24, 100)?,
                &env,
                None,
                100,
            )?;
            quiet.wait_for("quiet Fish prompt", |r| r.screen().contains("READY>"))?;
            assert!(!quiet.screen().contains("MANUAL_FASTFETCH"));
            quiet.write(b"printf 'CONFIG:%s\\n' $WEAVE_CONFIG_LOADED\n")?;
            quiet.wait_for("loaded Fish config", |r| r.screen().contains("CONFIG:yes"))?;
            quiet.write(b"fastfetch\n")?;
            quiet.wait_for("manual Fastfetch", |r| {
                r.screen().contains("MANUAL_FASTFETCH")
            })?;
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(root);
        result
    }
}

#[cfg(test)]
mod attention_tests {
    use super::*;

    fn session_with_windows() -> Result<(Session, WindowId, WindowId)> {
        let mut session = Session::blank("s1".into(), "main".into(), Config::default())?;
        let workspace = session.create_workspace("main")?;
        session.model.shown.push(workspace);
        session.model.focused = Some(workspace);
        session.model.spawn(Fixture::Shell);
        let first = session.model.focused_window().unwrap();
        session.model.spawn(Fixture::Shell);
        let second = session.model.focused_window().unwrap();
        Ok((session, first, second))
    }

    #[test]
    fn reports_validate_navigate_and_acknowledge_separately() -> Result<()> {
        let (mut session, first, second) = session_with_windows()?;
        session.set_status(first, Some("building".into()))?;
        session.request_attention(first, "first".into())?;
        session.request_attention(second, "second".into())?;
        assert!(session.set_status(first, Some("bad\n".into())).is_err());
        assert!(session.request_attention(first, " ".into()).is_err());
        session.focus(first)?;
        session.focus_attention(1)?;
        assert_eq!(session.model.focused_window(), Some(second));
        session.focus_attention(1)?;
        assert_eq!(session.model.focused_window(), Some(first));
        session.focus_attention(-1)?;
        assert_eq!(session.model.focused_window(), Some(second));
        let acknowledged = session.acknowledge(&[second])?;
        assert_eq!(acknowledged, vec![second]);
        assert_eq!(
            session
                .reports
                .get(&second)
                .and_then(|r| r.attention.clone()),
            None
        );
        assert_eq!(
            session
                .reports
                .get(&first)
                .and_then(|r| r.status.as_deref()),
            Some("building")
        );
        session.acknowledge(&[first])?;
        assert!(session.acknowledge(&[WindowId(999)]).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    #[test]
    fn popup_geometry_floats_and_clamps_to_narrow_bounds() -> Result<()> {
        let bounds = layout::Rect::new(0, 1, 80, 22);
        let rect = popup_rect(PopupGeometry::default(), bounds);
        assert_eq!(rect, layout::Rect::new(16, 4, 48, 15));
        let explicit = PopupGeometry {
            width: parse_popup_measure("40")?,
            height: parse_popup_measure("10")?,
            x: Some(parse_popup_measure("5")?),
            y: Some(parse_popup_measure("2")?),
        };
        assert_eq!(
            popup_rect(explicit, bounds),
            layout::Rect::new(5, 3, 40, 10)
        );
        let narrow = layout::Rect::new(0, 1, 24, 6);
        let clamped = popup_rect(
            PopupGeometry {
                width: PopupMeasure::Cells(50),
                height: PopupMeasure::Cells(20),
                x: Some(PopupMeasure::Cells(30)),
                y: Some(PopupMeasure::Cells(30)),
            },
            narrow,
        );
        assert_eq!(clamped, narrow);
        assert!(parse_popup_measure("0").is_err());
        assert!(parse_popup_measure("101%").is_err());
        assert!(parse_popup_measure("wide").is_err());
        Ok(())
    }
}
