# Weave

A Niri-style scrolling terminal multiplexer for Linux and SSH, written in Rust.
The daemon owns live PTYs and terminal screens. Detaching or losing a client keeps
applications running. Columns scroll horizontally, windows stack vertically, and
multiple independently arranged workspaces can share the terminal.

The live daemon, client and M2–M6 feature set are implemented. This is a release
candidate: the separate-host last-logout gate remains unverified. See
[release verification](docs/release-verification.md) for measured limits, evidence
and compatibility boundaries. No reboot/crash recovery of applications is promised.

## Install and start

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
| n / x | New login shell / close focused terminal job |
| h l / j k | Focus column / window in stack |
| H L | Previous / next displayed workspace |
| comma / period | Consume right neighbor into stack / expel window |
| [ ] / { } | Reorder columns / stack windows |
| s / m / c | Cycle width / maximize column / center |
| + / - | Adjust window height weight |
| P | Toggle tiled/focused workspace presentation |
| z / Z / r | Zoom window / zoom workspace / restore |
| w / p / : / ? | Workspace search / action search / command entry / help |
| a / b | Show all / hide focused workspace |
| u | Browse scrollback; PgUp/PgDn or j/k; Escape returns live |
| R / T / f | Reduced motion / cycle theme / toggle frames |
| d | Detach |

Normal application Escape, arrows, function keys, bracketed paste and mouse reports
are forwarded outside overlays. Copy mode pins the original window and suppresses
application input. Paste captures its original window ID and drops subsequent
chunks if that window exits. Escape dismisses overlays without reaching the app.

Empty workspaces persist. Hide windows with `weave window hide --window tID` and
reveal them with `weave window show tID`. Hidden runtimes continue processing output
at their last size. `weave workspace show` with no names creates an empty view;
management commands and Prefix+w remain available.

## Commands and targets

`weave list`, `weave workspace list` and `weave window list` print JSON, including
stable session (`sN`), workspace (`wN`), column (`cN`) and window (`tN`) IDs. Names
accept 1–64 ASCII letters, digits, dash and underscore; ID-shaped names are reserved.
IDs are scoped to the daemon lifetime. No metadata reconstruction is enabled.

```sh
weave window move t2 ops --follow
weave workspace rename ops services
weave workspace present services focused
weave workspace width services 1/2
weave column width --cells 80 --window t2
weave column width 1/3 --column c3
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
reduced_motion = false
fps = 30          # efficient: 30; smooth: 60; valid range 1..60
motion_ms = 180   # 0..2000, cubic ease out
prefix = 2        # control key: 1=Ctrl+a, 2=Ctrl+b, ... 26=Ctrl+z
history_lines = 2000
history_bytes = 16777216
shell = "/bin/sh" # defaults to $SHELL when available
always_center = false
```

Unknown keys, invalid ranges, themes and chrome are rejected. Configuration is read
at daemon startup. Theme/motion/chrome toggles affect the live session. The frame
rate is a cap: identical frames are skipped and idle sessions emit no frames.
Application colors and attributes pass through; theme colors affect chrome only.
Minimum terminal size is 2x2 and maximum is 400x120; oversized clients use the top
left supported area. Tiny terminals suppress frames before clipping content.

## Verification and development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked -- --include-ignored # requires Neovim
python3 scripts/verify_release.py
```

The Cargo integration suite runs the isolated daemon acceptance script. It creates
its own temporary socket/config and cleans up its children. Real-terminal captures
use an optional Python environment:

```sh
python3 -m venv .venv
.venv/bin/pip install -r scripts/capture-requirements.txt
.venv/bin/python scripts/verify_terminal.py
.venv/bin/python scripts/verify_terminal.py --ssh
```

The SSH test starts an unprivileged isolated loopback sshd with temporary host/client
keys and its own authorized-keys file. It does not change existing SSH configuration.
It tests shell identity, unsaved Neovim state, actual input, disconnect/reconnect,
resizing, overlays, paste and terminal cleanup. Captures go to `docs/release-captures`.

The original M0/M1 tools remain available: `weave backend-probe [--editor]`,
`weave prototype`, [prototype walkthrough](docs/m1-prototype.md), and
[backend findings](docs/backend-feasibility.md). The complete design and acceptance
matrix remain in [PLAN.md](PLAN.md).
