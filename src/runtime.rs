use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TrySendError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use anyhow::{Context, Result, bail};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};

/// One rendered terminal cell. The native backend owns this shape; there is no
/// second backend to abstract over in M0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub c: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub zero_width: Vec<char>,
    pub image: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            c: ' ',
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            zero_width: Vec::new(),
            image: false,
        }
    }
}

/// A complete screen snapshot. Tiles are copied from snapshots, so a hidden
/// runtime keeps producing output without changing any already composed view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub rows: usize,
    pub columns: usize,
    cells: Vec<Cell>,
    pub cursor: Option<(usize, usize)>,
    pub alternate: bool,
    pub image_cells: Vec<(usize, usize, u32, u16, u16)>,
}

impl Frame {
    pub fn blank(rows: usize, columns: usize) -> Self {
        Self {
            rows,
            columns,
            cells: vec![Cell::default(); rows.saturating_mul(columns)],
            cursor: None,
            alternate: false,
            image_cells: vec![],
        }
    }

    pub fn cell(&self, row: usize, column: usize) -> &Cell {
        &self.cells[row * self.columns + column]
    }

    pub(crate) fn set(&mut self, row: usize, column: usize, cell: Cell) {
        self.cells[row * self.columns + column] = cell;
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        for row in 0..self.rows {
            for column in 0..self.columns {
                let cell = self.cell(row, column);
                // The spacer half of a wide glyph has no character of its own.
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                text.push(cell.c);
                text.extend(cell.zero_width.iter());
            }
            text.push('\n');
        }
        text
    }

    /// Copy a clipped region. A wide glyph split by either edge loses both
    /// halves because a renderer cannot draw half a cell.
    pub fn copy_region(&self, top: usize, left: usize, rows: usize, columns: usize) -> Frame {
        let mut out = Frame::blank(rows, columns);
        for row in 0..rows {
            for column in 0..columns {
                let source_row = top.saturating_add(row);
                let source_column = left.saturating_add(column);
                if source_row >= self.rows || source_column >= self.columns {
                    continue;
                }
                let mut cell = self.cell(source_row, source_column).clone();
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) && column == 0 {
                    cell = Cell::default();
                }
                if cell.flags.contains(Flags::WIDE_CHAR) && column + 1 >= columns {
                    cell = Cell::default();
                }
                out.set(row, column, cell);
            }
        }
        out
    }

    /// Draw a source frame at a destination offset, clipping to the destination.
    pub fn blit(&mut self, top: usize, left: usize, source: &Frame) {
        for row in 0..source.rows {
            for column in 0..source.columns {
                let Some(destination_row) = top.checked_add(row) else {
                    continue;
                };
                let Some(destination_column) = left.checked_add(column) else {
                    continue;
                };
                if destination_row >= self.rows || destination_column >= self.columns {
                    continue;
                }
                let mut cell = source.cell(row, column).clone();
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                    && (column == 0 || destination_column == 0)
                {
                    cell = Cell::default();
                }
                if cell.flags.contains(Flags::WIDE_CHAR)
                    && (column + 1 >= source.columns || destination_column + 1 >= self.columns)
                {
                    cell = Cell::default();
                }
                self.set(destination_row, destination_column, cell);
            }
        }
    }

    pub fn position(&self, needle: char) -> Option<(usize, usize)> {
        for row in 0..self.rows {
            for column in 0..self.columns {
                if self.cell(row, column).c == needle {
                    return Some((row, column));
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    rows: u16,
    columns: u16,
}

impl Size {
    pub fn new(rows: u16, columns: u16) -> Result<Self> {
        anyhow::ensure!(
            rows > 0 && columns >= 2,
            "size requires rows > 0 and columns >= 2"
        );
        Ok(Self { rows, columns })
    }

    fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.columns,
            pixel_width: self.columns.saturating_mul(8),
            pixel_height: self.rows.saturating_mul(16),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.columns.into()
    }
}

#[derive(Clone, Default)]
struct Events(Rc<RefCell<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

/// The emulator alone. Pure fidelity tests use it without a PTY; `Runtime`
/// owns one of these next to the child it feeds.
struct Emulator {
    terminal: Term<Events>,
    parser: Processor,
    events: Events,
    size: Size,
}

impl Emulator {
    fn new(size: Size) -> Self {
        let events = Events::default();
        // Let the emulator report both copy and paste requests, then deny both
        // in state. The runtime never writes the host clipboard.
        let config = Config {
            osc52: Osc52::CopyPaste,
            ..Config::default()
        };
        let terminal = Term::new(config, &size, events.clone());
        Self {
            terminal,
            parser: Processor::new(),
            events,
            size,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.terminal, bytes);
    }

    fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.0.borrow_mut())
    }

    fn resize(&mut self, size: Size) {
        self.terminal.resize(size);
        self.size = size;
    }

    fn mode(&self) -> TermMode {
        *self.terminal.mode()
    }

    fn history(&self) -> Result<crate::history::Snapshot> {
        let grid = self.terminal.grid();
        let mut text = String::new();
        let mut top = 0;
        for row in -(grid.history_size() as i32)..i32::from(self.size.rows) {
            if row == -(grid.display_offset() as i32) {
                top = text.len();
            }
            let line = &grid[Line(row)];
            let columns = usize::from(self.size.columns);
            for col in 0..columns {
                let cell = &line[Column(col)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
                    text.push(' ');
                } else {
                    text.push(cell.c);
                    if let Some(extra) = cell.zerowidth() {
                        for &c in extra {
                            if !c.is_control() {
                                text.push(c);
                            }
                            anyhow::ensure!(
                                text.len() <= crate::history::MAX_TEXT,
                                "history exceeds snapshot limit"
                            );
                        }
                    }
                }
                anyhow::ensure!(
                    text.len() <= crate::history::MAX_TEXT,
                    "history exceeds snapshot limit"
                );
            }
            if !line[Column(columns - 1)].flags.contains(Flags::WRAPLINE) {
                text.truncate(text.trim_end_matches(' ').len());
                if row + 1 < i32::from(self.size.rows) {
                    text.push('\n');
                }
            }
        }
        Ok(crate::history::Snapshot {
            top: top.min(text.len()),
            text,
        })
    }

    fn frame(&self) -> Frame {
        let mut frame = Frame::blank(self.size.rows.into(), self.size.columns.into());
        let grid = self.terminal.grid();
        for row in 0..frame.rows {
            for column in 0..frame.columns {
                let source = &grid[Line(row as i32 - grid.display_offset() as i32)][Column(column)];
                frame.set(
                    row,
                    column,
                    Cell {
                        c: source.c,
                        fg: source.fg,
                        bg: source.bg,
                        flags: source.flags,
                        zero_width: source.zerowidth().map_or_else(Vec::new, <[char]>::to_vec),
                        image: false,
                    },
                );
            }
        }
        let mode = self.mode();
        frame.alternate = mode.contains(TermMode::ALT_SCREEN);
        if mode.contains(TermMode::SHOW_CURSOR) {
            let point = grid.cursor.point;
            let line = point.line.0 + grid.display_offset() as i32;
            if line >= 0 && (line as usize) < frame.rows && point.column.0 < frame.columns {
                frame.cursor = Some((line as usize, point.column.0));
            }
        }
        frame
    }
}

enum Output {
    Bytes(Vec<u8>),
    Eof,
    Error(std::io::Error),
}

/// Disposable M0 runtime. No client, renderer, or layout owns its PTY.
pub struct Runtime {
    master: Box<dyn MasterPty + Send>,
    input: Arc<(Mutex<VecDeque<u8>>, Condvar)>,
    stopped: Arc<AtomicBool>,
    workers: Vec<std::thread::JoinHandle<()>>,
    eof: bool,
    child: Box<dyn Child + Send + Sync>,
    output: Receiver<Output>,
    emulator: Emulator,
    size: Size,
    pub replies: usize,
    pub denied_clipboard: usize,
    title: Option<String>,
    graphics_decoder: crate::graphics::Decoder,
    images: crate::graphics::Images,
    cropped_images: Vec<(i32, usize, u32, u16, u16)>,
}

impl Runtime {
    pub fn spawn(program: &str, args: &[&str], size: Size) -> Result<Self> {
        Self::spawn_with(program, args, size, &[], None, 2000)
    }

    pub fn spawn_with(
        program: &str,
        args: &[&str],
        size: Size,
        env: &[(String, String)],
        cwd: Option<&str>,
        history: usize,
    ) -> Result<Self> {
        let pair = portable_pty::native_pty_system()
            .openpty(size.pty())
            .context("allocate PTY")?;
        let mut reader = pair.master.try_clone_reader().context("clone PTY reader")?;
        let mut writer = pair.master.take_writer().context("open PTY writer")?;
        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.env("TERM", "xterm-256color");
        for (key, value) in env {
            command.env(key, value);
        }
        if let Some(cwd) = cwd {
            command.cwd(cwd);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .context("spawn PTY child")?;
        drop(pair.slave);

        let fd = pair
            .master
            .as_raw_fd()
            .context("PTY has no native descriptor")?;
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        anyhow::ensure!(
            flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
            "set PTY nonblocking"
        );
        let stopped = Arc::new(AtomicBool::new(false));
        let reader_stop = stopped.clone();
        let (tx, output) = mpsc::sync_channel(8);
        let reader_worker = std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while !reader_stop.load(Ordering::Relaxed) {
                let mut ready = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut ready, 1, 50) } <= 0 {
                    continue;
                }
                let message = match reader.read(&mut buffer) {
                    Ok(0) => Output::Eof,
                    Ok(count) => Output::Bytes(buffer[..count].to_vec()),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    // Linux PTY masters report EIO after the final slave closes.
                    Err(error) if cfg!(target_os = "linux") && error.raw_os_error() == Some(5) => {
                        Output::Eof
                    }
                    Err(error) => Output::Error(error),
                };
                let finished = !matches!(message, Output::Bytes(_));
                let mut pending = message;
                loop {
                    match tx.try_send(pending) {
                        Ok(()) => break,
                        Err(TrySendError::Full(message)) => {
                            if reader_stop.load(Ordering::Relaxed) {
                                return;
                            }
                            pending = message;
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(TrySendError::Disconnected(_)) => return,
                    }
                }
                if finished {
                    break;
                }
            }
        });
        let writer_stop = stopped.clone();
        let input = Arc::new((Mutex::new(VecDeque::<u8>::new()), Condvar::new()));
        let writer_input = input.clone();
        let writer_worker = std::thread::spawn(move || {
            while !writer_stop.load(Ordering::Relaxed) {
                let (mutex, ready) = &*writer_input;
                let mut queue = mutex.lock().unwrap();
                if queue.is_empty() {
                    queue = ready
                        .wait_timeout(queue, Duration::from_millis(50))
                        .unwrap()
                        .0;
                }
                let length = queue.len().min(16384);
                let bytes: Vec<_> = queue.drain(..length).collect();
                drop(queue);
                let mut offset = 0;
                while offset < bytes.len() && !writer_stop.load(Ordering::Relaxed) {
                    match writer.write(&bytes[offset..]) {
                        Ok(0) => return,
                        Ok(n) => offset += n,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2))
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    }
                }
            }
        });
        let mut emulator = Emulator::new(size);
        let config = Config {
            scrolling_history: history,
            osc52: Osc52::CopyPaste,
            ..Config::default()
        };
        emulator.terminal.set_options(config);
        Ok(Self {
            master: pair.master,
            input,
            stopped,
            workers: vec![reader_worker, writer_worker],
            eof: false,
            child,
            output,
            emulator,
            size,
            replies: 0,
            denied_clipboard: 0,
            title: None,
            graphics_decoder: crate::graphics::Decoder::default(),
            images: crate::graphics::Images::default(),
            cropped_images: vec![],
        })
    }

    /// A bounded batch gives quiet windows and command sockets a turn under load.
    pub fn pump(&mut self) -> Result<bool> {
        let mut changed = false;
        for _ in 0..8 {
            match self.output.try_recv() {
                Ok(Output::Bytes(bytes)) => {
                    self.process(&bytes)?;
                    changed = true;
                }
                Ok(Output::Error(error)) => return Err(error).context("read PTY"),
                Ok(Output::Eof) => {
                    self.eof = true;
                    break;
                }
                _ => break,
            }
        }
        Ok(changed)
    }

    pub fn exited(&mut self) -> Result<Option<String>> {
        if self.eof {
            Ok(self.child.try_wait()?.map(|status| status.to_string()))
        } else {
            Ok(None)
        }
    }

    pub fn history(&self) -> Result<crate::history::Snapshot> {
        self.emulator.history()
    }

    pub fn scroll(&mut self, lines: i32) {
        self.emulator.terminal.scroll_display(Scroll::Delta(lines));
    }

    pub fn live(&mut self) {
        self.emulator.terminal.scroll_display(Scroll::Bottom);
    }

    pub fn hangup(&mut self, force: bool) -> Result<()> {
        if let Some(pid) = self.child.process_id() {
            let signal = if force { libc::SIGKILL } else { libc::SIGHUP };
            // Job-control pipelines have their own process groups but retain the PTY session.
            if let Ok(entries) = std::fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    let Ok(target) = entry.file_name().to_string_lossy().parse::<i32>() else {
                        continue;
                    };
                    let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                        continue;
                    };
                    let Some((_, fields)) = stat.rsplit_once(')') else {
                        continue;
                    };
                    let session = fields
                        .split_whitespace()
                        .nth(3)
                        .and_then(|s| s.parse::<u32>().ok());
                    if session == Some(pid) {
                        unsafe {
                            libc::kill(target, signal);
                        }
                    }
                }
            }
            unsafe {
                libc::kill(-(pid as i32), signal);
            }
        }
        if force {
            let _ = self.child.kill();
        }
        Ok(())
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn pid(&self) -> Result<u32> {
        self.child.process_id().context("child has no process ID")
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        anyhow::ensure!(bytes.len() <= 65536, "PTY input chunk exceeds 64 KiB");
        let (mutex, ready) = &*self.input;
        let mut queue = mutex
            .lock()
            .map_err(|_| anyhow::anyhow!("PTY input lock poisoned"))?;
        anyhow::ensure!(
            queue.len() + bytes.len() <= 128 * 1024,
            "PTY input overloaded (128 KiB queue)"
        );
        queue.extend(bytes);
        ready.notify_one();
        Ok(())
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        if size != self.size {
            self.master.resize(size.pty()).context("resize PTY")?;
            // Image cells are pixels anchored in the grid, not paragraphs to reflow.
            let grid = self.emulator.terminal.grid_mut();
            let before = grid.cursor.point.line.0;
            let mut markers = std::mem::take(&mut self.cropped_images);
            for row in -(grid.history_size() as i32)..i32::from(self.size.rows) {
                for col in 0..usize::from(self.size.columns) {
                    let cell = &mut grid[Line(row)][Column(col)];
                    if cell.c == crate::graphics::MARKER {
                        if let Some((id, x, y)) = cell
                            .hyperlink()
                            .and_then(|h| crate::graphics::parse_marker(h.uri()))
                        {
                            markers.push((row, col, id, x, y));
                        }
                        *cell = alacritty_terminal::term::cell::Cell::default();
                    }
                }
            }
            self.emulator.resize(size);
            let grid = self.emulator.terminal.grid_mut();
            let delta = grid.cursor.point.line.0 - before;
            for (row, col, id, x, y) in markers {
                let row = row + delta;
                if !self.images.assets.contains_key(&id)
                    || row < -(grid.history_size() as i32)
                    || row >= i32::from(size.rows)
                {
                    continue;
                }
                if col >= usize::from(size.columns) {
                    if self.cropped_images.len() < 48000 {
                        self.cropped_images.push((row, col, id, x, y));
                    }
                    continue;
                }
                let cell = &mut grid[Line(row)][Column(col)];
                *cell = alacritty_terminal::term::cell::Cell::default();
                cell.c = crate::graphics::MARKER;
                cell.set_hyperlink(Some(alacritty_terminal::term::cell::Hyperlink::new(
                    None::<String>,
                    crate::graphics::marker(id, x, y),
                )));
            }
            self.size = size;
        }
        Ok(())
    }

    pub fn alternate_screen(&self) -> bool {
        self.emulator.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn mode(&self) -> TermMode {
        self.emulator.mode()
    }

    pub fn image_layers(
        &self,
        frame: &Frame,
        rect: crate::layout::Rect,
        clip: crate::layout::Rect,
        window: u64,
    ) -> (Vec<crate::graphics::Asset>, Vec<crate::graphics::Placement>) {
        crate::graphics::placements(&frame.image_cells, rect, clip, window, &self.images)
    }
    pub fn frame(&self) -> Frame {
        let mut frame = self.emulator.frame();
        let grid = self.emulator.terminal.grid();
        for row in 0..frame.rows {
            for col in 0..frame.columns {
                let source = &grid[Line(row as i32 - grid.display_offset() as i32)][Column(col)];
                if source.c != crate::graphics::MARKER {
                    continue;
                }
                let Some((id, x, y)) = source
                    .hyperlink()
                    .and_then(|h| crate::graphics::parse_marker(h.uri()))
                else {
                    continue;
                };
                let cell = if let Some(bitmap) = self
                    .images
                    .assets
                    .get(&id)
                    .filter(|b| x < b.columns && y < b.rows)
                {
                    let px = (u32::from(x) * bitmap.pixels.width() / u32::from(bitmap.columns))
                        .min(bitmap.pixels.width() - 1);
                    let py = |offset: u32| {
                        ((u32::from(y) * 4 + offset) * bitmap.pixels.height()
                            / (u32::from(bitmap.rows) * 4))
                            .min(bitmap.pixels.height() - 1)
                    };
                    let top = bitmap.pixels.get_pixel(px, py(1));
                    let bottom = bitmap.pixels.get_pixel(px, py(3));
                    frame.image_cells.push((row, col, id, x, y));
                    Cell {
                        c: '▀',
                        image: true,
                        fg: Color::Spec(alacritty_terminal::vte::ansi::Rgb {
                            r: top[0],
                            g: top[1],
                            b: top[2],
                        }),
                        bg: Color::Spec(alacritty_terminal::vte::ansi::Rgb {
                            r: bottom[0],
                            g: bottom[1],
                            b: bottom[2],
                        }),
                        ..Cell::default()
                    }
                } else {
                    Cell::default()
                };
                frame.set(row, col, cell);
            }
        }
        frame
    }

    pub fn screen(&self) -> String {
        self.frame().text()
    }

    fn process(&mut self, bytes: &[u8]) -> Result<()> {
        for event in self.graphics_decoder.push(bytes) {
            match event {
                crate::graphics::Event::Text(bytes) => {
                    self.emulator.feed(&bytes);
                    if !self.cropped_images.is_empty() {
                        let grid = self.emulator.terminal.grid();
                        let mut rows = std::collections::BTreeMap::new();
                        for row in -(grid.history_size() as i32)..i32::from(self.size.rows) {
                            for col in 0..usize::from(self.size.columns) {
                                let cell = &grid[Line(row)][Column(col)];
                                if cell.c == crate::graphics::MARKER {
                                    if let Some((id, _, sy)) = cell
                                        .hyperlink()
                                        .and_then(|h| crate::graphics::parse_marker(h.uri()))
                                    {
                                        rows.insert((id, sy), row);
                                    }
                                }
                            }
                        }
                        self.cropped_images.retain_mut(|(row, _, id, _, sy)| {
                            if let Some(new) = rows.get(&(*id, *sy)) {
                                *row = *new;
                                true
                            } else {
                                false
                            }
                        });
                    }
                }
                crate::graphics::Event::Command(bytes) => {
                    let outcome = self.images.command(&bytes);
                    if let Some(reply) = outcome.reply {
                        let _ = self.write(&reply);
                    }
                    if let Some(id) = outcome.place {
                        let bitmap = &self.images.assets[&id];
                        let grid = self.emulator.terminal.grid_mut();
                        let point = grid.cursor.point;
                        self.cropped_images
                            .retain(|(_, _, existing, _, _)| *existing != id);
                        for row in -(grid.history_size() as i32)..i32::from(self.size.rows) {
                            for col in 0..usize::from(self.size.columns) {
                                let cell = &mut grid[Line(row)][Column(col)];
                                if cell.c == crate::graphics::MARKER
                                    && cell
                                        .hyperlink()
                                        .and_then(|h| crate::graphics::parse_marker(h.uri()))
                                        .is_some_and(|(existing, _, _)| existing == id)
                                {
                                    *cell = alacritty_terminal::term::cell::Cell::default();
                                }
                            }
                        }
                        for y in 0..bitmap
                            .rows
                            .min(self.size.rows.saturating_sub(point.line.0.max(0) as u16))
                        {
                            for x in 0..bitmap
                                .columns
                                .min(self.size.columns.saturating_sub(point.column.0 as u16))
                            {
                                let cell = &mut grid[Line(point.line.0 + i32::from(y))]
                                    [Column(point.column.0 + usize::from(x))];
                                *cell = alacritty_terminal::term::cell::Cell::default();
                                cell.c = crate::graphics::MARKER;
                                cell.set_hyperlink(Some(
                                    alacritty_terminal::term::cell::Hyperlink::new(
                                        None::<String>,
                                        crate::graphics::marker(id, x, y),
                                    ),
                                ));
                            }
                        }
                        if outcome.advance {
                            grid.cursor.point.line.0 = (point.line.0 + i32::from(bitmap.rows))
                                .min(i32::from(self.size.rows) - 1);
                            grid.cursor.point.column.0 = (point.column.0
                                + usize::from(bitmap.columns))
                            .min(usize::from(self.size.columns) - 1);
                            grid.cursor.input_needs_wrap = false;
                        }
                    }
                }
            }
        }
        let events = self.emulator.take_events();
        for event in events {
            match event {
                Event::Title(title) => {
                    self.title = Some(
                        title
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(128)
                            .collect(),
                    )
                }
                Event::ResetTitle => self.title = None,
                Event::PtyWrite(reply) => {
                    self.write(reply.as_bytes())?;
                    self.replies += 1;
                }
                Event::TextAreaSizeRequest(format) => {
                    let reply = format(alacritty_terminal::event::WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.columns,
                        cell_width: 8,
                        cell_height: 16,
                    });
                    self.write(reply.as_bytes())?;
                }
                Event::ClipboardStore(..) | Event::ClipboardLoad(..) => {
                    self.denied_clipboard += 1;
                }
                // Color queries remain unsupported. Image geometry uses virtual 8x16 cells.
                _ => {}
            }
        }
        Ok(())
    }

    pub fn wait_for(&mut self, description: &str, predicate: impl Fn(&Self) -> bool) -> Result<()> {
        self.wait_for_within(description, Duration::from_secs(5), predicate)
    }

    /// The deadline is absolute. A noisy child cannot keep extending it by
    /// leaving bytes queued: once time is up the wait fails even if output is
    /// still readable.
    pub fn wait_for_within(
        &mut self,
        description: &str,
        timeout: Duration,
        predicate: impl Fn(&Self) -> bool,
    ) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if predicate(self) {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timed out waiting for {description}\n{}", self.screen());
            }
            match self.output.recv_timeout(remaining) {
                Ok(Output::Bytes(bytes)) => self.process(&bytes)?,
                Ok(Output::Eof) | Err(RecvTimeoutError::Disconnected) => {
                    bail!("PTY closed waiting for {description}\n{}", self.screen());
                }
                Ok(Output::Error(error)) => return Err(error).context("read PTY"),
                Err(RecvTimeoutError::Timeout) => {
                    bail!("timed out waiting for {description}\n{}", self.screen());
                }
            }
        }
    }

    pub fn wait_success(&mut self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut status = None;
        let mut eof = false;
        loop {
            if status.is_none() {
                status = self.child.try_wait().context("poll child exit")?;
            }
            if let Some(status) = status.as_ref().filter(|_| eof) {
                anyhow::ensure!(status.success(), "child failed: {status}");
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            anyhow::ensure!(!remaining.is_zero(), "timed out waiting for child exit");
            let interval = remaining.min(Duration::from_millis(10));
            if eof {
                std::thread::sleep(interval);
                continue;
            }
            match self.output.recv_timeout(interval) {
                Ok(Output::Bytes(bytes)) => self.process(&bytes)?,
                Ok(Output::Eof) | Err(RecvTimeoutError::Disconnected) => eof = true,
                Ok(Output::Error(error)) => return Err(error).context("read final PTY output"),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.input.1.notify_all();
        let _ = self.hangup(true);
        let _ = self.child.wait();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emulator(rows: u16, columns: u16) -> Emulator {
        Emulator::new(Size::new(rows, columns).unwrap())
    }

    #[test]
    fn history_joins_soft_wraps_preserves_unicode_and_redacts_hidden_cells() {
        let mut term = emulator(6, 8);
        term.feed("abcdefg界e\u{301} tail\r\nnext\x1b[8mhide\x1b[0m".as_bytes());
        let history = term.history().unwrap();
        assert_eq!(history.text.trim_end(), "abcdefg界e\u{301} tail\nnext");
        assert!(!history.text.contains("hide"));
    }

    #[test]
    fn rejects_invalid_sizes() {
        assert!(Size::new(0, 80).is_err());
        assert!(Size::new(24, 0).is_err());
        assert!(Size::new(24, 1).is_err());
        assert!(Size::new(1, 2).is_ok());
    }

    #[test]
    fn styled_cells_keep_color_and_attributes() {
        let mut emulator = emulator(3, 20);
        emulator.feed(b"\x1b[1;31;44mR\x1b[0m\x1b[3;4mI\x1b[0m");
        let frame = emulator.frame();
        let red = frame.cell(0, 0);
        assert_eq!(red.c, 'R');
        assert!(red.flags.contains(Flags::BOLD), "bold flag missing");
        assert_eq!(red.fg, Color::Named(NamedColor::Red));
        assert_eq!(red.bg, Color::Named(NamedColor::Blue));
        let italic = frame.cell(0, 1);
        assert_eq!(italic.c, 'I');
        assert!(italic.flags.contains(Flags::ITALIC), "italic flag missing");
        assert!(
            italic.flags.contains(Flags::UNDERLINE),
            "underline flag missing"
        );
    }

    #[test]
    fn terminal_modes_and_cursor_visibility_are_exposed() {
        let mut emulator = emulator(4, 20);
        emulator.feed(b"\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[?1000h\x1b[?1006h");
        let mode = emulator.mode();
        assert!(mode.contains(TermMode::ALT_SCREEN));
        assert!(mode.contains(TermMode::BRACKETED_PASTE));
        assert!(mode.contains(TermMode::APP_CURSOR));
        assert!(mode.contains(TermMode::MOUSE_REPORT_CLICK));
        assert!(mode.contains(TermMode::SGR_MOUSE));
        assert!(emulator.frame().cursor.is_some());
        emulator.feed(b"\x1b[?25l");
        assert!(emulator.frame().cursor.is_none());
        emulator.feed(b"\x1b[?25h");
        assert!(emulator.frame().cursor.is_some());
    }

    #[test]
    fn soft_wraps_are_recorded_in_the_grid() {
        let mut emulator = emulator(4, 10);
        emulator.feed(b"ABCDEFGHIJKLMNOP");
        let frame = emulator.frame();
        assert_eq!(frame.cell(0, 9).c, 'J');
        assert!(
            frame.cell(0, 9).flags.contains(Flags::WRAPLINE),
            "wrapped row is not marked"
        );
        let second: String = (0..6).map(|column| frame.cell(1, column).c).collect();
        assert_eq!(second, "KLMNOP");
    }

    #[test]
    fn unicode_wide_and_combining_cells_survive() {
        let mut emulator = emulator(4, 6);
        emulator.feed("界e\u{301}".as_bytes());
        let frame = emulator.frame();
        let wide = frame.cell(0, 0);
        assert_eq!(wide.c, '界');
        assert!(wide.flags.contains(Flags::WIDE_CHAR));
        assert!(frame.cell(0, 1).flags.contains(Flags::WIDE_CHAR_SPACER));
        let combined = frame.cell(0, 2);
        assert_eq!(combined.c, 'e');
        assert_eq!(combined.zero_width, vec!['\u{301}']);
        assert!(frame.text().contains("界e\u{301}"));

        let clipped_left = frame.copy_region(0, 1, 1, 1);
        assert_eq!(clipped_left.cell(0, 0).c, ' ');
        assert!(
            !clipped_left
                .cell(0, 0)
                .flags
                .contains(Flags::WIDE_CHAR_SPACER)
        );
        let clipped_right = frame.copy_region(0, 0, 1, 1);
        assert_eq!(clipped_right.cell(0, 0).c, ' ');
        let whole = frame.copy_region(0, 0, 1, 2);
        assert_eq!(whole.cell(0, 0).c, '界');
        assert!(whole.cell(0, 1).flags.contains(Flags::WIDE_CHAR_SPACER));

        let mut narrow_tile = Frame::blank(1, 1);
        narrow_tile.blit(0, 0, &whole);
        assert_eq!(narrow_tile.cell(0, 0).c, ' ');
        assert!(!narrow_tile.cell(0, 0).flags.contains(Flags::WIDE_CHAR));
    }

    #[test]
    fn alternate_screen_exit_restores_primary_content() {
        let mut emulator = emulator(5, 20);
        emulator.feed(b"PRIMARY_LINE");
        assert!(emulator.frame().text().contains("PRIMARY_LINE"));
        emulator.feed(b"\x1b[?1049hALT_LINE");
        let alternate = emulator.frame();
        assert!(alternate.alternate);
        assert!(alternate.text().contains("ALT_LINE"));
        assert!(!alternate.text().contains("PRIMARY_LINE"));
        emulator.feed(b"\x1b[?1049l");
        let restored = emulator.frame();
        assert!(!restored.alternate);
        assert!(restored.text().contains("PRIMARY_LINE"));
        assert!(!restored.text().contains("ALT_LINE"));
    }

    #[test]
    fn two_snapshots_compose_without_sharing_state() {
        let mut left = emulator(3, 10);
        left.feed(b"\x1b[1;32mLEFT\x1b[0m");
        let mut right = emulator(3, 10);
        right.feed(b"\x1b[4;35mRIGHT\x1b[0m");

        let left_frame = left.frame();
        let right_frame = right.frame();
        let mut view = Frame::blank(3, 20);
        view.blit(0, 0, &left_frame.copy_region(0, 0, 3, 10));
        view.blit(0, 10, &right_frame.copy_region(0, 0, 3, 10));
        assert_eq!(view.cell(0, 0).c, 'L');
        assert!(view.cell(0, 0).flags.contains(Flags::BOLD));
        assert_eq!(view.cell(0, 10).c, 'R');
        assert!(view.cell(0, 10).flags.contains(Flags::UNDERLINE));

        left.feed(b"\r\nLEFT_MORE");
        assert!(left.frame().text().contains("LEFT_MORE"));
        assert!(!right.frame().text().contains("LEFT_MORE"));
        assert!(!view.text().contains("LEFT_MORE"));
    }

    #[test]
    fn waiting_for_exit_drains_output_and_keeps_the_final_screen() -> Result<()> {
        let mut runtime = Runtime::spawn(
            "sh",
            &[
                "-c",
                "dd if=/dev/zero bs=4096 count=64 2>/dev/null; printf 'FINAL_OUTPUT'",
            ],
            Size::new(24, 80)?,
        )?;
        runtime.wait_success()?;
        assert!(runtime.screen().contains("FINAL_OUTPUT"));
        Ok(())
    }

    #[test]
    fn wait_deadline_holds_under_continuous_output() {
        let mut runtime =
            Runtime::spawn("sh", &["-c", "yes WEAVE_NOISE"], Size::new(24, 80).unwrap()).unwrap();
        let started = Instant::now();
        let result = runtime.wait_for_within(
            "a condition that never holds",
            Duration::from_millis(150),
            |_| false,
        );
        assert!(result.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "wait ignored its deadline under continuous output: {:?}",
            started.elapsed()
        );
    }
}

#[cfg(test)]
mod input_queue_tests {
    use super::*;
    #[test]
    fn burst_of_small_writes_preserves_every_byte() -> Result<()> {
        let mut runtime = Runtime::spawn(
            "sh",
            &[
                "-c",
                "stty raw -echo; printf READY; dd bs=1 count=512 2>/dev/null | wc -c",
            ],
            Size::new(24, 80)?,
        )?;
        runtime.wait_for("raw reader", |rt| rt.screen().contains("READY"))?;
        for _ in 0..512 {
            runtime.write(b"x")?;
        }
        runtime.wait_success()?;
        assert!(runtime.screen().contains("512"), "{}", runtime.screen());
        Ok(())
    }
    #[test]
    fn blocked_application_cannot_block_the_daemon_writer() -> Result<()> {
        let mut runtime = Runtime::spawn(
            "sh",
            &["-c", "stty raw -echo; printf READY; sleep 30"],
            Size::new(24, 80)?,
        )?;
        runtime.wait_for("blocked child", |rt| rt.screen().contains("READY"))?;
        let now = Instant::now();
        let mut rejected = false;
        for _ in 0..100 {
            if runtime.write(&[b'x'; 65536]).is_err() {
                rejected = true;
                break;
            }
        }
        assert!(rejected && now.elapsed() < Duration::from_secs(1));
        Ok(())
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    #[test]
    fn resizing_crops_image_rows_without_text_reflow_and_restores_hidden_columns() -> Result<()> {
        let mut runtime = Runtime::spawn("sh", &["-c", "sleep 10"], Size::new(6, 12)?)?;
        runtime.process(b"\x1b[2J\x1b[H\x1b_Ga=T,i=7,f=24,s=1,v=1,c=10,r=2,C=1,q=2;/wAA\x1b\\")?;
        runtime.resize(Size::new(6, 4)?)?;
        let frame = runtime.frame();
        assert_eq!(frame.image_cells.len(), 8);
        assert!(
            frame
                .image_cells
                .iter()
                .all(|&(row, col, _, sx, sy)| row == usize::from(sy) && col == usize::from(sx))
        );
        runtime.resize(Size::new(6, 12)?)?;
        assert_eq!(runtime.frame().image_cells.len(), 20);
        runtime.resize(Size::new(6, 4)?)?;
        runtime.process(b"\x1b[2J")?;
        runtime.resize(Size::new(6, 12)?)?;
        assert!(runtime.frame().image_cells.is_empty());
        Ok(())
    }
    #[test]
    fn images_follow_grid_scroll_erase_and_alternate_screen() -> Result<()> {
        let mut runtime = Runtime::spawn("sh", &["-c", "sleep 10"], Size::new(6, 12)?)?;
        runtime.process(b"\x1b[2J\x1b[Ha=T")?;
        runtime.process(b"\x1b[H\x1b_Ga=T,i=7,f=24,s=1,v=1,c=4,r=2,C=1,q=2;/wAA\x1b\\")?;
        let frame = runtime.frame();
        assert_eq!(frame.image_cells.len(), 8);
        assert_eq!(frame.cell(0, 0).c, '▀');
        runtime.process(b"\x1b[6;1H\n")?;
        let frame = runtime.frame();
        assert_eq!(frame.image_cells.len(), 4);
        assert!(
            frame
                .image_cells
                .iter()
                .all(|&(row, _, _, _, sy)| row == 0 && sy == 1)
        );
        runtime.scroll(1);
        assert_eq!(runtime.frame().image_cells.len(), 8);
        runtime.live();
        runtime.process(b"\x1b[?1049h")?;
        assert!(runtime.frame().image_cells.is_empty());
        runtime.process(b"\x1b[?1049l")?;
        assert_eq!(runtime.frame().image_cells.len(), 4);
        runtime.process(b"\x1b[2J")?;
        assert!(runtime.frame().image_cells.is_empty());
        runtime.process(b"\x1b[H\x1b_Ga=p,i=7,C=1,q=2\x1b\\")?;
        assert_eq!(runtime.frame().image_cells.len(), 8);
        runtime.process(b"\x1b_Ga=d,d=A,q=2\x1b\\")?;
        assert!(runtime.frame().image_cells.is_empty());
        Ok(())
    }
}
