# Limits and compatibility

## Sessions and persistence

One Linux daemon owns the PTYs and terminal emulators for all sessions.
Each session allows one interactive attachment. Takeover revokes the previous attachment.
Read, send, wait and event subscription requests do not take the attachment lease and may
run concurrently with it. Detach and client transport loss leave applications running while the daemon runs.
Popups are runtime overlays and are not saved by layout recovery. Graceful shutdown saves a version 1 layout to the socket path with `.layout` appended. The file uses mode
0600 and atomic replacement. The daemon rejects unsafe, malformed, unsupported,
or oversized snapshots above 8 MiB before starting any shells. Move a rejected
file aside while the daemon is stopped to start with an empty registry.

A crash can leave the previous graceful snapshot, including sessions ended since
that save. Runtime directories can disappear on logout or reboot. Snapshots keep
layout IDs, names, focus, hidden windows, and launch directories for opted-in
shells. They omit command arguments, environment values, terminal contents,
view history, and attachments. A shell that fails to start leaves an empty slot.
Empty slots count toward the window limit.
Survival after the final host logout depends on the host's user-service and login policy.

Closing a window sends hangup to its managed terminal session.
After two seconds, cleanup escalates to kill. Processes that create separate OS sessions can escape this cleanup.

## Terminal support

Linux Unix sockets and `SO_PEERCRED` are required. Applications receive `TERM=xterm-256color`.
The host must have the matching terminfo entry.

Supported terminal behavior includes ANSI colors, text attributes, wide and combining characters,
alternate screens, cursor queries, basic mouse reports, application cursor keys, and bracketed paste.
Extended keyboard protocols and color queries are unsupported.
Image clients receive virtual pixel geometry of 8x16 pixels per terminal cell.
Child OSC 52 requests are denied. Only an explicit copy in the attached client sends
an OSC 52 write. The terminal may block it without reporting failure. Buffer-only copy
and paste work independently of the terminal clipboard.

Search uses up to 4 MiB of plain text from the pinned terminal's active grid and
retained history. Larger snapshots return an error. Soft wraps join, hard breaks
remain, trailing cell padding is removed, and concealed cells are blank. Search
queries are limited to 1 KiB and copied text to 64 KiB. Snapshot positions are
stable within one browsing session. Search and selection require an updated daemon.

The client uses buffered full-screen writes with synchronized-output delimiters.
Terminals that ignore the delimiters still receive buffered writes.
There is no extended-feature negotiation through terminfo.

## Public API limits

Each session keeps a bounded in-memory event ring of 128 sequenced events. Output
events are recorded per daemon pump batch and exit events carry process identity.
Subscribers receive events from a bounded per-peer queue; when a slow subscriber
falls behind, remaining events are read from the ring and any evicted range is
reported as a gap. Slow subscribers never block PTY pumps or the interactive client.
Send text is limited to 64 KiB and requires an explicit window target. Submit appends
only a carriage return. Wait timeouts are limited to 300000 ms. The authenticated
Unix socket and peer identity checks are unchanged.

## Layout

Workspaces form an outer horizontal strip. Columns form an independent strip inside each workspace.
Automatic widths divide available space between displayed workspaces and between columns in each workspace.
The first terminal fills the view. Opening, closing, hiding, showing, or moving terminals recalculates their widths.
Vertical stacks share the available height according to their height weights.

Explicit cell and proportional widths override automatic sizing for the selected column or workspace.
Other automatic widths share the remaining space.
Use `weave column width auto` or `weave workspace width NAME auto` to restore automatic sizing.
Maximize and zoom temporarily override the allocation. Restoring returns to the current layout.

Columns and workspaces have a minimum width of 12 cells.
When the available space cannot fit those minimum widths or explicit widths, the strip scrolls to the focused item.
Background workspaces and hidden windows keep their last PTY size until they are displayed.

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
| Queued control replies per peer | 64 |
| Event ring per session | 128 events |
| Event subscriber queue | 32 queued responses |
| Send text | 64 KiB |
| Wait timeout | 300000 ms |
| Report text | 256 characters |
| Popups per session | 16 |
| Recent exits | 64 |

Scrollback obeys both `history_lines` and a grid-cell reserve derived from `history_bytes`.
The reserve assumes the maximum supported width and 128 bytes per cell.
The default 16 MiB reserve permits 327 history lines, even though `history_lines` defaults to 2000.
The reserve does not bound process RSS. Emulator allocations and worker buffers add memory use.

Frames contain full snapshots with dictionary and run-length cell encoding.
Slow clients retain one partial frame and one replaceable pending frame.
Busy views can use substantial bandwidth. Lower `fps` and enable `reduced_motion` on constrained links.

## Text and accessibility

Navigation labels and overlay text clip on grapheme boundaries and use terminal cell widths.
Arabic and Hebrew remain in logical order. Weave does not implement BiDi reordering or shaping.
Their appearance depends on the outer terminal. Emoji widths can vary between terminals.
Screen-reader support for the full-screen client is limited. Use `weave snapshot NAME`
or JSON management commands for structured output.

## Image protocol

Weave accepts inline Kitty PNG, RGB, and RGBA uploads, including chunked and zlib-compressed transfers.
It supports transmit, transmit-and-place, query, whole-image placement, and image deletion by ID or all images.
Deletion removes the stored image. One placement per image ID is retained. Replacing or placing that ID moves its placement.
Multiple placement IDs, source cropping from applications,
Unicode-placeholder uploads, image numbers, animation frames, and feature-query extensions are unsupported.
Local-file, temporary-file, and shared-memory transfers are rejected. Use inline stream transfers over SSH.
Sixel and iTerm2 OSC 1337 images are not implemented.

Each terminal retains at most eight images and 4 MiB of decoded pixels.
Each image has at most one megapixel, with dimensions no larger than 2048 pixels.
Transfers and decompression are bounded. A frame carries at most 4 MiB of encoded image assets.
Images above the frame asset budget retain their cell fallback.
The client caches native PNG data and removes its image placements before redrawing chrome or overlays.
Detach releases the client's native images. Reattach reconstructs them from daemon state.

Image cell dimensions remain fixed until the application replaces the image.
A smaller pane crops the image. Expanding restores cropped columns while its image rows remain in the grid.
The cell fallback has lower resolution than native graphics. Native Kitty output preserves pixel alpha.
