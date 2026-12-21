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
python3 scripts/verify_recovery.py target/debug/weave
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

For native image verification, run the following command from a graphical session with Kitty and Pillow installed.
The script opens and closes its own Kitty window and isolated daemon.

```sh
python3 scripts/verify_images.py --binary target/debug/weave
```

The daemon acceptance suite also checks image uploads, resized reattach, bounded placements, and cleanup without a graphical terminal.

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

Action and history regressions use an isolated socket and outer PTY with the capture dependencies.

```sh
python3 scripts/verify_keybindings.py --binary target/debug/weave
python3 scripts/verify_history.py --binary target/debug/weave
python3 scripts/verify_api.py --binary target/debug/weave
python3 scripts/verify_attention.py --binary target/debug/weave
python3 scripts/verify_popups.py --binary target/debug/weave
```
