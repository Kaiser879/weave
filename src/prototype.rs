use std::io::{self, IsTerminal};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use crate::layout::{self, Chrome, Layout};
use crate::model::{Action, Model, Width};
use crate::motion::Motion;
use crate::render::{self, Frame, Theme};

const HELP: &str = "\
Weave / layout fixture

h l / arrows    Focus column       H L  Workspace
j k             Focus stack        n    New column
, .             Consume / expel     x    Close window
[ ]             Reorder column     { }  Reorder stack
+ -             Taller / shorter stack window
s m c           Width / maximize / center
p               Tiled / focused presentation
z Z r           Window zoom / workspace zoom / restore
w               Workspace picker   a b  Show all / hide
R T f           Reduced motion / theme / chrome
Ctrl+b          Prefix hints       ?    This help
q / Ctrl+c      Exit fixture       Esc  Dismiss";

#[derive(Clone)]
pub struct Options {
    pub snapshot: Option<(u16, u16)>,
    pub geometry: bool,
    pub chrome: Chrome,
    pub theme: Theme,
    pub ascii: bool,
    pub reduced_motion: bool,
    pub always_center: bool,
    pub script: Vec<String>,
    pub fps: u16,
    pub motion_ms: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            snapshot: None,
            geometry: false,
            chrome: Chrome::Framed,
            theme: Theme::Charcoal,
            ascii: false,
            reduced_motion: false,
            always_center: false,
            script: Vec::new(),
            fps: 60,
            motion_ms: 180,
        }
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let mut options = Options::default();
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--snapshot" => {
                let value = arguments
                    .next()
                    .context("--snapshot requires WIDTHxHEIGHT")?;
                options.snapshot = Some(parse_size(value)?);
            }
            "--geometry" => options.geometry = true,
            "--minimal" => options.chrome = Chrome::Minimal,
            "--ascii" => options.ascii = true,
            "--reduced-motion" => options.reduced_motion = true,
            "--always-center" => options.always_center = true,
            "--fps" => {
                options.fps = arguments
                    .next()
                    .context("--fps requires a number")?
                    .parse()?;
                ensure!(
                    (1..=60).contains(&options.fps),
                    "--fps must be between 1 and 60"
                );
            }
            "--motion-ms" => {
                options.motion_ms = arguments
                    .next()
                    .context("--motion-ms requires a number")?
                    .parse()?;
                ensure!(
                    options.motion_ms <= 2000,
                    "--motion-ms must be at most 2000"
                );
            }
            "--script" => {
                options.script = arguments
                    .next()
                    .context("--script requires comma-separated actions")?
                    .split(',')
                    .map(str::to_owned)
                    .collect()
            }
            "--theme" => {
                options.theme = match arguments.next().map(String::as_str) {
                    Some("light") => Theme::Light,
                    Some("charcoal") => Theme::Charcoal,
                    _ => bail!("--theme must be charcoal or light"),
                }
            }
            "--help" | "-h" => {
                println!(
                    "Usage: weave prototype [--snapshot WIDTHxHEIGHT] [--geometry]\n\
                    [--minimal] [--ascii] [--theme charcoal|light] [--reduced-motion]\n\
                    [--always-center] [--fps 1..60] [--motion-ms 0..2000]\n\
                    [--script action,action,...]\n\n\
                    Snapshot actions: spawn,left,right,up,down,previous,next,consume,\n\
                    expel,close,width,maximize,center,present,zoom,workspace-zoom,\n\
                    restore,show-all,hide,move-left,move-right,move-up,move-down,\n\
                    full,half,third,fixed-80,workspace-full,workspace-half,taller,shorter,\n\
                    resize-WIDTHxHEIGHT.\n\n{HELP}"
                );
                return Ok(());
            }
            _ => bail!("unknown prototype option {argument}; run weave prototype --help"),
        }
    }
    ensure!(
        !options.geometry || options.snapshot.is_some(),
        "--geometry requires --snapshot"
    );
    if let Some((mut width, mut height)) = options.snapshot {
        let mut model = Model::demo();
        let mut layout = layout::compute(
            &mut model,
            width,
            height,
            options.chrome,
            options.always_center,
        );
        for name in &options.script {
            if let Some(size) = name.strip_prefix("resize-") {
                (width, height) = parse_size(size)?;
            } else {
                let action =
                    named_action(name).with_context(|| format!("unknown script action {name}"))?;
                apply(&mut model, action, (width, height), options.chrome)?;
            }
            layout = layout::compute(
                &mut model,
                width,
                height,
                options.chrome,
                options.always_center,
            );
        }
        if options.geometry {
            print_geometry(&model, &layout);
        } else {
            let frame = render::compose(&model, &layout, &layout.tiles, options.ascii, None, "");
            print!("{}", frame.plain());
        }
        return Ok(());
    }
    ensure!(options.script.is_empty(), "--script requires --snapshot");
    interactive(options)
}

fn parse_size(value: &str) -> Result<(u16, u16)> {
    let (width, height) = value.split_once('x').context("size must be WIDTHxHEIGHT")?;
    let size: (u16, u16) = (width.parse()?, height.parse()?);
    ensure!(
        size.0 > 0 && size.1 > 0 && size.0 <= 1000 && size.1 <= 1000,
        "snapshot size must be between 1x1 and 1000x1000"
    );
    Ok(size)
}

fn apply(model: &mut Model, action: Action, size: (u16, u16), chrome: Chrome) -> Result<()> {
    let chrome = chrome.for_viewport(size.0, size.1);
    let height = size.1;
    let count = model
        .current()
        .and_then(|ws| ws.column_index().map(|i| ws.columns[i].windows.len() + 1))
        .unwrap_or(1) as i32;
    let framed_budget = if chrome == Chrome::Framed {
        count * 2
    } else {
        0
    };
    model.apply(
        action,
        (i32::from(height) - i32::from(height > 2) - framed_budget).max(0),
    )
}

pub fn named_action(name: &str) -> Option<Action> {
    Some(match name {
        "left" => Action::Column(-1),
        "right" => Action::Column(1),
        "up" => Action::Window(-1),
        "down" => Action::Window(1),
        "previous" => Action::Workspace(-1),
        "next" => Action::Workspace(1),
        "spawn" => Action::Spawn,
        "close" => Action::Close,
        "consume" => Action::Consume,
        "expel" => Action::Expel,
        "move-left" => Action::MoveColumn(-1),
        "move-right" => Action::MoveColumn(1),
        "move-up" => Action::MoveWindow(-1),
        "move-down" => Action::MoveWindow(1),
        "width" => Action::CycleWidth,
        "maximize" => Action::Maximize,
        "center" => Action::Center,
        "present" => Action::Present,
        "zoom" => Action::ZoomWindow,
        "workspace-zoom" => Action::ZoomWorkspace,
        "restore" => Action::Restore,
        "show-all" => Action::ShowAll,
        "hide" => Action::HideWorkspace,
        "full" => Action::SetWidth(Width::Fraction(1, 1)),
        "half" => Action::SetWidth(Width::Fraction(1, 2)),
        "third" => Action::SetWidth(Width::Fraction(1, 3)),
        "fixed-80" => Action::SetWidth(Width::Cells(80)),
        "workspace-full" => Action::WorkspaceWidth(Width::Fraction(1, 1)),
        "workspace-half" => Action::WorkspaceWidth(Width::Fraction(1, 2)),
        "taller" => Action::Height(1),
        "shorter" => Action::Height(-1),
        _ => return None,
    })
}

fn key_action(key: KeyCode) -> Option<Action> {
    let name = match key {
        KeyCode::Char('h') | KeyCode::Left => "left",
        KeyCode::Char('l') | KeyCode::Right => "right",
        KeyCode::Char('j') | KeyCode::Down => "down",
        KeyCode::Char('k') | KeyCode::Up => "up",
        KeyCode::Char('H') => "previous",
        KeyCode::Char('L') => "next",
        KeyCode::Char('n') => "spawn",
        KeyCode::Char('x') => "close",
        KeyCode::Char(',') => "consume",
        KeyCode::Char('.') => "expel",
        KeyCode::Char('[') => "move-left",
        KeyCode::Char(']') => "move-right",
        KeyCode::Char('{') => "move-up",
        KeyCode::Char('}') => "move-down",
        KeyCode::Char('s') => "width",
        KeyCode::Char('m') => "maximize",
        KeyCode::Char('c') => "center",
        KeyCode::Char('p') => "present",
        KeyCode::Char('+') => "taller",
        KeyCode::Char('-') => "shorter",
        KeyCode::Char('z') => "zoom",
        KeyCode::Char('Z') => "workspace-zoom",
        KeyCode::Char('r') => "restore",
        KeyCode::Char('a') => "show-all",
        KeyCode::Char('b') => "hide",
        _ => return None,
    };
    named_action(name)
}

fn print_geometry(model: &Model, layout: &Layout) {
    println!(
        "window\tworkspace\tcolumn\tx\ty\twidth\theight\tpty_width\tpty_height\tclip_x\tclip_y\tclip_width\tclip_height\tinner_scroll_x\touter_scroll_x"
    );
    for tile in &layout.tiles {
        let content = layout.chrome.content(tile.rect);
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            tile.window.0,
            model.workspace(tile.workspace).unwrap().name,
            tile.column.0,
            tile.rect.x,
            tile.rect.y,
            tile.rect.width,
            tile.rect.height,
            content.width,
            content.height,
            tile.clip.x,
            tile.clip.y,
            tile.clip.width,
            tile.clip.height,
            model.workspace(tile.workspace).unwrap().offset,
            model.outer_offset
        );
    }
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), cursor::Show, LeaveAlternateScreen);
    }
}

fn interactive(mut options: Options) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "prototype needs a terminal; use --snapshot WIDTHxHEIGHT for noninteractive output"
    );
    terminal::enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut output = io::stdout();
    execute!(output, EnterAlternateScreen, cursor::Hide)?;
    let mut size = terminal::size()?;
    let mut model = Model::demo();
    let mut layout = layout::compute(
        &mut model,
        size.0,
        size.1,
        options.chrome,
        options.always_center,
    );
    let mut motion = Motion::new(options.reduced_motion);
    motion.transition_duration = Duration::from_millis(u64::from(options.motion_ms));
    motion.retarget(&layout, Instant::now(), true);
    let mut last_frame: Option<Frame> = None;
    let mut help = false;
    let mut picker = false;
    let mut picker_index = 0usize;
    let mut prefix = false;
    let mut notice = String::new();
    let mut dirty = true;
    let interval = Duration::from_secs_f64(1.0 / f64::from(options.fps));
    let mut next_frame = Instant::now();
    loop {
        let now = Instant::now();
        let active = motion.active(now);
        if (dirty || active) && now >= next_frame {
            let picker_text = format!(
                "Workspaces / j k Enter Esc\n\n{} dev\n{} ops\n\nFixture windows only. No applications are running.",
                if picker_index == 0 { ">" } else { " " },
                if picker_index == 1 { ">" } else { " " }
            );
            let overlay = if help {
                Some(HELP)
            } else if picker {
                Some(picker_text.as_str())
            } else {
                None
            };
            let status = if prefix {
                "PREFIX  n shell · w workspaces · h/l columns · H/L workspaces · z/Z zoom · d exit"
            } else {
                notice.as_str()
            };
            let frame = render::compose(
                &model,
                &layout,
                &motion.present(now),
                options.ascii,
                overlay,
                status,
            );
            if last_frame.as_ref() != Some(&frame) {
                frame.write(&mut output, options.theme)?;
                last_frame = Some(frame);
            }
            dirty = active;
            next_frame = now + interval;
        }
        if !event::poll(if dirty || active {
            next_frame.saturating_duration_since(Instant::now())
        } else {
            Duration::from_secs(3600)
        })? {
            continue;
        }
        let event = event::read()?;
        let mut action = None;
        let mut snap = false;
        let mut reflow = false;
        match event {
            Event::Resize(width, height) => {
                size = (width, height);
                snap = true;
                reflow = true;
            }
            Event::Key(KeyEvent {
                code,
                modifiers,
                kind,
                ..
            }) if kind != KeyEventKind::Release => {
                dirty = true;
                if modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(code, KeyCode::Char('c') | KeyCode::Char('d'))
                {
                    break;
                }
                if help {
                    if matches!(code, KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')) {
                        help = false;
                    }
                    continue;
                }
                if picker {
                    match code {
                        KeyCode::Char('j') | KeyCode::Down => {
                            picker_index = (picker_index + 1).min(1)
                        }
                        KeyCode::Char('k') | KeyCode::Up => {
                            picker_index = picker_index.saturating_sub(1)
                        }
                        KeyCode::Enter => {
                            let id = model.workspaces[picker_index].id;
                            if !model.shown.contains(&id) {
                                model.shown.push(id);
                            }
                            model.focused = Some(id);
                            model.scope = crate::model::Scope::Overview;
                            picker = false;
                            reflow = true;
                        }
                        KeyCode::Esc => picker = false,
                        _ => {}
                    }
                    if !reflow {
                        continue;
                    }
                } else if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('b') {
                    prefix = !prefix;
                    continue;
                } else {
                    if prefix && code == KeyCode::Char('d') {
                        break;
                    }
                    prefix = false;
                    match code {
                        KeyCode::Char('q') => break,
                        KeyCode::Char('?') => help = true,
                        KeyCode::Char('w') => picker = true,
                        KeyCode::Char('R') => {
                            options.reduced_motion = !options.reduced_motion;
                            motion.reduced = options.reduced_motion;
                            reflow = true;
                            snap = true;
                            notice = if options.reduced_motion {
                                "Reduced motion on"
                            } else {
                                "Reduced motion off"
                            }
                            .into();
                        }
                        KeyCode::Char('T') => {
                            options.theme = if options.theme == Theme::Charcoal {
                                Theme::Light
                            } else {
                                Theme::Charcoal
                            };
                            last_frame = None;
                        }
                        KeyCode::Char('f') => {
                            options.chrome = if options.chrome == Chrome::Framed {
                                Chrome::Minimal
                            } else {
                                Chrome::Framed
                            };
                            reflow = true;
                            snap = true;
                        }
                        KeyCode::Esc => notice.clear(),
                        _ => action = key_action(code),
                    }
                }
            }
            _ => {}
        }
        if let Some(action) = action {
            match apply(&mut model, action, size, options.chrome) {
                Ok(()) => notice.clear(),
                Err(error) => notice = error.to_string(),
            }
            reflow = true;
        }
        if reflow {
            layout = layout::compute(
                &mut model,
                size.0,
                size.1,
                options.chrome,
                options.always_center,
            );
            motion.retarget(&layout, Instant::now(), snap);
            dirty = true;
        }
    }
    Ok(())
}
