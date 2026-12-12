# Limits and compatibility

## Sessions and persistence

One Linux daemon owns the PTYs and terminal emulators for all sessions.
Each session allows one interactive attachment. Takeover revokes the previous attachment.
Detach and client transport loss leave applications running while the daemon runs.
Daemon shutdown, crash, or reboot loses application state. There is no disk recovery or command replay.
Survival after the final host logout depends on the host's user-service and login policy.

Closing a window sends hangup to its managed terminal session.
After two seconds, cleanup escalates to kill. Processes that create separate OS sessions can escape this cleanup.

## Terminal support

Linux Unix sockets and `SO_PEERCRED` are required. Applications receive `TERM=xterm-256color`.
The host must have the matching terminfo entry.

Supported terminal behavior includes ANSI colors, text attributes, wide and combining characters,
alternate screens, cursor queries, basic mouse reports, application cursor keys, and bracketed paste.
Images, clipboard bridging, extended keyboard protocols, and pixel-size or color queries are unsupported.
Child OSC 52 clipboard requests are denied. Scrollback provides read-only browsing.

The client uses buffered full-screen writes with synchronized-output delimiters.
Terminals that ignore the delimiters still receive buffered writes.
There is no extended-feature negotiation through terminfo.

## Layout

Workspaces form an outer horizontal strip. Columns form an independent strip inside each workspace.
Workspace and column widths remain stable when more workspaces or columns appear.
Showing a workspace does not guarantee that it fits in the current viewport.
Use `weave workspace width NAME 1/2` to size two workspaces for a shared view.
Use `weave workspace focus NAME` to bring a workspace into view.

The initial workspace fills the viewport. New workspaces default to half its width.
Columns default to half their workspace width. A single shell can therefore leave unused space.
`weave column maximize` toggles the focused column's full width.

## Resource limits

| Resource | Limit |
| --- | --- |
| Sessions | 32 |
| Workspaces per session | 128 |
| Windows per session | 128 |
| Peer sockets | 32 |
| Terminal dimensions | 2x2 through 400x120 |
| Command arguments | 256, each at most 8192 bytes |
| Request packet | 256 KiB |
| Response packet | 16 MiB |
| Input request | 64 KiB |
| Pending PTY input | 128 KiB plus one 16 KiB write batch |
| PTY output queue | Eight 4 KiB batches plus one reader batch |
| Queued control replies per peer | 16 |
| Recent exits | 64 |

Scrollback obeys both `history_lines` and a grid-cell reserve derived from `history_bytes`.
The reserve assumes the maximum supported width and 128 bytes per cell.
The default 16 MiB reserve permits 327 history lines, even though `history_lines` defaults to 2000.
The reserve does not bound process RSS. Emulator allocations and worker buffers add memory use.

Frames contain full snapshots with dictionary and run-length cell encoding.
Slow clients retain one partial frame and one replaceable pending frame.
Busy views can use substantial bandwidth. Lower `fps` and enable `reduced_motion` on constrained links.

## Known TUI defects

- An unmatched quote in command entry exits the client. Reattach to resume the session.
- Modified Delete, Insert, PageUp, PageDown, and function keys lose their modifiers during forwarding.
- In-app help omits the first bindings. Use `weave help` or the README binding table.
