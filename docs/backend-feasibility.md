# Backend decision: native PTY plus alacritty_terminal

## Decision

Select the native backend for Weave. M0 is complete.

The native runtime passed every required fixture on a real PTY, including two
independent screens composed into one view and a real Neovim session that kept
its buffer while hidden and restored its primary screen on exit. The tmux
comparison and the Herdr/dvtm/Zellij reuse review did not produce a smaller
candidate that also passed the structured-screen requirement.

There is no multi-backend abstraction. `Runtime` owns one PTY child, one
`alacritty_terminal::Term` emulator, a bounded reader channel, and the process
reaper. `Frame` is the native screen shape consumed by tests and composition.
A second backend would be added only if a later gate proves a concrete reuse
boundary.

Selected components:

- `portable-pty` 0.9.0, MIT, for PTY allocation and child spawning.
- `alacritty_terminal` 0.26.0, Apache-2.0, for terminal emulation.
- `vte` 0.15.0, Apache-2.0/MIT, pulled in by `alacritty_terminal`.
- Rust 1.99.1 on Linux 7.3.8 (`x86_64`).
- Neovim 0.12.7, tmux 3.8, `TERM=xterm-256color`.

The exact dependency versions are pinned in `Cargo.lock`. No dependency source
was modified and no adapter crate was added.

## M0 gate evidence

| Requirement | Native | tmux | Evidence |
|---|---|---|---|
| Shell, PID, resize | Pass | Pass | `docs/native-probe.txt`, `docs/tmux-probe.txt` |
| Styled cells and attributes | Pass, per-cell flags and colors | SGR text only | Native `Frame`; tmux `capture-pane -e` |
| Terminal modes and cursor | Pass | Pass through format fields | Cursor position/visibility, alternate screen, paste, app cursor, mouse |
| Soft wrapping | Pass, `WRAPLINE` preserved | `capture-pane -J` rejoins | Native grid; tmux text capture |
| Wide and combining Unicode | Pass | Text preserved | Native checks wide spacer and combining mark |
| Alternate-screen restoration | Pass, primary content restored | Primary and alternate screens retained separately | Real PTY and Neovim wrapper tests |
| Cursor query | Pass, reply reaches child | Pass | Raw-mode shell fixture |
| Clipboard policy | Pass, OSC 52 copy and load denied by policy | OSC 52 reaches a tmux buffer | Native deny counter; tmux `show-buffer` |
| Real TUI hide and reveal | Pass, Neovim buffer retained and composed | Pass across window switches, flat windows only | `backend-probe --editor`; tmux window test |
| Independent view composition | Pass, two live PTYs copied into one frame | Open, no nested workspace API | `composition_probe`; `docs/m0-tmux-evidence.txt` |
| Child exit and reaping | Pass | tmux owns the server | `wait_success` and probe output |

Saved runs are in [native-probe.txt](native-probe.txt),
[tmux-probe.txt](tmux-probe.txt), [m0-native-evidence.txt](m0-native-evidence.txt),
and [m0-tmux-evidence.txt](m0-tmux-evidence.txt).

## What the native probes prove

`cargo run -- backend-probe --editor` exercises:

- A shell's `$$` matches the PID reported by the PTY library.
- `stty size` observes a committed resize.
- Two runtimes keep separate screens; output in one does not change the other.
- A hidden shell keeps its PID and unexported variable.
- A cursor-position response returns through the PTY to a child in raw mode.
- An OSC 52 clipboard copy request increments the deny policy counter.
- An OSC 52 clipboard load request also increments the deny counter; the
  emulator is configured to surface both requests and the runtime never writes
  or reads the host clipboard.
- Styled cells retain bold, foreground, and background values.
- Bracketed paste, application cursor, and mouse-reporting modes are readable.
- Soft-wrapped rows carry `WRAPLINE`; the continuation row is correct.
- A wide character has a spacer cell and a combining mark stays on its base.
- Alternate-screen entry and exit restore the primary screen and its content.
- Two live runtimes are copied into one tiled frame without a shared emulator.
- Neovim enters the alternate screen, keeps its buffer while another runtime
  produces output, survives a PTY resize, reports `&lines` and `&columns`, exits,
  and restores the primary screen.
- Owned children exit successfully and are reaped.

`cargo test -- --include-ignored` also runs the ignored CLI test that invokes
the Neovim probe.

## Defects found and fixed in M0

- `wait_for` used a fixed deadline but still called `recv_timeout` at zero
  remaining time. A child producing output faster than the loop could keep the
  queue non-empty past the deadline. The loop now fails once the absolute
  deadline expires, and a regression test uses `yes` to hold the queue full.
- Waiting for child exit stopped reading the bounded output queue, which could
  block a child that wrote a large final burst. `wait_success` now drains bytes
  until both child exit and PTY EOF, with a regression test.
- The first Neovim fixture used Escape to leave insert mode and resized too
  early. The fixture now uses Neovim's explicit normal-mode command and requires
  editor-produced text after resize.
- The text snapshot originally emitted the spacer half of a wide glyph as a
  space. Snapshot text now skips `WIDE_CHAR_SPACER` and
  `LEADING_WIDE_CHAR_SPACER` cells, so `界e◌́` reads as the original characters.
  Composition still clears both halves when either edge clips a wide glyph.

## tmux comparison

Run `python3 experiments/tmux_probe.py` with tmux installed. The script uses a
private server socket under `/tmp/opencode`, disables the user's tmux
configuration, and kills that server in a `finally` block. Create
`/tmp/opencode` first on another host.

tmux 3.8 passed text identity, resize, styled text, wide and combining text,
soft-wrap rejoining, separate primary and alternate screens, the child's cursor
query, OSC 52 capture into a tmux buffer, a hidden Neovim buffer across window
switches, and two flat panes captured independently.

It did not provide the required composition boundary:

- `capture-pane -e` returns SGR-decorated text, not per-cell records, so a
  renderer would have to parse terminal escapes back into cells.
- Format fields expose cursor position, visibility, alternate screen,
  application cursor, mouse, and bracketed-paste modes. The experiment checks
  those fields. Capturing them and screen text in a coherent frame still needs
  coordination and ordering tests.
- A tmux window has one split tree. Two workspaces with independent inner
  columns and per-workspace presentation are not directly represented by that
  split tree. An external compositor could reconstruct and place window
  captures, but this experiment does not implement that adapter.

Those are recorded as `OPEN` in [m0-tmux-evidence.txt](m0-tmux-evidence.txt),
not counted as passes.

Self-review corrected an earlier claim that tmux had no mode or cursor API.
The installed tmux 3.8 manual documents `cursor_x`, `cursor_y`, `cursor_flag`,
`alternate_on`, `keypad_cursor_flag`, `mouse_standard_flag`, and
`bracket_paste_flag`. The comparison now exercises them. Native was selected
for direct cell snapshots and less reconstruction glue, not because an external
tmux compositor is impossible.

## Reuse review

Full source, revision, license, and boundary notes are in
[m0-reuse-review.md](m0-reuse-review.md).

- Herdr `fc0f99a5c54e40e60270c4f91c20ebaef03bb924`, Apache-2.0. It is a
  binary crate; its `crates/ghostty-vt` is a `publish = false` FFI binding to a
  patched vendored libghostty-vt. No public component boundary.
- dvtm `7bcf43f8dbd5c4a67ec573a1248114caa75fa3c2`, MIT/X. Its `Vt` API is
  ncurses-coupled and exposes text, not structured cells.
- Zellij `34193e2753feaa30971fa67b1953683d7bf83788`, MIT. It has its own server
  grid and a GUI client, not a reusable emulator crate.

No adapter was compiled because none of these candidates exposed a concrete
boundary smaller than the selected native runtime. The review is recorded as
source evidence, not as a claim that the projects were executed.

## M0 limits and subsequent implementation

This section records the original M0 boundary. The daemon, client, real-process
layout, bounded queues/history and reader/writer shutdown were subsequently
implemented; see [current verification](release-verification.md). At M0 the missing
glue was:

- Daemon, Unix socket protocol, attach/detach leases, and snapshots.
- Client renderer, damage tracking, frame pacing, and synchronized output.
- Outer terminal I/O, prefix handling, paste, mouse translation, and the TUI.
- SSH continuity, service launch, and last-logout behavior.
- Scrollback line and byte budgets; the emulator is not wired to a bounded
  history policy yet.
- Reader-thread join and process-group/descendant shutdown policy. `Drop`
  kills and waits for the direct child, but descendant handling is future work.
- External clipboard integration behind an explicit setting. M0 only denies.
- Terminal color and pixel-size query replies; M0 deliberately has no renderer
  capability profile.
- A verified release `TERM` profile. M0 fixes `xterm-256color` for comparison.

These are M2/M3/M5 work, not reasons to reopen the backend decision.

## Next gate

M1 provides the pure two-level layout and fixture in `docs/m1-prototype.md`.
M2–M6 now connect real PTYs to the persistent daemon and interactive client.
The remaining external release gate is documented in [release verification](release-verification.md).
