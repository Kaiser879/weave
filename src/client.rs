use crate::{
    config::Config,
    ipc,
    model::{Action, Width},
    session::{take_flag, take_option},
    wire::{self, Grid, Paint, Request, Response},
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    execute, queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{self, IsTerminal, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

const HELP: &str = "Weave / persistent scrolling terminals

weave new [--attach] NAME [--cwd PATH]
weave attach [--takeover] NAME
weave list | info | exits | end NAME | shutdown
weave workspace new NAME
weave workspace list | rename OLD NEW | show [NAME...]
weave workspace hide NAME | focus NAME | move NAME left|right
weave workspace present NAME tiled|focused | width NAME auto|1/2
weave workspace delete NAME [--terminate]
weave window spawn [--workspace NAME] [--cwd PATH] -- PROGRAM [ARGS...]
weave window list | focus tID | hide [--window tID] | show tID
weave window move tID WORKSPACE [--follow]
weave window close [--window tID] [--force]
weave column focus left|right | move left|right
weave column consume | expel | center | maximize
weave column width auto|1/3|1/2|1/1|CELLS | width --preset next
weave window focus up|down | move up|down | height +1|-1
weave view zoom|workspace-zoom|restore|present|show-all
weave scroll LINES | live
weave image PATH.png [--columns N] [--rows N]
weave config check | config default
weave snapshot NAME [--size WIDTHxHEIGHT] [--json]

Management accepts --session NAME; shells inherit session and window identity.
Names are letters/digits/dash/underscore. IDs: sN session, wN workspace, tN window.

Ctrl+b prefix (configurable):
 n new shell   h/l columns   j/k stack   H/L workspaces
 , consume     . expel      [/] reorder columns   {/} reorder stack
 s width       m maximize  c center     +/- stack height
 z window zoom Z workspace zoom        r restore
 P presentation   x close  a show all   b hide workspace
 w picker      p palette   : command    ? help
 u copy/scroll (PgUp/PgDn, Esc live)     d detach
 R reduced motion  T theme  f chrome  B sidebar
 Double prefix sends one literal prefix. Ctrl+C goes to the application.
 Paste goes to its original window. Esc dismisses overlays.

Run `weave prototype` for the original fixture. See README.md for installation,
SSH/service setup, limits, compatibility and uncatchable client termination.";

pub fn cli(args: &[String]) -> Result<()> {
    if args.first().is_some_and(|a| a == "image") {
        return crate::graphics::show(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "daemon") {
        ensure!(args.len() == 1, "daemon takes no arguments");
        return crate::server::run();
    }
    if args == ["help"] {
        println!("{HELP}");
        return Ok(());
    }
    if args == ["config", "check"] {
        Config::load()?;
        println!("configuration valid");
        return Ok(());
    }
    if args == ["config", "default"] {
        print!("{}", toml::to_string_pretty(&Config::default())?);
        return Ok(());
    }
    let mut args = args.to_vec();
    let explicit_session = take_option(&mut args, "--session")?;
    let session = explicit_session
        .clone()
        .or_else(|| std::env::var("WEAVE_SESSION").ok());
    let origin = if explicit_session.is_none() {
        std::env::var("WEAVE_WINDOW")
            .ok()
            .and_then(|s| s.parse().ok())
    } else {
        None
    };
    if args.first().is_some_and(|s| s == "window")
        && args.get(1).is_some_and(|s| s == "spawn")
        && !args
            .iter()
            .take_while(|s| s.as_str() != "--")
            .any(|s| s == "--cwd")
    {
        args.splice(
            2..2,
            [
                "--cwd".into(),
                std::env::current_dir()?.to_string_lossy().into_owned(),
            ],
        );
    }
    let first = args
        .first()
        .map(String::as_str)
        .context("missing command")?;
    match first {
        "new" => {
            let attach = take_flag(&mut args, "--attach");
            ensure!(args.len() >= 2, "new requires NAME");
            if !args.iter().any(|s| s == "--cwd") {
                args.extend([
                    "--cwd".into(),
                    std::env::current_dir()?.to_string_lossy().into_owned(),
                ]);
            }
            ensure_daemon()?;
            let result = command(session, origin, args.clone())?;
            if attach {
                interactive(&args[1], false)
            } else {
                println!("{}", serde_json::to_string_pretty(&result)?);
                Ok(())
            }
        }
        "attach" => {
            let takeover = take_flag(&mut args, "--takeover");
            ensure!(args.len() == 2, "attach requires NAME");
            interactive(&args[1], takeover)
        }
        "snapshot" => snapshot(&args),
        "list" | "end" | "shutdown" | "info" | "exits" | "workspace" | "window" | "column"
        | "view" | "scroll" | "live" => {
            let value = command(session, origin, args)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        _ => bail!("unknown arguments; run weave help"),
    }
}
fn ensure_daemon() -> Result<()> {
    if ipc::connect().is_ok() {
        return Ok(());
    }
    Config::load()?;
    let path = ipc::socket_path()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.with_extension("log"))?;
    let mut process = Command::new(std::env::current_exe()?);
    process
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    unsafe {
        process.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = process.spawn().context("start daemon")?;
    for _ in 0..100 {
        if ipc::connect().is_ok() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        // A concurrent launcher can hold the lock before its socket is ready.
        // Keep trying the shared endpoint even when our losing launcher exits.
        let _ = child.try_wait()?;
        std::thread::sleep(Duration::from_millis(10));
    }
    bail!(
        "daemon startup failed or timed out; see {}",
        path.with_extension("log").display()
    )
}

fn command(
    session: Option<String>,
    origin: Option<u64>,
    args: Vec<String>,
) -> Result<serde_json::Value> {
    let mut stream = ipc::connect()?;
    ipc::send(
        &mut stream,
        &Request::Command {
            session,
            origin,
            args,
        },
    )?;
    match ipc::receive(&mut stream)? {
        Response::Result { value } => Ok(value),
        Response::Error { message } => bail!("{message}"),
        other => bail!("unexpected response: {other:?}"),
    }
}
fn open_attachment(
    name: &str,
    width: u16,
    height: u16,
    takeover: bool,
) -> Result<(UnixStream, u64, Config)> {
    let mut stream = ipc::connect()?;
    ipc::send(
        &mut stream,
        &Request::Attach {
            session: name.into(),
            width,
            height,
            takeover,
        },
    )?;
    match ipc::receive(&mut stream)? {
        Response::Attached { lease, config } => Ok((stream, lease, config)),
        Response::Error { message } => bail!("{message}"),
        other => bail!("unexpected response: {other:?}"),
    }
}
fn snapshot(args: &[String]) -> Result<()> {
    let mut args = args.to_vec();
    let size = take_option(&mut args, "--size")?.unwrap_or_else(|| "80x24".into());
    let json = take_flag(&mut args, "--json");
    ensure!(args.len() == 2, "snapshot requires NAME");
    let (w, h) = size.split_once('x').context("size must be WIDTHxHEIGHT")?;
    let (mut stream, lease, _) = open_attachment(&args[1], w.parse()?, h.parse()?, false)?;
    let response: Response = ipc::receive(&mut stream)?;
    if let Response::Frame { grid, .. } = response {
        if json {
            println!("{}", serde_json::to_string(&grid)?);
        } else {
            for row in grid.cells.chunks(usize::from(grid.width)) {
                for c in row {
                    if !c.spacer {
                        print!("{}", c.text);
                    }
                }
                println!();
            }
        }
    } else {
        bail!("snapshot failed: {response:?}")
    }
    ipc::send(&mut stream, &Request::Detach { lease })?;
    Ok(())
}
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            ResetColor,
            SetAttribute(Attribute::Reset),
            cursor::Show,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen
        );
    }
}
#[derive(PartialEq)]
enum Overlay {
    None,
    Picker,
    Navigator,
    Palette,
    Help,
    Command,
}
const PALETTE: &[(&str, &str)] = &[
    ("New shell", "spawn"),
    ("Close window", "close"),
    ("Next column", "right"),
    ("Previous column", "left"),
    ("Consume window", "consume"),
    ("Expel window", "expel"),
    ("Cycle width", "width"),
    ("Maximize column", "maximize"),
    ("Center column", "center"),
    ("Toggle presentation", "present"),
    ("Zoom window", "zoom"),
    ("Zoom workspace", "workspace-zoom"),
    ("Restore", "restore"),
    ("Show all workspaces", "show-all"),
];
fn interactive(name: &str, takeover: bool) -> Result<()> {
    if std::env::var("TERM").as_deref() == Ok("dumb") {
        return snapshot(&["snapshot".into(), name.into()]);
    }
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "attach needs a terminal; use snapshot for noninteractive output"
    );
    let size = terminal::size()?;
    let width = size.0.clamp(2, wire::MAX_COLUMNS);
    let height = size.1.clamp(2, wire::MAX_ROWS);
    let (mut stream, lease, config) = open_attachment(name, width, height, takeover)?;
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut reader = stream.try_clone()?;
    let (tx, rx) = mpsc::sync_channel(2);
    std::thread::spawn(move || {
        loop {
            let response: Result<Response> = ipc::receive(&mut reader);
            let end = response.is_err();
            if tx.send(response).is_err() || end {
                break;
            }
        }
    });
    let stop = Arc::new(AtomicBool::new(false));
    let mut registrations = vec![];
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        registrations.push(signal_hook::flag::register(signal, stop.clone())?);
    }
    terminal::enable_raw_mode()?;
    let _guard = Guard;
    let mut image_output = crate::image_output::ImageOutput::new();
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        cursor::Hide,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let mut grid = None;
    let mut overlay = Overlay::None;
    let mut query = String::new();
    let mut selected = 0usize;
    let mut prefix = false;
    let mut notice = String::new();
    let mut redraw = true;
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            while let Ok(response) = rx.try_recv() {
                match response? {
                    Response::Frame { grid: new, .. } => {
                        wire::dimensions(new.width, new.height)?;
                        ensure!(
                            new.cells.len() == usize::from(new.width) * usize::from(new.height),
                            "invalid frame cell count"
                        );
                        ensure!(
                            new.cursor
                                .is_none_or(|(x, y)| x < new.width && y < new.height),
                            "invalid frame cursor"
                        );
                        let target = entries(&overlay, &query, grid.as_ref())
                            .get(selected)
                            .map(|(_, id)| id.clone());
                        grid = Some(new);
                        if matches!(overlay, Overlay::Picker | Overlay::Navigator) {
                            let updated = entries(&overlay, &query, grid.as_ref());
                            selected = target
                                .and_then(|target| updated.iter().position(|(_, id)| *id == target))
                                .unwrap_or(selected.min(updated.len().saturating_sub(1)));
                        }
                        redraw = true;
                    }
                    Response::Error { message } => {
                        notice = message;
                        redraw = true;
                    }
                    Response::Revoked => return Ok(()),
                    Response::Ended => return Ok(()),
                    _ => {}
                }
            }
            if redraw {
                if let Some(grid) = &grid {
                    draw(
                        grid,
                        &overlay,
                        &query,
                        selected,
                        (prefix, &notice, config.ascii),
                        &mut image_output,
                    )?;
                }
                redraw = false;
            }
            // A closed SSH PTY can remain readable at EOF. Detect hangup before
            // entering the event decoder, whose mio backend otherwise spins at EOF.
            let mut terminal_fd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut terminal_fd, 1, 0);
            }
            if terminal_fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Ok(());
            }
            if !event::poll(Duration::from_millis(16))? {
                continue;
            }
            let copy = grid.as_ref().is_some_and(|g| g.scrollback.is_some());
            match event::read()? {
                Event::Resize(w, h) => ipc::send(
                    &mut stream,
                    &Request::Resize {
                        lease,
                        width: w.clamp(2, wire::MAX_COLUMNS),
                        height: h.clamp(2, wire::MAX_ROWS),
                    },
                )?,
                Event::Paste(text) => {
                    if !matches!(overlay, Overlay::None | Overlay::Help) {
                        query.extend(text.chars().map(|c| if c.is_control() { ' ' } else { c }));
                        selected = 0;
                        redraw = true;
                        continue;
                    }
                    if overlay == Overlay::None && !copy {
                        let target = grid.as_ref().and_then(|g| g.focused);
                        if let Some(target) = target {
                            let bracketed = grid.as_ref().is_some_and(|g| g.mode & 2 != 0);
                            let mut bytes = vec![];
                            if bracketed {
                                bytes.extend_from_slice(b"\x1b[200~");
                            }
                            bytes.extend(text.as_bytes());
                            if bracketed {
                                bytes.extend_from_slice(b"\x1b[201~");
                            }
                            for chunk in bytes.chunks(16384) {
                                ipc::send(
                                    &mut stream,
                                    &Request::Paste {
                                        lease,
                                        target,
                                        bytes: chunk.to_vec(),
                                    },
                                )?;
                            }
                        }
                    }
                }
                Event::Mouse(mouse) => {
                    if overlay == Overlay::None && !prefix && !copy {
                        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                            if let Some(nav) = grid.as_ref().and_then(|g| {
                                g.navigation.iter().find(|r| {
                                    mouse.column >= r.x
                                        && mouse.row >= r.y
                                        && mouse.column - r.x < r.width
                                        && mouse.row - r.y < r.height
                                })
                            }) {
                                if let Err(e) = command(Some(name.into()), None, nav.args.clone()) {
                                    notice = e.to_string();
                                }
                                redraw = true;
                                continue;
                            }
                        }
                        let (button, release) = match mouse.kind {
                            MouseEventKind::Down(b) => (mouse_button(b), false),
                            MouseEventKind::Up(b) => (mouse_button(b), true),
                            MouseEventKind::Drag(b) => (mouse_button(b) + 32, false),
                            MouseEventKind::ScrollUp => (64, false),
                            MouseEventKind::ScrollDown => (65, false),
                            MouseEventKind::Moved => (35, false),
                            _ => continue,
                        };
                        if let Some(region) = grid.as_ref().and_then(|g| {
                            g.regions.iter().find(|r| {
                                mouse.column >= r.x
                                    && mouse.row >= r.y
                                    && mouse.column - r.x < r.width
                                    && mouse.row - r.y < r.height
                            })
                        }) {
                            let button = button
                                + 4 * u8::from(mouse.modifiers.contains(KeyModifiers::SHIFT))
                                + 8 * u8::from(mouse.modifiers.contains(KeyModifiers::ALT))
                                + 16 * u8::from(mouse.modifiers.contains(KeyModifiers::CONTROL));
                            ipc::send(
                                &mut stream,
                                &Request::Mouse {
                                    lease,
                                    target: region.window,
                                    x: region.source_x + mouse.column - region.x + 1,
                                    y: region.source_y + mouse.row - region.y + 1,
                                    button,
                                    release,
                                },
                            )?;
                        }
                    }
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    redraw = true;
                    if overlay != Overlay::None {
                        if key.code == KeyCode::Esc {
                            overlay = Overlay::None;
                            query.clear();
                            continue;
                        }
                        if overlay == Overlay::Help {
                            match key.code {
                                KeyCode::Down | KeyCode::PageDown => {
                                    selected = (selected + 1).min(9)
                                }
                                KeyCode::Up | KeyCode::PageUp => {
                                    selected = selected.saturating_sub(1)
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if key.code == KeyCode::Backspace {
                            let boundary =
                                unicode_segmentation::UnicodeSegmentation::grapheme_indices(
                                    query.as_str(),
                                    true,
                                )
                                .next_back()
                                .map(|(i, _)| i);
                            if let Some(index) = boundary {
                                query.truncate(index);
                            }
                            selected = 0;
                            continue;
                        }
                        let entries = entries(&overlay, &query, grid.as_ref());
                        match key.code {
                            KeyCode::Down | KeyCode::Tab => {
                                selected = (selected + 1).min(entries.len().saturating_sub(1));
                            }
                            KeyCode::Up | KeyCode::BackTab => selected = selected.saturating_sub(1),
                            KeyCode::Home => selected = 0,
                            KeyCode::End => selected = entries.len().saturating_sub(1),
                            KeyCode::Enter => {
                                let outcome = if overlay == Overlay::Command {
                                    shell_words::split(&query)
                                        .map_err(anyhow::Error::from)
                                        .and_then(|args| {
                                            command(Some(name.into()), None, args).map(|_| ())
                                        })
                                } else if let Some((_, target)) =
                                    entries.get(selected.min(entries.len().saturating_sub(1)))
                                {
                                    if overlay == Overlay::Navigator {
                                        command(
                                            Some(name.into()),
                                            None,
                                            shell_words::split(target)?,
                                        )
                                        .map(|_| ())
                                    } else if overlay == Overlay::Picker {
                                        command(
                                            Some(name.into()),
                                            None,
                                            vec![
                                                "workspace".into(),
                                                "focus".into(),
                                                target.clone(),
                                            ],
                                        )
                                        .map(|_| ())
                                    } else {
                                        ipc::send(
                                            &mut stream,
                                            &Request::Act {
                                                lease,
                                                action: crate::prototype::named_action(target)
                                                    .unwrap(),
                                            },
                                        )
                                    }
                                } else {
                                    Ok(())
                                };
                                if let Err(error) = outcome {
                                    notice = error.to_string();
                                } else {
                                    notice.clear();
                                }
                                overlay = Overlay::None;
                                query.clear();
                                selected = 0;
                            }
                            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                                query.push(c);
                                selected = 0;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if copy {
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('q') => {
                                ipc::send(&mut stream, &Request::Live { lease })?;
                            }
                            KeyCode::PageUp => {
                                ipc::send(&mut stream, &Request::Scroll { lease, lines: 20 })?
                            }
                            KeyCode::PageDown => {
                                ipc::send(&mut stream, &Request::Scroll { lease, lines: -20 })?
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                ipc::send(&mut stream, &Request::Scroll { lease, lines: 1 })?
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                ipc::send(&mut stream, &Request::Scroll { lease, lines: -1 })?
                            }
                            _ => {}
                        }
                        continue;
                    }
                    let bytes = encode_key(key, grid.as_ref().map_or(0, |g| g.mode));
                    if bytes == [config.prefix] {
                        if prefix {
                            ipc::send(&mut stream, &Request::Input { lease, bytes })?;
                            prefix = false;
                        } else {
                            prefix = true;
                        }
                        continue;
                    }
                    if prefix {
                        prefix = false;
                        notice.clear();
                        if key.code == KeyCode::Tab {
                            overlay = Overlay::Navigator;
                            query.clear();
                            let target = grid
                                .as_ref()
                                .and_then(|g| g.focused)
                                .map(|id| format!("window focus t{}", id.0));
                            selected = target
                                .and_then(|target| {
                                    entries(&overlay, &query, grid.as_ref())
                                        .iter()
                                        .position(|(_, id)| *id == target)
                                })
                                .unwrap_or(0);
                            continue;
                        }
                        if let KeyCode::Char(c) = key.code {
                            match c {
                                'd' => {
                                    ipc::send(&mut stream, &Request::Detach { lease })?;
                                    return Ok(());
                                }
                                'w' => {
                                    overlay = Overlay::Picker;
                                    query.clear();
                                    selected = 0;
                                }
                                'p' => {
                                    overlay = Overlay::Palette;
                                    query.clear();
                                    selected = 0;
                                }
                                '?' => {
                                    overlay = Overlay::Help;
                                    selected = 0;
                                }
                                ':' => {
                                    overlay = Overlay::Command;
                                    query.clear();
                                }
                                'u' => {
                                    ipc::send(&mut stream, &Request::Scroll { lease, lines: 20 })?;
                                }
                                'R' | 'T' | 'f' | 'B' => {
                                    let option = match c {
                                        'R' => "motion",
                                        'T' => "theme",
                                        'B' => "sidebar",
                                        _ => "chrome",
                                    };
                                    if let Err(e) = command(
                                        Some(name.into()),
                                        None,
                                        vec!["appearance".into(), option.into()],
                                    ) {
                                        notice = e.to_string();
                                    }
                                }
                                _ => {
                                    if let Some(action) = prefix_action(c) {
                                        ipc::send(&mut stream, &Request::Act { lease, action })?;
                                    } else {
                                        notice = "Unknown prefix binding; Prefix+? for help".into();
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if !bytes.is_empty() {
                        ipc::send(&mut stream, &Request::Input { lease, bytes })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    })();
    let _ = stream.shutdown(std::net::Shutdown::Both);
    for id in registrations {
        signal_hook::low_level::unregister(id);
    }
    result
}
fn mouse_button(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}
fn prefix_action(c: char) -> Option<Action> {
    Some(match c {
        'n' => Action::Spawn,
        'x' => Action::Close,
        'h' => Action::Column(-1),
        'l' => Action::Column(1),
        'j' => Action::Window(1),
        'k' => Action::Window(-1),
        'H' => Action::Workspace(-1),
        'L' => Action::Workspace(1),
        ',' => Action::Consume,
        '.' => Action::Expel,
        '[' => Action::MoveColumn(-1),
        ']' => Action::MoveColumn(1),
        '{' => Action::MoveWindow(-1),
        '}' => Action::MoveWindow(1),
        's' => Action::CycleWidth,
        'm' => Action::Maximize,
        'c' => Action::Center,
        '+' => Action::Height(1),
        '-' => Action::Height(-1),
        'P' => Action::Present,
        'z' => Action::ZoomWindow,
        'Z' => Action::ZoomWorkspace,
        'r' => Action::Restore,
        'a' => Action::ShowAll,
        'b' => Action::HideWorkspace,
        '1' => Action::SetWidth(Width::Fraction(1, 1)),
        _ => return None,
    })
}
fn key_modifier(modifiers: KeyModifiers) -> u8 {
    1 + u8::from(modifiers.contains(KeyModifiers::SHIFT))
        + 2 * u8::from(modifiers.contains(KeyModifiers::ALT))
        + 4 * u8::from(modifiers.contains(KeyModifiers::CONTROL))
}
fn encode_key(key: KeyEvent, mode: u32) -> Vec<u8> {
    let application = mode & 1 != 0;
    let mut bytes = match key.code {
        KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() {
                vec![(c as u8) - b'a' + 1]
            } else {
                match c {
                    ' ' | '@' => vec![0],
                    '[' => vec![27],
                    '\\' => vec![28],
                    ']' => vec![29],
                    '^' => vec![30],
                    '_' => vec![31],
                    _ => vec![],
                }
            }
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![13],
        KeyCode::Tab => vec![9],
        KeyCode::Backspace => vec![127],
        KeyCode::Esc => vec![27],
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Home
        | KeyCode::End => {
            let final_byte = match key.code {
                KeyCode::Up => 'A',
                KeyCode::Down => 'B',
                KeyCode::Right => 'C',
                KeyCode::Left => 'D',
                KeyCode::Home => 'H',
                _ => 'F',
            };
            let modifier = key_modifier(key.modifiers);
            if modifier > 1 {
                format!("\x1b[1;{modifier}{final_byte}").into_bytes()
            } else {
                format!("\x1b{}{final_byte}", if application { 'O' } else { '[' }).into_bytes()
            }
        }
        KeyCode::Insert
        | KeyCode::Delete
        | KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::F(5..=12) => {
            let number = match key.code {
                KeyCode::Insert => 2,
                KeyCode::Delete => 3,
                KeyCode::PageUp => 5,
                KeyCode::PageDown => 6,
                KeyCode::F(n) => [15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)],
                _ => unreachable!(),
            };
            let modifier = key_modifier(key.modifiers);
            if modifier > 1 {
                format!("\x1b[{number};{modifier}~").into_bytes()
            } else {
                format!("\x1b[{number}~").into_bytes()
            }
        }
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::F(n @ 1..=4) => {
            let letter = char::from(b'P' + n - 1);
            let modifier = key_modifier(key.modifiers);
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}").into_bytes()
            } else {
                format!("\x1bO{letter}").into_bytes()
            }
        }
        _ => vec![],
    };
    if key.modifiers.contains(KeyModifiers::ALT) && matches!(key.code, KeyCode::Char(_)) {
        bytes.insert(0, 27);
    }
    bytes
}
fn entries(overlay: &Overlay, query: &str, grid: Option<&Grid>) -> Vec<(String, String)> {
    let q = query.to_lowercase();
    if *overlay == Overlay::Navigator {
        grid.map(|g| {
            g.navigation
                .iter()
                .filter(|r| r.label.to_lowercase().contains(&q))
                .map(|r| (r.label.replace("> ", "  "), r.args.join(" ")))
                .collect()
        })
        .unwrap_or_default()
    } else if *overlay == Overlay::Picker {
        grid.map(|g| {
            g.workspaces
                .iter()
                .filter(|(_, name, _)| name.to_lowercase().contains(&q))
                .map(|(id, name, count)| (format!("{name} / {count} windows"), format!("w{id}")))
                .collect()
        })
        .unwrap_or_default()
    } else {
        PALETTE
            .iter()
            .filter(|(label, _)| label.to_lowercase().contains(&q))
            .map(|(label, action)| ((*label).into(), (*action).into()))
            .collect()
    }
}
fn color(paint: &Paint) -> Color {
    match paint {
        Paint::Default => Color::Reset,
        Paint::Indexed(c) => Color::AnsiValue(*c),
        Paint::Rgb(r, g, b) => Color::Rgb {
            r: *r,
            g: *g,
            b: *b,
        },
    }
}
fn draw(
    grid: &Grid,
    overlay: &Overlay,
    query: &str,
    selected: usize,
    options: (bool, &str, bool),
    images: &mut crate::image_output::ImageOutput,
) -> Result<()> {
    let (prefix, notice, ascii) = options;
    let mut out = io::BufWriter::new(io::stdout());
    write!(out, "\x1b[?2026h")?;
    images.clear(&mut out)?;
    queue!(
        out,
        cursor::Hide,
        SetAttribute(Attribute::Reset),
        ResetColor
    )?;
    let mut previous = None;
    let default_paint = Paint::Default;
    for y in 0..grid.height {
        queue!(out, cursor::MoveTo(0, y))?;
        for x in 0..grid.width {
            let cell = &grid.cells[usize::from(y) * usize::from(grid.width) + usize::from(x)];
            if cell.spacer {
                continue;
            }
            let attrs = cell.attrs | if *overlay != Overlay::None { 16 } else { 0 };
            let native_image = images.native()
                && *overlay == Overlay::None
                && !prefix
                && notice.is_empty()
                && cell.attrs & 128 != 0
                && grid
                    .image_placements
                    .iter()
                    .any(|p| x >= p.x && y >= p.y && x - p.x < p.columns && y - p.y < p.rows);
            let style = if native_image {
                (&default_paint, &default_paint, 0)
            } else {
                (&cell.fg, &cell.bg, attrs)
            };
            if previous != Some(style) {
                queue!(
                    out,
                    SetAttribute(Attribute::Reset),
                    SetForegroundColor(color(style.0)),
                    SetBackgroundColor(color(style.1))
                )?;
                for (bit, attribute) in [
                    (1, Attribute::Bold),
                    (2, Attribute::Italic),
                    (4, Attribute::Underlined),
                    (8, Attribute::Reverse),
                    (16, Attribute::Dim),
                    (32, Attribute::CrossedOut),
                    (64, Attribute::Hidden),
                ] {
                    if style.2 & bit != 0 {
                        queue!(out, SetAttribute(attribute))?;
                    }
                }
                previous = Some(style);
            }
            queue!(out, Print(if native_image { " " } else { &cell.text }))?;
        }
    }
    if *overlay != Overlay::None && grid.width >= 16 && grid.height >= 6 {
        let help = [
            "n  New terminal          x  Close terminal",
            "h/l  Focus column        j/k  Focus in stack",
            "H/L  Switch workspace    Tab  Navigator",
            ",/.  Stack / unstack     s  Cycle width",
            "m  Maximize column       c  Center column",
            "z/Z  Zoom pane / space   r  Restore",
            "p  Actions               :  Command",
            "u  Scrollback            d  Detach",
            "B  Toggle sidebar        T  Cycle theme",
            "R  Reduced motion        f  Toggle frames",
        ];
        let title = match overlay {
            Overlay::Picker => "Workspaces",
            Overlay::Navigator => "Navigate terminals",
            Overlay::Command => "Command",
            Overlay::Help => "Keyboard shortcuts",
            _ => "Actions",
        };
        let found = entries(overlay, query, Some(grid));
        let cap = usize::from(grid.height.saturating_sub(10)).max(1);
        let mut lines: Vec<(String, bool)> = vec![];
        if *overlay == Overlay::Help {
            lines.extend(
                help.iter()
                    .skip(selected)
                    .take(cap)
                    .map(|s| ((*s).into(), false)),
            );
        } else {
            lines.push((format!("> {query}_"), false));
            if *overlay != Overlay::Command {
                let start = selected.saturating_sub(cap.saturating_sub(2));
                if found.is_empty() {
                    lines.push(("No matches".into(), false));
                }
                for (i, (label, _)) in found
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(cap.saturating_sub(1).max(1))
                {
                    lines.push((
                        format!("{} {label}", if i == selected { ">" } else { " " }),
                        i == selected,
                    ));
                }
            }
        }
        let w = grid.width.saturating_sub(6).min(68);
        let h = (lines.len() as u16 + 5).min(grid.height - 2);
        let x = (grid.width - w) / 2;
        let y = (grid.height - h) / 2;
        let light = matches!(
            grid.cells.first().map(|c| &c.bg),
            Some(Paint::Rgb(239, 242, 247))
        );
        let indexed = matches!(grid.cells.first().map(|c| &c.bg), Some(Paint::Default));
        let bg = if indexed {
            Color::Reset
        } else if light {
            Color::Rgb {
                r: 246,
                g: 248,
                b: 251,
            }
        } else {
            Color::Rgb {
                r: 25,
                g: 31,
                b: 43,
            }
        };
        let fg = if indexed {
            Color::AnsiValue(7)
        } else if light {
            Color::Rgb {
                r: 35,
                g: 43,
                b: 58,
            }
        } else {
            Color::Rgb {
                r: 209,
                g: 218,
                b: 234,
            }
        };
        let accent = if indexed {
            Color::AnsiValue(6)
        } else if light {
            Color::Rgb {
                r: 22,
                g: 100,
                b: 135,
            }
        } else {
            Color::Rgb {
                r: 112,
                g: 211,
                b: 218,
            }
        };
        let highlight = if indexed {
            Color::AnsiValue(4)
        } else if light {
            Color::Rgb {
                r: 210,
                g: 227,
                b: 238,
            }
        } else {
            Color::Rgb {
                r: 33,
                g: 55,
                b: 68,
            }
        };
        let write_line = |out: &mut io::BufWriter<io::Stdout>,
                          row: u16,
                          value: &str,
                          selected: bool|
         -> Result<()> {
            let value = crate::text::fit(value, usize::from(w - 4));
            let value = if ascii {
                crate::text::ascii(&value)
            } else {
                value
            };
            queue!(
                out,
                cursor::MoveTo(x + 2, row),
                SetAttribute(Attribute::Reset),
                SetBackgroundColor(if selected { highlight } else { bg }),
                SetForegroundColor(if selected { accent } else { fg }),
                Print(format!("{value:<width$}", width = usize::from(w - 4)))
            )?;
            Ok(())
        };
        for row in y..y + h {
            queue!(
                out,
                cursor::MoveTo(x, row),
                SetAttribute(Attribute::Reset),
                SetBackgroundColor(bg),
                SetForegroundColor(accent),
                Print(" ".repeat(usize::from(w)))
            )?;
        }
        let (tl, tr, bl, br, horizontal, vertical) = if ascii {
            ("+", "+", "+", "+", "-", "|")
        } else {
            ("╭", "╮", "╰", "╯", "─", "│")
        };
        queue!(
            out,
            cursor::MoveTo(x, y),
            SetForegroundColor(accent),
            Print(format!("{tl}{}{tr}", horizontal.repeat(usize::from(w - 2)))),
            cursor::MoveTo(x, y + h - 1),
            Print(format!("{bl}{}{br}", horizontal.repeat(usize::from(w - 2))))
        )?;
        for row in y + 1..y + h - 1 {
            queue!(
                out,
                cursor::MoveTo(x, row),
                Print(vertical),
                cursor::MoveTo(x + w - 1, row),
                Print(vertical)
            )?;
        }
        write_line(&mut out, y + 1, &format!("{title} / Esc closes"), true)?;
        for (i, (line, active)) in lines.iter().take(usize::from(h - 5)).enumerate() {
            write_line(&mut out, y + 3 + i as u16, line, *active)?;
        }
        let hint = if *overlay == Overlay::Help {
            "Prefix then action. Up/Down scroll. Esc closes."
        } else if *overlay == Overlay::Command {
            "Enter runs command. Esc cancels."
        } else {
            "Up/Down select   Enter open   Esc close"
        };
        write_line(&mut out, y + h - 2, hint, false)?;
    }
    if prefix || !notice.is_empty() {
        let text = if prefix {
            "PREFIX / n shell · w workspaces · p actions · ? help · d detach"
        } else {
            notice
        };
        queue!(
            out,
            cursor::MoveTo(0, grid.height - 1),
            SetAttribute(Attribute::Reset),
            SetForegroundColor(Color::Yellow),
            SetBackgroundColor(Color::Black),
            Print(format!(
                "{:<width$}",
                text.chars()
                    .take(usize::from(grid.width))
                    .collect::<String>(),
                width = usize::from(grid.width)
            ))
        )?;
    }
    images.draw(
        &mut out,
        grid,
        *overlay == Overlay::None && !prefix && notice.is_empty(),
    )?;
    queue!(out, SetAttribute(Attribute::Reset), ResetColor)?;
    if *overlay == Overlay::None && !prefix {
        if let Some((x, y)) = grid.cursor {
            queue!(out, cursor::MoveTo(x, y), cursor::Show)?;
        }
    }
    write!(out, "\x1b[?2026l")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_special_keys_preserve_modifiers() {
        for (key, mods, expected) in [
            (KeyCode::Delete, KeyModifiers::CONTROL, "\x1b[3;5~"),
            (KeyCode::Insert, KeyModifiers::SHIFT, "\x1b[2;2~"),
            (KeyCode::PageUp, KeyModifiers::ALT, "\x1b[5;3~"),
            (
                KeyCode::PageDown,
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                "\x1b[6;6~",
            ),
            (KeyCode::F(1), KeyModifiers::SHIFT, "\x1b[1;2P"),
            (KeyCode::F(4), KeyModifiers::CONTROL, "\x1b[1;5S"),
            (KeyCode::F(5), KeyModifiers::ALT, "\x1b[15;3~"),
            (
                KeyCode::F(12),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                "\x1b[24;7~",
            ),
            (KeyCode::Delete, KeyModifiers::NONE, "\x1b[3~"),
            (KeyCode::F(1), KeyModifiers::NONE, "\x1bOP"),
        ] {
            assert_eq!(encode_key(KeyEvent::new(key, mods), 0), expected.as_bytes());
        }
    }
    #[test]
    fn encodes_application_input() {
        assert_eq!(
            encode_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), 0),
            [3]
        );
        assert_eq!(
            encode_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 1),
            b"\x1bOA"
        );
        assert_eq!(
            encode_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL), 0),
            b"\x1b[1;5A"
        );
    }
}
