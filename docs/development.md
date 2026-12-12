# Development

## Build and check

Run these commands from the repository root.

```sh
cargo build --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked -- --include-ignored
python3 scripts/verify_release.py --binary target/debug/weave
```

The ignored editor test requires Neovim on `PATH`.
The Cargo integration suite invokes the daemon acceptance script with an isolated socket and configuration.

For the combined checks, optimized build, benchmark, temporary-prefix install, and service-unit validation, run the following command.
Rust, Python, Neovim, and `systemd-analyze` must be installed.

```sh
python3 scripts/verify_all.py
```

## Capture the TUI

Install the capture dependencies in a virtual environment.

```sh
python3 -m venv .venv
.venv/bin/pip install -r scripts/capture-requirements.txt
.venv/bin/python scripts/verify_terminal.py --binary target/debug/weave
.venv/bin/python scripts/verify_terminal.py --binary target/debug/weave --ssh
```

The SSH command requires OpenSSH client and server executables.
It starts an isolated loopback server with temporary keys and configuration.
It does not change the host's SSH configuration or test survival after final logout.

To include both capture runs in the combined checks, run the following command.

```sh
python3 scripts/verify_all.py --captures-python .venv/bin/python
```

To capture the workspace sidebar, overlays, and a GIF of live pane transitions, run the following command.

```sh
.venv/bin/python scripts/capture_showcase.py
```

## Benchmark and prototype tools

Build the release binary before running the benchmark.

```sh
cargo build --release --locked
python3 scripts/benchmark.py
```

The benchmark measures the daemon and socket path. It excludes physical network latency and outer-terminal painting.

The backend probe and fixture prototype are development tools.
The prototype uses fake application grids.

```sh
target/debug/weave backend-probe --editor
target/debug/weave prototype
python3 scripts/verify_m1.py
```

The prototype checks require the capture dependencies and tmux for the comparison experiment.

## Generated output

Checks write disposable output under ignored `target/verification/` paths.

| Tool | Output |
| --- | --- |
| `verify_all.py` | `release-verification.txt` |
| `verify_terminal.py` | `terminal-captures/` |
| `capture_showcase.py` | `showcase/` |
| `benchmark.py` | `benchmark.json` |
| `verify_m1.py` | `prototype-verification.txt` and `prototype-captures/` |

The terminal capture and benchmark tools accept `--output` for another destination.
Generated reports describe a particular run. Rerun the checks to assess current behavior.

## Source map

| File in `src/` | Responsibility |
| --- | --- |
| `main.rs` | Executable entry and command routing |
| `client.rs` | CLI, attachment, input encoding, overlays, and terminal output |
| `server.rs` | Daemon loop, peer connections, leases, and frame scheduling |
| `session.rs` | Runtime ownership, management commands, and live frame composition |
| `runtime.rs` | PTY processes, terminal emulation, input queues, and cleanup |
| `model.rs` | Workspace, column, window, focus, and zoom state |
| `layout.rs` | Geometry, widths, stacks, and viewport offsets |
| `motion.rs` | Tile animation and interruption |
| `text.rs` | Grapheme-aware clipping, cell widths, and ASCII display fallback |
| `ui.rs` | Workspace sidebar, navigation hit regions, and status bars |
| `render.rs` | Borders, labels, and prototype rendering |
| `wire.rs` | Protocol types, bounds, and cell encoding |
| `ipc.rs` | Socket paths, peer identity, framing, and connection setup |
| `config.rs` | Configuration defaults, loading, and validation |
| `prototype.rs`, `probe.rs` | Fixture TUI and backend diagnostics |

The daemon sends full cell snapshots over a length-prefixed Unix-socket protocol.
Protocol version is defined in `wire.rs`. The server checks the peer UID.
PTY readers and writers run independently of client connections.
Layout computes final PTY sizes. Motion interpolates tile positions for rendering.
