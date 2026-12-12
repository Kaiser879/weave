# Release candidate verification

Implementation evidence and measured limits for the live M2–M6 feature set.
Verified locally on 2026-12-12. Full command output is retained in
[release-verification.txt](release-verification.txt).

The separate-host last-logout test is intentionally excluded by the user; local
SSH tests cannot establish survival after the desktop user's final login ends.
M6 remains a release candidate until that external gate is completed.

## Architecture and explicit limits

- One Linux daemon, multiple sessions, one exclusive interactive lease per session.
- Bounded length-prefixed protocol version 1; structured full snapshots carry a
  frame sequence and independent session revision. Cell dictionaries and run-length
  indices reduce repeated cell data; expansion is validated before allocation. Full snapshots avoid missing
  incremental bases. A writer retains one partial frame and one replaceable pending
  frame; replies have a separate bounded queue.
- Limits: 32 sessions, 128 workspaces/session, 128 windows/session, 32 peer sockets,
  400x120 terminal, 256 command arguments of at most 8192 bytes each, 256 KiB request
  packet, 16 MiB response packet, 64 KiB input request, 128 KiB pending PTY input plus
  one 16 KiB write batch, eight 4 KiB pending output batches plus one reader batch,
  16 queued control replies, 64 recent exits.
- Eight PTY output batches and sixteen messages per peer are processed per turn.
  Input is queued by bytes, so ordinary rapid typing cannot exhaust a message count.
  Slow clients coalesce rendered frames while PTYs continue emulating complete output.
- Scrollback is bounded by configured lines and a conservative grid-cell budget,
  reserved at the maximum supported width. The default 16 MiB/128-byte-cell reserve
  permits at most 327 history lines; lower line limits are honored. This estimates
  cell storage, not a hard process RSS bound: emulator allocations, combining marks,
  screen grids and worker buffers add overhead.
- The native runtime has one reader and one writer thread per application. Both
  use nonblocking PTY I/O, observe shutdown and are joined after managed session
  cleanup. Foreground/background job groups in the terminal session receive hangup;
  a two-second deadline escalates to kill. Deliberately escaped OS sessions are excluded.
- The daemon retains live application state only while running. No disk metadata or
  command replay occurs after crash/reboot. User-service installation is optional.

## Compatibility

Linux Unix sockets and SO_PEERCRED are required. TERM is xterm-256color and the
matching terminfo must be installed. ANSI colors, bold/italic/underline/inverse,
wide and combining cells, alternate screens, cursor queries, basic mouse reports,
application cursor keys and bracketed paste are supported. Child OSC 52 copy/load
requests are denied. Titles are sanitized and bounded. Images, clipboard bridging,
extended keyboard protocols and pixel-size/color queries are outside this release.

The client uses synchronized-output delimiters around buffered full writes. Terminals
that ignore this private mode retain the ordinary buffered-write behavior. There is
no terminfo capability negotiation for extended features. Full JSON cell snapshots
favor correctness and inspectability; busy large views can consume substantial
bandwidth. See measurements below before choosing a smooth 60 fps profile over SSH.

## Acceptance results

The [consolidated log](release-verification.txt) records:

- `cargo fmt --check` and strict Clippy: pass, without lint allowances.
- Cargo suite including the real Neovim probe: 38 tests pass, none ignored.
- Release-binary daemon suite: 38 acceptance checks pass. This includes reconnect,
  stale leases, invalid packets/actions, 20 workspaces, atomic rejection, live moves,
  hidden output flood, pinned history, failed spawn, child reaping and startup races.
- Actual local terminal and isolated loopback SSH clients: pass shell typing,
  literal prefix, Ctrl+C/job control, bracketed paste, searchable picker/palette,
  all four themes, reduced motion, narrow/2x2 sizes and tile-local mouse coordinates.
- Abrupt SSH transport loss and normal reattach at another size preserve the original
  shell PID, private shell variable, editor PID and unsaved Neovim buffer. Nested
  SSH and btop startup/close also pass. Settled clients emit no idle terminal output.
- Normal detach and handled termination restore outer terminal modes. An EOF/hangup
  regression proves the client exits and releases its lease rather than spinning.
- Fresh temporary-prefix installation and installed executable invocation: pass.
  User-service unit syntax: pass. No service was enabled and no login policy changed.
- Captures were visually inspected after fixing stale border text when an application
  title becomes shorter. See [capture index](release-captures/README.md).

Host: Linux 7.3.8 CachyOS x86_64, Rust 1.99.1, OpenSSH 10.6p2,
Neovim 0.13.0, btop 1.4.8; outer test emulator pyte with xterm-256color.
The existing desktop user manager reports `Linger=yes`, `State=active`. This is a
read-only observation, not a last-logout test.

## Performance baseline

[Machine-readable measurements](benchmark.json) come from the optimized release
binary at 30 fps with reduced motion. Each scenario uses 12 serial key/echo samples,
a one-second idle CPU sample and a one-second visible-output producer. Other
windows remain live but idle. Values below measure the daemon/socket path including
Python decoding; they exclude outer terminal paint and physical network latency.
RSS includes the daemon, its worker threads, emulators and allocator reuse across
scenarios; it excludes the applications' own RSS. Per-window deltas in the JSON are
estimates, not isolated allocation measurements.

| Viewport | Windows | Attach ms | Echo p95 ms | Daemon RSS MiB | Busy KiB/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| 80x24 | 1 | 7.78 | 36.37 | 4.77 | 334.2 |
| 80x24 | 4 | 7.83 | 37.72 | 6.05 | 176.7 |
| 80x24 | 20 | 7.89 | 36.58 | 7.34 | 177.0 |
| 160x48 | 1 | 9.79 | 37.96 | 9.14 | 370.0 |
| 160x48 | 4 | 8.95 | 37.56 | 10.54 | 217.3 |
| 160x48 | 20 | 9.51 | 38.44 | 14.04 | 217.5 |

Local baseline acceptance is attach-to-first-frame below 100 ms and measured echo
p95 below 100 ms in all six scenarios; both pass. Idle CPU uses coarse Linux tick
sampling and is not a long-duration energy measurement. Frame rates are caps, not
promises of 30/60 fps for every terminal or application.

Verbose cell JSON initially required several MB/s. The shipped dictionary/run
encoding retains full snapshots and bounds coalescing while reducing the measured
producer bandwidth. Busy editors with unique true-color cells can require more
bandwidth than this fixture. Choose a lower configured `fps` or reduced motion for
constrained links. Reproduce with `python3 scripts/benchmark.py`.

## Remaining certification boundaries

The user explicitly selected local SSH tests only. Separate-host final logout,
a fresh remote distribution install, constrained-descriptor injection, physical
terminal cross-vendor comparison, artificial network shaping and a direct SSH latency
baseline were not run. OpenCode's interactive UI was not certified. These omissions
remain visible rather than being counted as passed matrix rows. This is a locally
verified release candidate, with first-release feature work implemented; the broader
external release certification in PLAN.md remains open.

Scrollback currently provides read-only browsing; host clipboard integration stays
disabled. Terminal pixel/color query replies, images and extended keyboard protocols
remain unsupported. IDs and application state do not survive daemon restart.

