use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use anyhow::{Result, ensure};

use crate::runtime::{Frame, Runtime, Size};

pub fn run(editor: bool) -> Result<()> {
    let initial = Size::new(24, 80)?;
    let mut shell = Runtime::spawn("sh", &["-i"], initial)?;
    let pid = shell.pid()?;
    shell.write(b"printf '\\033[2J\\033[H'; token=weave_kept; printf 'BOOT:%s\\n' \"$$\"\n")?;
    shell.wait_for("shell PID", |rt| {
        rt.screen().contains(&format!("BOOT:{pid}"))
    })?;
    println!("PASS shell started on a controlling PTY");

    shell.resize(Size::new(31, 97)?)?;
    shell.write(b"printf 'SIZE:'; stty size\n")?;
    shell.wait_for("resized dimensions", |rt| {
        rt.screen().contains("SIZE:31 97")
    })?;
    println!("PASS child observes committed PTY resize");

    // A second runtime cannot replace or overwrite the first emulator.
    let mut other = Runtime::spawn(
        "sh",
        &["-c", "printf '\\033[2J\\033[HSECOND_SCREEN'; read answer"],
        initial,
    )?;
    other.wait_for("second screen", |rt| rt.screen().contains("SECOND_SCREEN"))?;
    let second = other.screen();
    shell.write(b"printf 'HIDDEN:%s:%s\\n' \"$$\" \"$token\"\n")?;
    shell.wait_for("output while not presented", |rt| {
        rt.screen().contains(&format!("HIDDEN:{pid}:weave_kept"))
    })?;
    ensure!(
        other.screen() == second,
        "one runtime changed another screen"
    );
    println!("PASS independent screens and hidden-shell identity");

    // Raw mode lets the shell read the emulator's cursor-position response.
    shell.write(b"saved=$(stty -g); stty raw -echo min 1 time 0; printf '\\033[6n'; reply=; while :; do byte=$(dd bs=1 count=1 2>/dev/null); reply=$reply$byte; [ \"$byte\" = R ] && break; done; stty \"$saved\"; case \"$reply\" in \"$(printf '\\033')[\"*R) printf '\\nQUERY_%s\\n' OK;; esac\n")?;
    shell.wait_for("cursor query reply", |rt| {
        rt.replies > 0 && rt.screen().contains("QUERY_OK")
    })?;
    println!("PASS terminal query response returns to the child");

    shell.write(b"printf '\\033]52;c;d2VhdmU=\\007'; printf 'CLIPBOARD_DONE\\n'\n")?;
    shell.wait_for("clipboard policy", |rt| {
        rt.denied_clipboard > 0 && rt.screen().contains("CLIPBOARD_DONE")
    })?;
    println!("PASS application clipboard request denied");

    let denied_store = shell.denied_clipboard;
    shell.write(b"printf '\\033]52;c;?\\007'; printf 'CLIPBOARD_LOAD_DONE\\n'\n")?;
    shell.wait_for("clipboard load policy", |rt| {
        rt.denied_clipboard > denied_store && rt.screen().contains("CLIPBOARD_LOAD_DONE")
    })?;
    println!("PASS application clipboard load denied");

    fidelity_probe()?;
    alternate_screen_probe()?;
    composition_probe()?;

    if editor {
        editor_probe(initial)?;
    }
    other.write(b"done\n")?;
    other.wait_success()?;
    shell.write(b"exit\n")?;
    shell.wait_success()?;
    println!("PASS owned children exit and are reaped");
    Ok(())
}

/// Styled cells, modes, soft wrapping, and Unicode values read from a real PTY.
fn fidelity_probe() -> Result<()> {
    let size = Size::new(6, 12)?;
    let mut runtime = Runtime::spawn(
        "sh",
        &[
            "-c",
            "printf '\\033[1;31;44mSTYLED\\033[0m\\n'; \
             printf '\\347\\225\\214e\\314\\201\\n'; \
             printf 'ABCDEFGHIJKLMNOP\\n'; \
             printf '\\033[?2004h\\033[?1h\\033[?1000hMODES_ON\\n'",
        ],
        size,
    )?;
    runtime.wait_for("styled fidelity output", |rt| {
        rt.screen().contains("MODES_ON")
    })?;
    runtime.wait_success()?;

    let frame = runtime.frame();
    let (row, column) = frame.position('S').expect("styled cell missing");
    let styled = frame.cell(row, column);
    ensure!(styled.c == 'S', "styled cell moved");
    ensure!(styled.flags.contains(Flags::BOLD), "bold cell flag missing");
    ensure!(
        styled.fg
            == alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Red
            ),
        "styled foreground was not red"
    );
    ensure!(
        styled.bg
            == alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Blue
            ),
        "styled background was not blue"
    );

    ensure!(
        frame.cell(1, 0).flags.contains(Flags::WIDE_CHAR),
        "wide character cell missing"
    );
    ensure!(
        frame.cell(1, 1).flags.contains(Flags::WIDE_CHAR_SPACER),
        "wide character spacer missing"
    );
    ensure!(frame.cell(1, 2).c == 'e', "combining base cell missing");
    ensure!(
        frame.cell(1, 2).zero_width == vec!['\u{301}'],
        "combining mark missing"
    );

    ensure!(
        frame.cell(2, 11).flags.contains(Flags::WRAPLINE),
        "soft wrap marker missing"
    );
    let continuation: String = (0..4).map(|column| frame.cell(3, column).c).collect();
    ensure!(continuation == "MNOP", "soft wrap continuation wrong");

    let mode = runtime.mode();
    for (expected, name) in [
        (TermMode::BRACKETED_PASTE, "bracketed paste"),
        (TermMode::APP_CURSOR, "application cursor"),
        (TermMode::MOUSE_REPORT_CLICK, "mouse reporting"),
    ] {
        ensure!(mode.contains(expected), "{name} mode missing");
    }
    println!("PASS native styled cells, modes, soft wrapping, and Unicode widths");
    Ok(())
}

/// Enter the alternate screen, block, leave it, and require the primary screen.
fn alternate_screen_probe() -> Result<()> {
    let mut runtime = Runtime::spawn(
        "sh",
        &[
            "-c",
            "printf 'PRIMARY_STATUS\\n'; \
             printf '\\033[?1049hALT_STATUS\\n'; \
             read answer; \
             printf '\\033[?1049lRESTORED_STATUS\\n'",
        ],
        Size::new(8, 40)?,
    )?;
    runtime.wait_for("alternate screen", Runtime::alternate_screen)?;
    ensure!(
        runtime.screen().contains("ALT_STATUS"),
        "alternate screen content missing"
    );
    runtime.write(b"\n")?;
    runtime.wait_for("primary screen restoration", |rt| {
        !rt.alternate_screen()
            && rt.screen().contains("PRIMARY_STATUS")
            && rt.screen().contains("RESTORED_STATUS")
    })?;
    ensure!(
        !runtime.screen().contains("ALT_STATUS"),
        "alternate screen content leaked into the primary screen"
    );
    runtime.wait_success()?;
    println!("PASS native alternate screen restores the primary screen");
    Ok(())
}

/// Compose two live PTY screens into one tiled view without a shared emulator.
fn composition_probe() -> Result<()> {
    let size = Size::new(8, 24)?;
    let mut left = Runtime::spawn(
        "sh",
        &[
            "-c",
            "printf '\\033[1;31mLEFT_TILE\\033[0m'; read answer; printf 'LEFT_CHANGED'",
        ],
        size,
    )?;
    let mut right = Runtime::spawn(
        "sh",
        &["-c", "printf '\\033[4;34mRIGHT_TILE\\033[0m'; read answer"],
        size,
    )?;
    left.wait_for("left tile", |rt| rt.screen().contains("LEFT_TILE"))?;
    right.wait_for("right tile", |rt| rt.screen().contains("RIGHT_TILE"))?;

    let left_frame = left.frame();
    let right_frame = right.frame();
    ensure!(
        left_frame.text() != right_frame.text(),
        "runtimes shared one screen"
    );
    let rows = left_frame.rows;
    let columns = left_frame.columns;
    let mut view = Frame::blank(rows, columns * 2);
    view.blit(0, 0, &left_frame.copy_region(0, 0, rows, columns));
    view.blit(0, columns, &right_frame.copy_region(0, 0, rows, columns));
    let (left_row, left_column) = view.position('L').expect("left tile missing");
    ensure!(left_row == 0 && left_column == 0, "left tile misplaced");
    ensure!(
        view.cell(left_row, left_column).flags.contains(Flags::BOLD),
        "left tile style was lost during composition"
    );
    let (right_row, right_column) = view.position('R').expect("right tile missing");
    ensure!(
        right_row == 0 && right_column == columns,
        "right tile misplaced"
    );
    ensure!(
        view.cell(right_row, right_column)
            .flags
            .contains(Flags::UNDERLINE),
        "right tile style was lost during composition"
    );

    left.write(b"\n")?;
    left.wait_for("left tile change", |rt| {
        rt.screen().contains("LEFT_CHANGED")
    })?;
    ensure!(
        right.frame().text() == right_frame.text(),
        "left output changed the right screen"
    );
    ensure!(
        !view.text().contains("LEFT_CHANGED"),
        "a composed snapshot changed after it was built"
    );
    let mut revealed = Frame::blank(rows, columns * 2);
    revealed.blit(0, 0, &left.frame().copy_region(0, 0, rows, columns));
    revealed.blit(0, columns, &right.frame().copy_region(0, 0, rows, columns));
    ensure!(
        revealed.text().contains("LEFT_CHANGED") && revealed.text().contains("RIGHT_TILE"),
        "recomposed view lost a tile"
    );

    left.wait_success()?;
    right.write(b"\n")?;
    right.wait_success()?;
    println!("PASS native independent screens compose into one view");
    Ok(())
}

fn editor_probe(size: Size) -> Result<()> {
    let mut editor = Runtime::spawn(
        "sh",
        &[
            "-c",
            "printf 'PRIMARY_EDITOR_CONTENT\\n'; exec nvim --clean -n -i NONE",
        ],
        size,
    )?;
    let pid = editor.pid()?;
    editor.wait_for("Neovim alternate screen", Runtime::alternate_screen)?;
    editor.write(b"iWEAVE_EDITOR_BUFFER")?;
    editor.wait_for("editor buffer", |rt| {
        rt.screen().contains("WEAVE_EDITOR_BUFFER")
    })?;

    // Keep the editor hidden while another runtime produces output, then
    // reveal it by composing its retained screen into a tiled view.
    let mut background = Runtime::spawn(
        "sh",
        &["-c", "printf 'BACKGROUND_OUTPUT'; read answer"],
        size,
    )?;
    background.wait_for("background output", |rt| {
        rt.screen().contains("BACKGROUND_OUTPUT")
    })?;
    let hidden = editor.frame();
    ensure!(
        hidden.alternate,
        "editor left the alternate screen while hidden"
    );
    ensure!(
        hidden.text().contains("WEAVE_EDITOR_BUFFER"),
        "hidden editor lost its buffer"
    );
    let background_frame = background.frame();
    let mut view = Frame::blank(hidden.rows, hidden.columns + background_frame.columns);
    view.blit(0, 0, &hidden.copy_region(0, 0, hidden.rows, hidden.columns));
    view.blit(
        0,
        hidden.columns,
        &background_frame.copy_region(0, 0, background_frame.rows, background_frame.columns),
    );
    ensure!(
        view.text().contains("WEAVE_EDITOR_BUFFER") && view.text().contains("BACKGROUND_OUTPUT"),
        "composed view lost the hidden editor or the background tile"
    );
    println!("PASS Neovim survives hide and reveal with its buffer intact");

    editor.resize(Size::new(30, 100)?)?;
    editor.write(b"\x1c\x0e:call append(1, 'WEAVE_RESIZED_' . &lines . '_' . &columns)\r")?;
    editor.wait_for("editor redraw after resize", |rt| {
        let screen = rt.screen();
        screen.contains("WEAVE_RESIZED_30_100") && screen.contains("WEAVE_EDITOR_BUFFER")
    })?;
    ensure!(editor.pid()? == pid, "editor PID changed");
    editor.write(b":qa!\r")?;
    editor.wait_success()?;
    ensure!(
        !editor.alternate_screen(),
        "Neovim exit did not restore the primary screen"
    );
    ensure!(
        editor.screen().contains("PRIMARY_EDITOR_CONTENT"),
        "primary editor screen content was not restored"
    );
    println!("PASS Neovim restores the primary screen on exit");

    background.write(b"\n")?;
    background.wait_success()?;
    println!("PASS Neovim alternate screen, buffer, resize, and exit");
    Ok(())
}
