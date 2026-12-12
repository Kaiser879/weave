# M1 layout prototype

The original fixture remains available alongside the live multiplexer. See
[the current README](../README.md) for persistent sessions and real applications.

## Run it

```sh
cargo run -- prototype
```

This is a fake-grid layout prototype. It does not run shells or editors.
The `FIXTURE` label distinguishes its content from the real PTY backend probe.
Direct keys are management commands in this prototype. The final application's
typing, paste, literal-prefix, and nested SSH contracts are later work.

Press `?` for help. Press `q` or Ctrl+C to exit.

## Walk through the layout

The fixture starts with `dev` and `ops` side by side. Both have two columns.
The editor is selected in `dev`, and the log viewer is selected in `ops`.

1. Press `L`, `p`, then `H`. The log viewer fills `ops`; `dev` stays tiled.
2. Press `z` to zoom the editor. Press `r` to restore the mixed view.
3. Press `Z` to zoom `dev` and show its internal columns. Press `r` to restore.
4. Press `n` to insert a new shell fixture after the focused column.
5. Press `,` to consume the right neighbor into the current stack.
6. Press `j` and `k` to select within the stack. Press `+` or `-` to change its height weight.
7. Press `.` to expel the focused window into a new column.
8. Press `s` to cycle one-half, full, and one-third widths. Press `m` twice to maximize and restore.
9. Press `c` to center the current column. Press `h` and `l` to navigate.
10. Press `[` and `]` to reorder columns. Press `{` and `}` to reorder a stack.
11. Press `w` to open the workspace picker. Use arrows or `j`/`k`, then Enter.
12. Press `b` twice to hide both workspace tiles. Press `a` to reveal them.

Hold navigation, reverse it during motion, close a moving window with `x`,
or resize the terminal during zoom. Mutations commit before animation.
Removed windows do not linger as animated copies. Resize snaps immediately.

The picker is a bounded selector for the two fixture workspaces. Search,
arbitrary workspace creation, and the command palette are not M1 features.

## Appearance and motion options

```sh
cargo run -- prototype --theme light
cargo run -- prototype --reduced-motion --ascii
cargo run -- prototype --fps 30 --motion-ms 180
cargo run -- prototype --always-center
```

Press `T` to change theme, `R` to toggle reduced motion, and `f` to switch
between framed and minimal chrome. Frame rate is a cap, not an achieved
performance claim. Identical composed frames are skipped. Settled layouts
do not write idle frames.

Widths use parent-viewport fractions or a fixed cell count. A column's
specification does not change on spawn, scrolling, or reorder.
Stacks allocate minimum heights before weighted extras and assign rounding
leftovers in display order. A short viewport scrolls positive logical rectangles.
Below 20 columns or 8 rows, frames are suppressed. At two rows or fewer,
the workspace bar is suppressed too.

The minimal profile matches the plan's single-row status and one-cell separators.
The framed profile subtracts one cell on each tile edge. In a 100×25 terminal
with two workspace tiles, each workspace is 49 cells wide, each half-width
column is 24 cells wide, and its framed content is 22×22.

## Deterministic snapshots

```sh
cargo run -- prototype --snapshot 100x25 --minimal --geometry
cargo run -- prototype --snapshot 80x24 --ascii
cargo run -- prototype --snapshot 160x48 --script next,present,previous,zoom,restore
cargo run -- prototype --snapshot 100x25 --geometry --script workspace-full,right,spawn,consume,expel,resize-80x24
```

`--geometry` emits TSV with stable window, workspace, and column identities,
allocated tile rectangles, content sizes, ancestor clips, and both horizontal
scroll offsets. Tile positions are final screen coordinates before clipping.
It does not report that a PTY was resized. M1 has no runtime connection.
Snapshot output is plain text and does not encode theme colors.

## Repeat the terminal captures

Install the optional capture dependencies in an isolated environment.
The driver also needs Fontconfig and a monospace font.

```sh
python3 -m venv /tmp/opencode/weave-capture
/tmp/opencode/weave-capture/bin/pip install -r scripts/capture-requirements.txt
cargo build --locked
/tmp/opencode/weave-capture/bin/python scripts/capture_prototype.py
```

The driver starts the actual executable under a controlling PTY. It checks
settled cells against snapshot output, idle output, normal exit, Ctrl+C,
and terminal-mode restoration. It saves terminal-derived PNGs, plain screens,
geometry TSVs, and asciicast recordings under `docs/m1-captures/`.
The images rasterize the PTY emulator's captured cells with a monospace font.
They are not desktop-window screenshots.

Run the complete local M0/M1 gate with the same Python environment:

```sh
/tmp/opencode/weave-capture/bin/python scripts/verify_m1.py
```

The retained gate output is in `docs/m1-verification.txt`.

## Boundaries

The prototype does not have a daemon, socket protocol, real application input,
runtime resize dispatch, copy mode, configuration file, mouse control, or SSH
frame queue. Those belong to M2 and later gates. M1 geometry and motion can be
exercised without changing backend ownership.
