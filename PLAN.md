# Weave — Niri-style scrolling terminal multiplexer

Implementation plan · Linux and SSH · Working executable name `weave` · Proposed design

## Implementation status

- **M0 implemented.** Native PTYs plus `alacritty_terminal` selected after native and tmux experiments and a source reuse review. See [backend findings](docs/backend-feasibility.md).
- **M1 implemented.** Run `cargo run -- prototype` for the interactive fake-grid layout. See the [walkthrough](docs/m1-prototype.md), [terminal captures](docs/m1-captures/README.md), and [local gate output](docs/m1-verification.txt).
- **M2–M5 implemented and locally verified.** The daemon owns real PTYs, socket clients hold exclusive leases, and real layouts/workspaces survive local SSH transport loss. See [release verification](docs/release-verification.md).
- **M6 feature set implemented.** Picker, palette, bounded scrollback, four themes, reduced motion, frame-rate configuration, install script and user-service unit are shipped. Local acceptance and performance evidence are in [the release log](docs/release-verification.txt) and [benchmark data](docs/benchmark.json). This remains a release candidate: a separate-host last-logout test is excluded at the user's request; no service or login policy was changed.

## 1. The experience to build

The layout is a horizontally scrolling strip of columns. Each column contains one or more terminal windows stacked vertically. New windows open in a new column immediately to the right of the focused column. Existing column widths stay stable as the strip grows. Focus moves the viewport across the strip. Columns support proportional width presets, fixed widths in terminal cells, explicit centering and full-width maximization.

This is the required layout for the first release. The project retains independently tileable workspaces from the original proposal. Each workspace owns its own scrolling strip. The session can additionally display selected workspaces in an outer horizontal strip, each occupying a workspace tile with an independent inner viewport. Outer workspace tiles remain single workspaces, while inner columns can hold vertical stacks of application windows.

The Niri references for column sizing, focus centering and column operations are its [layout documentation](https://niri-wm.github.io/niri/Configuration%3A-Layout.html) and [default bindings](https://github.com/niri-wm/niri/blob/main/resources/default-config.kdl). The terminal-specific sizing, outer workspace strip and prefix bindings below are project decisions.

From one SSH login, open an editor and shell in a workspace named `dev`. Open a log viewer and a second shell in `ops`. Show both workspaces side by side. Focus the editor in `dev` and the logs in `ops`, then give each selected application its workspace's entire tile. Switch `dev` back to showing both of its windows while the logs stay large. Drop the SSH connection. Reattach and continue editing the same buffer while the same log viewer is still running.

That sequence is the product demo and the release test. It exercises two distinct operations people might call “tiling workspaces.”

| What the user wants on screen | Operation | What the daemon remembers |
|---|---|---|
| Every window in two projects | Show both workspaces, each in tiled presentation | Each project's internal order, widths, layout and focus |
| The selected application from each project | Set each visible workspace to focused-window presentation | Which window each workspace last focused |
| An editor and shell beside one large log viewer | Use tiled presentation for dev and focused-window presentation for ops | Presentation independently for each workspace |
| One project or application across the terminal | Zoom workspace or window, then restore | Previous view scope, focus target and scroll position |

Users create and name workspaces as needed. The number of workspaces is independent of the number currently on screen. Practical limits come from memory, file descriptors, process limits and available cells. The initial release targets a single interactive attachment per session. GUI windows, SSH transport management, cross-host migration, plugins, collaborative input and arbitrary process recovery after reboot are outside its scope.

## 2. Command path from an empty host

The following commands specify the proposed CLI. They double as an end-to-end fixture once the executable exists. The first block runs from a local terminal. The second runs in the managed shell that opens on the remote host.

```sh
ssh -t homeserver 'weave new --attach main'
```

```sh
# A fresh session starts with one workspace named main and a login shell.
weave workspace rename main dev
weave workspace new ops
weave window spawn --workspace ops -- sh
weave window spawn --workspace ops -- btop
weave workspace show dev ops
weave workspace present ops focused
weave window spawn --workspace dev -- nvim
```

The last spawn focuses the editor in dev. Btop remains the selected window in ops. Use Prefix + L to focus ops, then Prefix + Z to inspect its entire internal layout. Restore with Prefix + r, detach with Prefix + d, then reconnect using `ssh -t homeserver 'weave attach main'`. Install the applications used in this demo as fixture prerequisites. The regular shell alone suffices for the basic lifetime test.

There are two useful SSH arrangements. Launching the daemon on the remote host keeps its applications independent of the incoming connection. Launching SSH as a window of a local daemon keeps the local SSH process attached to its PTY during local detachment. If that network connection fails, remote application continuity depends on the remote host.

## 3. Interaction contract

| Operation | Observable behavior |
|---|---|
| Create workspace | Allocate a stable ID and a unique session-local name. Create it empty and hidden. An explicit focus reveals it. The bootstrap workspace is the one exception. |
| Show a set | Replace the displayed set and order with the supplied workspace IDs, atomically. Validate every target first. Preserve undisplayed workspaces in the registry. |
| Hide workspace or window | Remove its tile, retain its runtime and keep its last logical size. A picker or explicit show command can reveal it. Hiding the final tile yields an empty view with management commands available. |
| Spawn | Pass executable and arguments directly. Default to the invoking window's workspace and cwd when available. Create a new column immediately after its last-focused column and select the new window within that workspace. Spawning into a background workspace preserves the user's current workspace. |
| Focus | Left/right selects adjacent columns inside the current workspace, restoring each column's last-focused window. Up/down selects a window within its vertical stack. Workspace navigation follows the displayed order, revealing an offscreen tile. Explicit focus by ID can reveal a hidden target. Focused presentation allows cycling through all shown windows in its workspace. |
| Reorder or resize | Operate on the chosen level. Moving a workspace tile carries its internal layout. Resizing adjusts a column width, a stacked window height or an outer workspace width. |
| Move window | Reparent the existing runtime in one mutation. The destination selects the moved window. Global focus stays in the source unless the user requests follow. A move to the same workspace is a no-op. |
| Close window | Request hangup of its managed terminal job and show closing state until exit. A force operation is explicit. Natural exit records status and removes the tile, selecting the next window in its stack, then the previous one. Remove an empty column and select the right column, then the left. Keep a bounded recent-exits list for diagnosis. |
| Delete workspace | Empty workspaces persist until deleted. A nonempty deletion requires a destination for its windows or explicit termination. Reject self-destination and invalid destinations before altering state. |
| Detach or end | Detach releases the interactive attachment. Ending a session explicitly closes its jobs and discards its live layout. Other sessions on the daemon continue. |

When focus disappears, select the nearest surviving sibling in display order, preferring the successor. An empty workspace has workspace focus and no input destination. Normal typing then has no effect. Management commands and the empty-state hint still work. The UI must indicate the focused workspace even when nothing inside it can accept input.

**Target resolution.** Give sessions, workspaces and windows distinct opaque IDs. Resolve names inside an explicit session. A managed shell receives the socket address, session ID and its stable window ID. Resolve its current workspace through that window on every command so moving the shell cannot leave a stale workspace target. An external caller supplies a session when its identity is ambiguous. Expose IDs through machine-readable list commands. CLI operations return a nonzero status and a specific error on ambiguous or stale targets.

**Keyboard contract.** Start with a configurable Ctrl+b prefix. A doubled prefix sends one literal prefix to the application. Bind n to spawn a shell, w to the workspace picker, h/l to left/right column, j/k to down/up window within a column, H/L to previous/next workspace, c to center the column, s to cycle column widths, m to toggle full-width column, comma to consume a window, period to expel a window, z/Z to window/workspace zoom, r to restore and d to detach. Show bindings in the picker. During paste, treat the entire paste as application data. During picker input, route ordinary keys to the picker. Verify ordinary typing, Escape, Ctrl+C, nested SSH and literal-prefix delivery over a real terminal.

## 4. State ownership and attachment

| Owner | Authoritative data | Lifetime |
|---|---|---|
| Daemon | Per-user socket, session registry, child supervisors | Host process |
| Session | Workspace registry, displayed order, outer layout, current workspace, revision, last interactive view and size | Across detach |
| Workspace | Name, window membership, column registry and order, inner viewport, presentation, last focus | Across hide, rename and zoom |
| Column | ID, owning workspace, ordered visible windows, width specification, height weights, last-focused window | Across scrolling and zoom |
| Window | ID, owning workspace and column, title, launch description, status, runtime handle | Spawn to final exit |
| Terminal runtime | PTY, process/session identifiers, emulator, modes, screen, bounded history and last logical size | Independent of client |
| Attachment | Exclusive input lease, terminal dimensions, capability profile, pending frames, overlays | One connection |

Logical membership and display order are different collections. Hiding an item removes only its display reference. Rectangles are derived data. A tile never owns a process. Store view scope and scroll positions in the session when a client detaches. Keep overlays, pending keystrokes and paste state local to the attachment.

One daemon mutation owns each transition. Validate the whole command, update membership and focus together, increment the revision and schedule geometry and rendering. Give runtime events a stable runtime ID so a late exit cannot affect another window. Every live window belongs to exactly one workspace and one column in that workspace. Every displayed column has at least one displayed window. Hidden windows retain membership. A column with only hidden members remains in the registry and leaves the displayed order until revealed. Every display reference resolves once. Every focus target is valid or explicitly empty.

A second normal attach returns a busy result. Explicit takeover revokes the old input lease before granting the new one. Tag incoming interactive input and resize with the lease generation. Drop late events from the old client. Independent CLI commands can still control the session. A new attach receives a complete snapshot computed for its terminal dimensions.

## 5. Niri-style columns, scrolling and PTY geometry

### Layout operations

| Action | State transition |
|---|---|
| Open window | Insert a fresh column to the right of the focused column. Default to half the parent viewport width. Focus the new window and reveal its column. Existing columns retain width specifications. |
| Focus column left/right | Select the neighboring displayed column and restore its last-focused window. Stop at the strip edge. Scroll only as required by the configured focus policy. |
| Focus window up/down | Select the adjacent displayed window within the focused column. Stop at the stack edge. |
| Move column left/right | Swap its position with a neighboring column while retaining windows, widths and input focus. |
| Move window up/down | Reorder the selected window within its column. Retain the window's height weight. |
| Consume window | Move the first displayed window of the right-hand column into the bottom of the focused column. Preserve focus on the current window. Remove the source column when its final member leaves. No-op when there is no eligible neighbor. |
| Expel window | Move the focused window from a multi-window column into a new column to its right. Retain focus on that window. Copy the source width specification. No-op for a one-window column. |
| Cycle width | Advance through one-third, one-half and full viewport width. Replace the column's width specification with that preset. |
| Resize column | Set an explicit cell width or proportional width. Preserve the other columns' specifications. Clamp to the configured minimum. |
| Resize stacked window | Adjust its height weight and redistribute the column's available height among its other displayed windows. Deterministically allocate rounding leftovers. |
| Center column | Move the viewport so the column is centered when possible. Permit end padding to center the first and last columns. |
| Maximize column | Temporarily give this column the full parent viewport width and preserve its vertical stack. Toggle back to its saved width specification. |
| Fullscreen window | Use window zoom to fill the session content area. Restore its original column membership and sizing through the existing zoom mechanism. |

Column and workspace strips have independent scroll offsets. Display a small scope indicator so users can identify whether navigation is moving between columns or between workspaces. Ordinary h/l always selects inner columns. H/L selects outer workspaces. Explicit commands can target either scope.

### Sizing and viewport rules

Represent widths as either a rational fraction of the parent viewport or a fixed number of cells. Fractional widths recompute when the parent viewport changes. Fixed widths retain their cell count subject to minimum dimensions. Opening another column leaves the parent viewport unchanged, so it preserves every existing column width. Moving a window into a vertical stack intentionally changes the heights in that stack.

Compute a proportional column's width from the parent content width after reserving one divider cell. In a 100-cell viewport, a half-width column receives 49 cells and a divider occupies one cell. Full-width columns receive the complete 100 cells, with their following divider beyond the viewport. Keep arithmetic deterministic and use checked sums for strip coordinates.

Default focus policy is reveal. If the selected column is completely visible, leave the viewport still. Otherwise scroll the shortest distance to show it. A configurable always-center policy centers every newly focused column. Explicit centering works with either policy. For a column wider than the viewport, align its leading edge when entering focus and allow explicit horizontal scrolling afterward.

Within a column, allocate height across its displayed windows by weights, subtracting horizontal dividers first. Reject a consume or height change when the resulting stack cannot meet configured minimum window heights. If the outer terminal subsequently becomes too short to fit an existing stack, preserve positive logical window heights and allow vertical viewport scrolling within that column. Vertical focus reveals its selected window. This fallback is a terminal-specific decision for tiny viewports.

### Computation order

1. Reserve status and decorations, then resolve the outer strip of displayed workspace tiles using retained width specifications.
2. Compute each workspace's logical content rectangle and its independent inner strip of columns. Focused-window presentation temporarily gives its selected window the complete workspace content rectangle and retains the column arrangement.
3. Allocate window heights inside each column. Derive positive PTY content sizes after subtracting chrome.
4. Reveal the selected window vertically if needed, its column horizontally, then its workspace in the outer strip. Clip against each ancestor viewport.
5. Compose cells from the visible intersections. Scrolling and clipping change the visible region alone. A process receives a resize only when its allocated content dimensions change.
6. Workspace zoom uses the whole session viewport and reveals its inner columns. Window zoom fills the session viewport with one application. Save view scope, targets and offsets. Restore uses current membership, current physical size and saved width specifications.
7. Hidden windows retain their last positive PTY size and continue consuming output. A hidden window spawned before first attach begins at 80 × 24. At tiny terminal sizes, suppress chrome first and hide the cursor if its cell is clipped.

### Geometry fixtures

In a 100 × 25 terminal with one status row and one-cell dividers, three half-width columns have 49 × 24 content rectangles starting at logical x coordinates 0, 50 and 100. Opening the third column preserves the first two sizes and scrolls the viewport to expose it. Scrolling back restores the same screen geometry and PTY dimensions.

Consuming a neighboring window into a 49 × 24 column produces two 49-cell-wide windows of heights 12 and 11 with one horizontal divider. Expelling restores separate columns. Maximizing that column changes both windows' width to 100 cells while preserving their height allocation. Toggling it back restores its half-width specification.

At the session level, two half-width workspace tiles are each 49 cells wide. Inner half-width columns then receive 24 cells. Users can set inner columns to full workspace width when showing multiple workspaces, or zoom a workspace for more room. Persist the chosen widths instead of automatically switching them.

### CLI and configuration additions

The following commands act on the focused workspace and column by default. Every operation also accepts explicit stable IDs.

```sh
weave column focus right
weave window focus down
weave column move left
weave column consume
weave column expel
weave column width --preset next
weave column width --cells 80
weave column center
weave column maximize
```

```toml
[layout]
type = "scrolling-columns"
default_column_width = "1/2"
column_width_presets = ["1/3", "1/2", "1"]
focus_scroll = "reveal"
divider_cells = 1
min_window_columns = 12
min_window_rows = 3

[session_layout]
type = "scrolling-workspaces"
default_workspace_width = "1/2"

[workspaces]
auto_remove_empty = false
```

Validate preset fractions and minima at startup. Unlimited named workspaces remain user-created and persistent. The two horizontal strips are part of this project's hierarchical workspace design. A polished TUI and animated layout transitions are first-release requirements. Render motion in whole terminal cells, with the timing and interruption rules specified below.

## 6. TUI appearance and motion

### Visual direction

Make the terminal feel like a coherent window manager. Use restrained chrome, clear hierarchy and a strong focus accent. The application content gets most of the screen. The interface must make the active workspace, active window, offscreen columns and current management mode legible at a glance.

The proposed default theme uses charcoal surfaces, warm white text, muted grey separators and a cobalt focus accent. Supply a light theme, an inherited-terminal theme and a 16-color fallback. Theme tokens cover background, panel, text, muted text, divider, focus, selection, warning and error. Application cell colors pass through unchanged. Focus styling affects multiplexer chrome alone. Fonts belong to the outer terminal. Use ordinary Unicode box drawing with an ASCII compatibility option. Special icon fonts are optional.

| Element | Appearance and behavior |
|---|---|
| Workspace strip | A single top row lists the session and nearby named workspaces. Give the focused workspace an accent marker and bold text. Distinguish displayed workspaces from hidden ones with markers. Scroll or truncate names in narrow terminals. |
| Window frame | A thin, shared border separates adjacent tiles. Put a shortened application title into the top border. Use rounded corners where the selected character set supports them. Focus has an accent outline and a visible marker so color is supplementary. |
| Column overflow | Edge chevrons indicate additional columns beyond either side of the inner viewport. Workspace overflow uses the workspace strip. Reserve these indicators in chrome. |
| Workspace picker | A centered, bounded panel with a search field, workspace names, window counts and useful state. Arrow keys or j/k move selection, Enter focuses, Escape closes. Keep selection on a stable ID as results change. |
| Command palette | A searchable list of management actions with current bindings. Prefix + p opens it. Prefix + ? opens help. Escape dismisses without forwarding its key to an application. |
| Mode feedback | A bottom row appears for prefix mode, copy mode, command entry or an error. Give prefix mode a short binding hint. Hide the row during ordinary use. |
| Feedback | Show errors inline in chrome and keep actionable failures until dismissed. A completed rename or move needs a brief status message only when its result is offscreen. |

Use a deterministic chrome budget. At normal sizes, reserve one workspace row plus the configured tile frames. The optional bottom mode row takes one additional row. Shared separators occupy one cell. Calculate application dimensions after chrome allocation. The earlier 100 × 25 fixtures use the minimal chrome profile with a single status row and separators. Add separate fixtures for the default framed profile. Suppress titles, extra frame edges and finally the workspace strip as space contracts. Fullscreen window mode can hide all chrome.

### Animation behavior

Motion should explain where a tile went and which item gained focus. Scroll, rearrange and zoom transitions belong in the layout engine's first interactive prototype.

| Event | Proposed transition | Initial duration |
|---|---|---|
| Focus an offscreen column | Ease the viewport toward the reveal or center target. All columns move together. | 160 ms |
| Focus another workspace | Ease the outer strip to reveal its tile, retaining each workspace's inner scroll position. | 180 ms |
| Open a column | Reveal the inserted column while neighboring columns move to their committed positions. Clip its content to its animated tile. | 160 ms |
| Remove or reorder a column | Slide surviving tiles into their new positions. A closed runtime leaves immediately. | 140 ms |
| Consume or expel a window | Move its tile between columns and interpolate affected stack rectangles. | 180 ms |
| Resize preset, maximize or zoom | Interpolate tile edges and the affected viewport offsets toward final geometry. | 180 ms |
| Change focus inside a visible stack | Update the focus marker immediately. Optionally ease the chrome accent briefly. | 60 ms |
| Open picker or palette | Draw the panel immediately and optionally reveal its border over a short transition. | 80 ms |

Use cubic ease-out as the initial motion curve. Avoid overshoot by default because narrow columns must remain readable. Keep durations configurable and support a single reduced-motion switch that snaps every transition to its destination.

### Animation state and terminal contents

Commit the authoritative layout and input focus immediately. Calculate final PTY sizes from that committed layout and apply each changed size once at transition start. Keep transient visual rectangles, viewport offsets, start time and duration in an attachment-scoped animation state keyed by stable IDs. Sample them with a monotonic clock. The daemon compositor renders these visual rectangles using current emulator contents. The client continues receiving bounded structured frames through the existing protocol.

When a tile's visual size differs from its final emulator grid, anchor cells at the tile's top-left, clip surplus cells and fill exposed areas with its terminal background. Preserve cell shape. This gives window motion a stable visual surface while the application processes its final resize. Test editor redraws during zoom. Never issue PTY resizes for intermediate animation samples.

Keep intermediate positions at higher precision and round only when composing terminal cells. Damage tracking includes old and new tile rectangles, changed borders, exposed backgrounds and cursor locations. Clear exposed cells as tiles move. Compose each frame completely in memory before emitting terminal output. Validate a synchronized-output path where supported and retain ordinary buffered writes as the fallback.

A new command retargets motion from the currently presented geometry. It must not queue behind an unfinished animation. Repeated navigation follows the newest focus target and settles after the last command. If a target closes, remove its animation and retarget the survivors. Detach discards transient animation state. Attach starts at settled geometry. A physical terminal resize cancels in-flight motion and recomputes immediately.

Input continues reaching the committed focused window during motion. Project the hardware cursor through its current visual rectangle and show it only when the actual cursor cell is visible. Mouse hit testing uses the presented rectangles from the latest emitted frame. Use an explicit management modifier or prefix mouse mode for dragging borders so application mouse input remains available.

### Frame pacing over SSH

Use a configurable upper frame rate of 60 fps for the smooth profile and a 30 fps efficient profile. These are rendering caps and prototype targets. Whole-cell motion may produce identical samples. Skip identical frames and stop animation timers once settled. Idle sessions render only on actual changes.

Keep at most one frame being written and one replaceable pending frame per attachment. A queued diff must reference the last delivered base frame. Recompute a replacement diff or send a snapshot when that base is unavailable. If the connection cannot sustain the chosen rate, lower animation sampling and discard superseded visual frames. Keep the final settled frame scheduled so the interface converges. Application output processing, command commits and input stay independent of animation pacing.

Profile local and SSH rendering before selecting a default frame profile. Provide an explicit efficient mode and reduced-motion setting. Do not infer network quality solely from an SSH environment variable. Report achieved frame intervals, bytes per transition and input latency under artificial latency and bandwidth constraints.

### Theme and motion configuration

```toml
[appearance]
theme = "charcoal"
chrome = "framed"
workspace_bar = true
title_in_border = true
focus_marker = true
glyphs = "unicode"

[animations]
enabled = true
reduced_motion = false
max_fps = 60
curve = "ease-out-cubic"
scroll_ms = 160
workspace_ms = 180
layout_ms = 180
```

Keep these defaults provisional until the visual prototype is exercised at 80 × 24 and 160 × 48. Capture reference screenshots for both themes, mixed workspace presentations, empty state, picker, narrow terminal and focused editor. Record short motion captures for opening, scrolling, reordering, stacking and zoom restoration. The release must demonstrate the intended appearance and motion over a real SSH connection.

## 7. Backend decision and code boundaries

Use Rust as the working language. Run a short backend comparison before committing to a runtime. The test that matters is whether the project can independently compose two workspace views while retaining one PTY and one authoritative terminal screen per application.

| Candidate | Experiment | Decision evidence |
|---|---|---|
| Native PTY plus established VT emulator | Spawn a shell and Neovim, resize one, hide the other, recompose screens, detach and snapshot | Access to cells, soft wrapping, modes, cursor, responses and exit events. Record glue code and missing capabilities. |
| tmux backend | Prototype a two-workspace display through documented control interfaces. Exercise alternate screen, resize and detach | Actual fidelity of screen reconstruction, ownership of dimensions, ordering of updates and lifecycle complexity |
| Herdr, dvtm and Zellij | Inspect how each represents processes, layouts and rendering. Compile a small adapter only where a concrete reuse boundary exists | Record component, revision, license, public API and local changes required |

Prefer the smallest implementation that passes the same fixtures. Native is the planning assumption if no existing backend meets the requirements. Keep the backend comparison in M0. Avoid committing to a permanent abstraction for multiple backends. Candidate libraries include portable-pty for process terminals, alacritty_terminal for emulation, crossterm for outer terminal I/O, Tokio for IPC, clap for commands, and serde/TOML for configuration. Compatibility and licensing remain work to verify.

Start with one Cargo package, one executable and modules for model, layout, runtime, protocol, server, client and CLI. Model and layout depend only on domain types. Runtime exposes spawn, write, resize, screen access and exit events. Server coordinates runtime, model and clients. A renderer consumes cells and view geometry. Split crates when an actual dependency or testing boundary warrants it.

## 8. Terminal data path

**Output.** Read bytes from the child's PTY into its emulator, including while detached. Feed terminal queries that require replies back to that PTY. Extract cells, modes and cursor after processing. Compose visible cells with dividers, titles and focus indication. Send a snapshot on attach and a fresh full frame whenever incremental state is lost. A client renders only structured cell data and trusted chrome. Child titles are plain text with control characters removed.

**Input.** Decode outer input, handle the prefix and overlays, then encode application input against the focused child's current modes. Forward Ctrl+C through the PTY so the terminal driver can deliver it to the appropriate foreground job. Honor application cursor keys, alternate screen, bracketed paste and mouse reporting. Translate mouse coordinates through both layout levels. A divider belongs to the multiplexer. Capture a paste's original target until completion and discard the remainder if the target exits.

**Compatibility.** Start with a conservative TERM profile backed by installed terminfo on the session host. Test actual advertised capabilities. Cover ANSI colors, cursor visibility, scrolling regions, combining characters, wide cells on a clipping boundary, alternate-screen restoration and the ordinary editor function keys. Clear both halves of a clipped wide glyph as needed. Keep title changes scoped to the relevant tile. Gate external clipboard writes behind an explicit setting. Defer images and extended keyboard protocols until separately tested.

**Scrollback.** Keep bounded history per window, with a configurable line limit and a byte budget. Copy/scroll mode is a client overlay pinned to a window ID. Incoming output continues while the viewport is held, and leaving the overlay returns to the live screen. Preserve alternate-screen behavior across entry and exit. Test an editor returning to the original shell content.

**Scheduling.** Keep PTY reads and exit handling independent of socket writes. Bound each read batch so a noisy pane cannot monopolize the state loop. Bound queued bytes per runtime and apply backpressure there, preserving byte order and completeness for emulation. Coalesce obsolete *rendered frames* for a slow client and recover with a full snapshot. Bound input queues separately and visibly report overload. Dirty-cell diffs are an optimization after full-frame correctness and measurement.

## 9. Protocol, lifecycle and disk state

Use a versioned, length-prefixed Unix socket protocol. Put the socket in a private per-user runtime directory. Check ownership, permissions and peer identity on Linux. Validate frame lengths before allocation and bound dimensions, payload sizes and list lengths. Use a startup lock to serialize concurrent daemon launches. A client encountering an existing socket checks for a live daemon before attempting stale-socket recovery.

| Exchange | Contract |
|---|---|
| Hello → Welcome | Negotiate protocol version and supported frame features. Report incompatible versions before attachment. |
| Attach → Snapshot | Return lease generation, session revision, frame sequence, dimensions, cells and cursor. |
| Command → Result | Use a request ID and a typed success or error. Reply after commit. A caller losing its reply can inspect IDs and state before retrying a spawn. |
| Input / Resize | Accept only the active lease. Coalesce successive sizes. Bound input and preserve its order for the target. |
| Frame / Snapshot request | Diffs identify their base frame. Discard a diff with a missing base and request a snapshot. Session revision and frame sequence are separate because PTY output can change without a layout mutation. |
| Detach / End / EOF | Detach or client EOF releases the lease. Explicit end initiates session shutdown and reports completion or outstanding jobs. |

Launch each child with a controlling PTY, correct initial window size, cwd and environment. Handle job control, EOF and child exit separately. Drain final output within a bounded deadline, record status and reap each owned child once. Explicit shell close targets the managed terminal job. Test foreground pipelines and background jobs. Document the boundary for descendants that deliberately leave the managed terminal session. If spawn fails after PTY allocation, close descriptors, reap any started child and leave the layout unchanged.

Live persistence comes from keeping the daemon running. Offer a per-user service launch path and test it after the last SSH login ends. Record service and login-manager settings alongside the result. Report an unsupported host configuration when logout terminates the user service. No privilege escalation belongs in normal startup.

Metadata reconstruction is a separate, opt-in feature after live reconnect works. Save versioned session metadata through a temporary file, flush, atomic rename and directory sync. Persist workspace membership, order, widths and presentation. Keep terminal contents, scrollback and environment variables out of the file. Command arguments may contain secrets, so omit them by default. On restart, explicit restore recreates empty structure. Any opt-in command template requires an explicit launch action. Report corrupt or newer schemas without overwriting the saved file.

## 10. Delivery sequence

Each gate produces something runnable. M0 and M1 may proceed with disposable adapters. Do not delay testing the two-level interaction until the terminal emulator is complete.

| Gate | Build in dependency order | Evidence required to advance |
|---|---|---|
| M0 · Backend feasibility | Execute the backend comparison. Test shell, editor, terminal queries, resize, clipboard policy and snapshot. | Decision note names the selected backend, tested revisions, failed cases and required glue. One real TUI survives hide and reveal. |
| M1 · Geometry prototype | Implement pure two-level layout and a small interactive fixture with fake grids. Add scrolling columns, vertical stacks, consume/expel, width presets, centering, tiled/focused presentation, zoom, restore, default theme and interruptible animations. | Walk the opening demo with fixture content. Save exact geometry for normal, narrow and resized terminals. Repeated focus changes preserve widths. Capture scrolling, insertion, stack and zoom transitions. |
| M2 · Persistent vertical slice | One daemon, one real PTY, one client. Add framing, snapshot, lease, detach, resize and process cleanup. | Kill the client and reconnect to the same shell PID and screen. Complete once over real SSH before building more UI. |
| M3 · Multiple real windows | Connect geometry to independent runtimes. Implement spawn, exit, close, keyboard focus, scrolling columns and stacked window heights, input modes, bounded frame scheduling and animated composition with one PTY resize per committed size change. | Neovim and a busy shell remain independently interactive. Closing either leaves the other usable. |
| M4 · Hierarchical workflow | Add workspace registry, visibility, atomic moves, workspace scrolling, presentation and both zoom scopes. Wire the CLI and prefix commands to one command implementation. | Pass the opening demo with real processes. Create 20 named workspaces, show an arbitrary subset, cycle, move and restore. Verify PID identity. |
| M5 · SSH and failure handling | Exercise abrupt loss, last logout, competing attach, startup races, queue bounds, malformed frames, resize storms and shutdown. | Record host policy and terminal profiles. Reattach shows current content and size. No stale client input reaches a PTY after takeover. |
| M6 · First release | Finish picker, palette, scrollback, theme variants, reduced motion, frame profiles, config validation, help, install instructions and compatibility notes. Run the acceptance matrix below. | A user on a fresh Linux host completes the walkthrough using the shipped help. Publish measured limits and known incompatibilities. |

The first end-to-end development target is M4. Optional disk reconstruction, templates, scratchpads, placement rules, tabbed column presentation, simultaneous viewers and compositor integration follow the first release. Keep one socket-based CLI available from M2 so later integrations can use the same command path.

## 11. Verification matrix

| Test | Procedure | Passing observation |
|---|---|---|
| Layout properties | Generate deterministic create, move, hide, exit, zoom and resize sequences, including empty parents. | Unique ownership, valid references, positive PTY sizes, no visible overlap and deterministic geometry. Retain failing seeds. |
| Motion interruption | Hold navigation, reverse direction mid-scroll, close an animating window, resize the outer terminal and detach during zoom. | Latest committed focus remains valid, timers stop when settled, no old frame restores deleted tiles and reconnect begins settled. |
| Animation sizing | Trace PTY resize calls during scrolling, zoom, stacking and width changes. | Scrolling produces zero PTY resizes. Each changed final allocation triggers one resize. Input remains responsive during motion. |
| TUI fidelity | Compare captured default and light themes at both fixture sizes. Repeat in reduced-motion, narrow and 16-color modes. | Focus is clear without color, application colors survive, titles are clipped safely and no stale cells or broken wide glyphs remain after motion. |
| Stable column widths | Spawn three columns, scroll between them, consume a window, expel it, cycle a width and maximize/restore a column. | Spawns and scrolling preserve existing widths. Stack operations preserve PIDs. Width changes affect the targeted column. |
| Identity on move | Record a shell PID and an unexported shell variable, move the window, rename its destination, query current workspace from the moved shell. | Same PID and variable. CLI target resolves to the new workspace. |
| Presentation vs focus | Show focused windows from two workspaces, switch input focus, cycle one workspace's selected window, restore tiled mode. | Exactly one input recipient. The other workspace's selection and inner ordering survive. |
| Zoom mutation | Zoom twice, delete or move a target through a separate CLI, change terminal dimensions, restore twice. | Each restore reaches a valid scope. New membership and physical dimensions apply. |
| Remote continuity | Record PID, variable, editor buffer and layout. Disconnect SSH abruptly, let a background command produce a marker, reattach at a different size. | Original processes, editor buffer, marker and view survive. PTY reports the newly allocated size. |
| Real applications | Run shell job control, Neovim, btop, nested SSH and OpenCode when available. Exercise alternate screen, paste, mouse, Unicode and terminal queries. | No stuck modes, doubled input, leaked control sequences or incorrect focus. Record app and terminal versions. |
| Overload and limits | Flood one visible and one hidden PTY, throttle a client, then resize and type in a quiet pane. Repeat with constrained descriptors and failed spawn. | Bounded queues and history, responsive quiet pane, recoverable rendering and no orphan tile or descriptor leak. |
| Cleanup and concurrency | Race two initial attaches, take over, close a foreground pipeline, end one of two sessions, then restart the daemon. | Single owner, stale lease rejected, owned jobs reaped, other session intact until daemon shutdown, no silent command replay. |
| Outer terminal recovery | Detach normally, deliver handled termination signals and force client loss. Start a fresh client. | Normal and handled exits restore terminal modes. Document recovery for uncatchable termination. New client starts from a clean snapshot. |

**Benchmark procedure.** Record hardware, host policy, outer terminal, transport and viewport. Measure idle CPU, resident memory per idle and busy window, bytes sent during sustained output, attach-to-first-frame time and p50/p95 key-to-visible-echo latency. Repeat at 80 × 24 and 160 × 48 with 1, 4 and 20 windows, including hidden windows and one noisy background job. Compare against a direct SSH shell on the same path. Establish release thresholds from M2 and M4 baselines. Regressions should be reproducible before changing the renderer or introducing more concurrency.

**Release boundary.** Ship when a fresh remote install passes the opening demo, last-logout test, PTY identity checks and two-terminal compatibility run, with measured resource behavior, a polished default TUI, interruptible tiling animations and documented limitations. Backend choice, TERM profile and numerical performance targets are deliberately evidence-gated. The Niri-style scrolling column layout is required. Commands, prefix bindings, outer workspace tiling policy and tiny-viewport fallback are proposed adaptations awaiting the prototype.
