<p align="center">
  <img src="assets/readme-banner.gif" alt="weave: a terminal opens three tiled columns - shell, nvim and cargo - then detaches and reattaches with every window still running" width="960">
</p>

# Weave

A Niri-style scrolling terminal multiplexer for Linux and SSH, written in Rust.
The daemon owns live PTYs and terminal screens. Detaching or losing a client keeps
applications running. Columns scroll horizontally, windows stack vertically, and
multiple independently arranged workspaces can share the terminal.
The first terminal fills the view. Opening more terminals shares the available width.
Closing or hiding terminals lets the remaining terminals expand.

See [limits and compatibility](docs/limits.md) for supported terminal behavior.

## Install and start

### Prebuilt Linux releases

Download a versioned installer from [GitHub Releases](https://github.com/Kaiser879/weave/releases).
For example, to install `v0.1.0`:

```sh
curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fL \
  https://github.com/Kaiser879/weave/releases/download/v0.1.0/install.sh -o install-weave.sh
# Inspect the downloaded script before running it.
sh install-weave.sh --version v0.1.0
export PATH="$HOME/.local/bin:$PATH"
weave new --attach main
```

The installer verifies the archive's SHA-256 before installation. Linux x86-64
requires glibc 2.35+; Linux ARM64 requires glibc 2.39+. The host must provide
`xterm-256color` terminfo. Alpine/musl, older glibc, and other architectures need
a source build. `--prefix /absolute/path` selects the installation prefix.
No root access, service activation, shell-profile edits, or daemon termination is
performed. See [release and installation details](docs/releases.md).

Before upgrading, end sessions and run `weave shutdown` with the old executable.
Live applications do not migrate between daemon versions.

### Build from source

Install Rust 1.85 or newer, a C toolchain, and the host's `xterm-256color` terminfo.
On a Linux machine with this repository:

```sh
./scripts/install.sh
export PATH="$HOME/.local/bin:$PATH"
weave new --attach main
```

The installer builds with the lockfile and installs under `~/.local`; `PREFIX`
can choose a different location. It does not enable a service. Runtime dependencies
are the terminal, installed terminfo and programs you choose to launch. Python,
Neovim and OpenSSH are needed only for the corresponding verification scripts.

Type normally. Ctrl+C reaches the foreground application. Ctrl+b enters management
mode; Ctrl+b then d detaches. Reconnect with `weave attach main`. A normal attach
reports busy if another client is active; `weave attach --takeover main` revokes it.
Fish shells opened by Weave load your configuration but skip `fish_greeting`,
which suppresses greeting-based Fastfetch banners. You can still run `fastfetch` manually.

A doubled prefix sends one literal Ctrl+b. `weave help` lists all commands.

## Work through the layout

In a shell managed by Weave, run:

```sh
weave workspace rename main dev
weave workspace new ops
weave window spawn --workspace ops -- sh
weave window spawn --workspace ops -- top
weave workspace show dev ops
weave workspace present ops focused
weave window spawn --workspace dev -- nvim
```

Use applications installed on your host; `sh` can replace `top` or `nvim`.
Spawning into a background workspace selects its new window locally and preserves
the current workspace. `--follow` explicitly follows it. Executables and arguments
after `--` are passed directly, without an implicit shell.

| Prefix binding | Action |
| --- | --- |
| n / x | New login shell / close focused terminal or popup |
| e / E | Open transient popup / close focused popup |
| h l / j k | Focus column / window in stack |
| H L | Previous / next displayed workspace |
| comma / period | Consume right neighbor into stack / expel window |
| [ ] / { } | Reorder columns / stack windows |
| s / m / c | Cycle width / maximize column / center |
| + / - | Adjust window height weight |
| P | Toggle tiled/focused workspace presentation |
| z / Z / r | Zoom window / zoom workspace / restore |
| Tab | Search workspaces and terminals, then Enter to focus |
| w / p / : / ? | Workspace search / action search / command entry / help |
| a / b | Show all / hide focused workspace |
| u | Browse history, then / to search or v to select |
| y | Paste the Weave copy buffer into the focused terminal |
| R / T / f / B | Reduced motion / cycle theme / toggle frames / toggle sidebar |
| d | Detach |

Normal application Escape, arrows, function keys, bracketed paste and mouse reports
are forwarded outside overlays. Copy mode pins the original window and suppresses
application input at the daemon boundary. Closing the browsed terminal returns to live input. Paste captures its original window ID and drops subsequent
chunks if that window exits. Escape dismisses overlays without reaching the app.

### Search and copy

Press **Ctrl+b**, then **u**. Scroll with PgUp/PgDn or j/k. Press **/**, type a
case-sensitive search, and press Enter. Use **n** and **N** to cycle through hits.
Escape cancels a search prompt. Outside the prompt, Escape or q returns to live input.

- Press **y** to copy the highlighted match or selection. With no selection, it copies
  the current logical line. Weave saves the text locally and sends an OSC 52 clipboard
  request to the outer terminal, including over SSH.
- Press **Y** to save only in Weave. Use **Ctrl+b**, then **y** to paste the buffer
  if the terminal blocks clipboard writes. The buffer lasts until the client exits.
- Press **v** for character selection or **V** for whole lines. Extend with arrows
  or h/j/k/l. Home and End move within a displayed row. Use g/G for the first/last row.

Search and selection freeze a text snapshot. Resize reflows it without changing the
selection. If the source closes, Weave saves the selection locally and resumes live
input. Reopen history to see newer output.

Empty workspaces persist. Hide windows with `weave window hide --window tID` and
reveal them with `weave window show tID`. Hidden runtimes continue processing output
at their last size. `weave workspace show` with no names creates an empty view;
management commands and Prefix+w remain available.

With `TERM=dumb`, attach prints a read-only snapshot instead of entering full-screen mode.
Use `weave attach NAME` from a cursor-addressable terminal for interaction.

The sidebar lists workspaces and their terminals. Click a row to focus it.
It appears in framed mode at 96 columns and 12 rows or larger.
Prefix+Tab opens the searchable navigator, including on narrow views.
Use arrows or Tab/Shift+Tab to select a row. Enter focuses it; Escape cancels.
Hidden terminals appear with a `[hidden]` label. Selecting one reveals and focuses it.
Prefix+B toggles it. Narrow views reclaim the sidebar space automatically.
The footer shows shortcuts. Reduced motion skips pane transitions and focus highlights.

## Images

Display a PNG from a shell inside Weave:

```sh
weave image ~/Pictures/example.png --columns 32 --rows 12
weave image --clear
```

Kitty displays native pixels. Other terminals use colored half-block cells.
Images remain owned by the daemon across detach and reattach.
They scroll with the terminal grid and crop to pane boundaries during tiling and zoom.

For another Kitty-protocol client, use inline transfers:

```sh
kitten icat --transfer-mode=stream example.png
```

The client selects native output in Kitty. Set `WEAVE_GRAPHICS=cells` before attaching
for cell rendering, or `WEAVE_GRAPHICS=kitty` to force native output on a compatible terminal.
Inside tmux, Weave uses cells. See [image protocol limits](docs/limits.md#image-protocol).

## Commands and targets

`weave list`, `weave workspace list` and `weave window list` print JSON, including
stable session (`sN`), workspace (`wN`), column (`cN`) and window (`tN`) IDs. Names
accept 1 to 64 ASCII letters, digits, dash and underscore; ID-shaped names are reserved.
A recovered layout keeps its IDs.

```sh
weave window move t2 ops --follow
weave workspace rename ops services
weave workspace present services focused
weave workspace width services 1/2
weave column width --cells 80 --window t2
weave column width 1/3 --column c3
weave column width auto --window t2
weave workspace width services auto
weave window height +1
weave workspace delete services --to dev
weave window close --window t2 --force
weave workspace delete scratch --terminate
weave info
weave exits
weave end main
```

A normal close sends hangup to the managed terminal session, keeps a closing state,
and escalates to kill after two seconds. `--force` kills immediately. Jobs that
intentionally create a different OS session are outside this cleanup boundary.
Natural exit removes the tile and retains a bounded recent-exit record. Deleting a
nonempty workspace requires `--to DESTINATION` or `--terminate`; validation precedes
reparenting. Ending one session preserves other sessions.

Managed shells inherit `WEAVE_SOCKET`, `WEAVE_SESSION` and `WEAVE_WINDOW`. Commands
resolve the invoking window's current workspace, so moves and renames do not leave
stale targets. `weave workspace current` and `weave window current` expose this.
Outside managed shells, pass `--session NAME` when multiple sessions exist.
`--workspace`, `--window`, `--column` and `--cwd` are management options before `--`.

`weave snapshot main --size 100x25` prints the live composed screen. `--json` emits
structured cells, cursor, modes and workspace metadata. Snapshot briefly acquires
the exclusive attachment, so it reports busy while a client is attached.

## Public read, send, wait and events

Scripts can inspect and drive a session without taking the interactive attachment:

```sh
weave read main --json
weave send main t2 'ls -la' --submit
weave wait main --after 42 --timeout 5000
weave events main --after 42
```

`read` returns the composed screen as text, or JSON with session, sequence, revision,
size, text and grid. It works while a client is attached and leaves that lease intact.
`send` requires an explicit `tN` target, writes the text verbatim, and appends a
carriage return only with `--submit`. Sending is rejected while history browsing is
active. `wait` blocks until the next sequenced event after `--after` or returns
`"outcome": "timeout"` after `--timeout` milliseconds (default 30000, maximum 300000).
`events` streams retained and new events as JSON lines; pass the last seen `sequence`
to resume. `cancel` and `unsubscribe` are available on the socket protocol for
long-lived clients. Event kinds include `output` and `exit`; `exit` carries window,
status or error, and process ID when available.

The socket protocol is version 3. Error responses carry a stable `code`
(`bad_request`, `protocol`, `unknown_session`, `unknown_target`, `invalid_state`,
`busy`, `internal`) and a message. Scripts should end sessions and run `weave shutdown`
with the old executable before starting a new daemon.

## Status and attention

Scripts and shells can report a window's status and request attention explicitly:

```sh
weave status --window t2 building
weave status --window t2 --clear
weave attention --window t2 'build finished'
weave attention ack t2
```

Inside a managed shell, omit `--window`; Weave uses `WEAVE_WINDOW` and `WEAVE_SESSION`.
Attention and status are separate from process lifecycle. `weave window list` and
`weave info` report `lifecycle`, `status`, and `attention` per window. The sidebar
marks attention windows with `!` and shows status labels in brackets. Attention stays
until an explicit acknowledgement, the `acknowledge` action, or the window exits.
Silence does not imply completion.

Prefix actions `!` (next attention), `@` (previous attention), and `A` (acknowledge)
are configurable under the action names `next-attention`, `previous-attention`, and
`acknowledge`.

## Popups

Open a daemon-owned floating terminal without changing tiling membership:

```sh
weave popup open --width 60% --height 70%
weave popup open --width 50 --height 14 -- sh -c 'echo ready; exec sh'
weave popup open --persistent -- python3 script.py
weave popup list
weave popup close --window t7
weave popup close --force
```

Geometry accepts cells or percentages; without `--x` and `--y` the popup is
centered in the content area. Popup PTYs render through the same terminal,
input guards, mouse, paste, history and image pipeline as tiled windows.
Opening or dismissing a popup does not resize tiled applications. Narrow views
and terminal resizes clamp the popup and resize its PTY.

A transient popup is the default and dismisses automatically when its process
exits. A persistent popup remains visible with its final frame and exit status
until explicitly dismissed. Dismissal restores the previous focus, including
across a stack of popups. Popups survive client detach and reattach, but layout
recovery does not restore them. Prefix+e opens a transient popup and Prefix+E
dismisses the focused popup; both actions are configurable as `popup` and
`dismiss-popup`. Focusing a tiled window or workspace dismisses open popups.

## Recover a layout

On SIGTERM, SIGINT, or SIGHUP, the daemon saves the layout beside its socket.
Start `weave daemon` again with the same socket or restart the user service.
Use `weave list` and `weave attach NAME` to return to a session.
All applications exit when the daemon stops.

By default, `weave window list` shows recovered windows with a null PID.
Run `weave window start --window tID` to open a fresh shell in an empty slot.
The shell starts in the caller's directory unless you specify `--cwd PATH`.
Use `weave window close --window tID` to discard the slot.

Set `restart_shells = true` at the top level of the daemon configuration to
restart managed shells in their launch directories. Enable it before creating
the shells and keep it enabled through restart. Weave uses the current configured
shell. Explicit commands passed to `window spawn` always return as empty slots.

## SSH and daemon lifetime

Install Weave on the remote machine, then:

```sh
ssh -t homeserver 'weave new --attach main'
ssh -t homeserver 'weave attach main'
```

The daemon starts in a separate OS session with detached standard streams. It keeps
reading applications after SSH transport loss. Abrupt loss can take the SSH server
time to detect; an explicit takeover reconnects immediately and revokes stale input.

For reliable service ownership on systemd hosts, install the supplied unit. Its
ExecStart assumes the default installation prefix:

```sh
# End existing sessions and run weave shutdown before switching daemon ownership.
install -Dm644 "$HOME/.local/share/weave/weave.service" \
  "$HOME/.config/systemd/user/weave.service"
systemctl --user daemon-reload
systemctl --user enable --now weave.service
loginctl show-user "$USER" -p Linger -p State
```

Last-logout survival depends on host login policy. A user manager with lingering
enabled can own the service after the last login; arrange that policy with the host
administrator when needed. This repository does not alter login policy. Without a
verified surviving user manager, last-logout continuity is unsupported. The local
SSH test does not sign out the desktop user and cannot prove this host policy.
Stopping the service ends its applications. Daemon crashes/reboots lose live state.

Default socket: `$XDG_RUNTIME_DIR/weave/daemon.sock`, or a private per-user fallback
under `/tmp`. `WEAVE_SOCKET` overrides it for isolation. The server checks peer UID,
uses mode 0600 for the socket and serializes startup with an ownership-checked lock.
Run `weave shutdown` after ending all sessions to stop an auto-started daemon.

Handled client termination restores terminal modes. SIGKILL cannot run cleanup;
after an uncatchable client loss, use `stty sane; reset` in the outer terminal.

The public API and scrollback state use socket protocol version 3. End your sessions and run
`weave shutdown` with the old executable before upgrading and starting a new daemon.
Active applications do not migrate between daemon versions.

## Configuration

Create `~/.config/weave/config.toml` (or `$XDG_CONFIG_HOME/weave/config.toml`).
`WEAVE_CONFIG` selects another file. Generate and validate a complete example:

```sh
weave config default
weave config check
```

```toml
theme = "charcoal" # charcoal, light, inherit, ansi16
chrome = "framed"  # framed or minimal
ascii = false
sidebar = true    # workspace and terminal navigation on wide views
reduced_motion = false
fps = 60          # use 30 on constrained links; valid range 1..60
motion_ms = 220   # 0..2000, damped spring
prefix = 2        # control key: 1=Ctrl+a, 2=Ctrl+b, ... 26=Ctrl+z
history_lines = 2000
history_bytes = 16777216
shell = "/bin/sh" # defaults to $SHELL when available
always_center = false

[keybindings]
spawn = "v"       # Prefix+v instead of Prefix+n
help = "F1"       # Prefix+F1
close = ""        # unbound; still available in the palette
```

`weave actions` lists stable action names and bindings as JSON. `weave help` lists
bindings from the configuration file; the interactive help, palette, and hints use
the attached daemon's configuration. `weave action maximize --session main` invokes
a named layout action. Overlay, scrollback, paste-buffer, and detach actions require the interactive client.

Bindings accept one character, named keys (`Tab`, `Enter`, `Esc`, `Space`, `Backspace`,
`BackTab`, arrows, `Home`, `End`, `PageUp`, `PageDown`, `F1`–`F12`), and `Ctrl+`,
`Alt+`, or `Shift+` modifiers where supported by the outer terminal. They apply after
the prefix; application input remains unchanged. To reuse a key, rebind or unbind
its existing action in the same table. Duplicate keys, unknown actions, invalid key
syntax, and bindings that consume the doubled prefix are rejected.

Unknown keys, invalid ranges, themes and chrome are rejected. Configuration is read
at daemon startup. Theme/motion/chrome toggles affect the live session. The frame
rate is a cap: identical frames are skipped and idle sessions emit no frames.
Application colors and attributes pass through; theme colors affect chrome only.
Minimum terminal size is 2x2 and maximum is 400x120; oversized clients use the top
left supported area. Tiny terminals suppress frames before clipping content.

## Development

See [development commands](docs/development.md).
