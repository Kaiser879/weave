# Weave capability implementation plan

## Scope

Add configurable actions, history search and text copy, a public automation interface,
program status and attention navigation, terminal popups, and layout recovery.
Keep existing disconnect survival, adaptive tiling, input routing, and image rendering working.

## M1. Configurable actions

Status: complete in the working tree.

- Define one action registry with stable names, labels, default keys, and typed operations.
- Use the registry for prefix bindings, the palette, help, and named CLI layout actions.
- Add a TOML `keybindings` table. Validate action names, key syntax, duplicate keys,
  and conflicts with the literal-prefix escape. An empty value unbinds an action.
- Generate displayed shortcuts from the effective bindings. Preserve existing defaults.
- Keep application input unchanged outside management mode. Client-only actions cannot
  be dispatched against another attachment through the noninteractive CLI.

Acceptance: remapped actions work through keyboard and palette; help shows actual bindings;
invalid configurations fail before raw mode; ordinary typing and doubled prefix remain intact.
Run unit, CLI, daemon, and real PTY interaction regressions.

All 55 Rust tests passed, including Fish and Neovim. Formatting, Clippy, and the
local PTY checks in `verify_keybindings.py`, `verify_terminal.py`, and
`capture_showcase.py` passed. These cover custom prefixes, unbinding, palette
dispatch, help at narrow and wide sizes, application input, and reconnect.

## M2. History search and text copy

Status: complete.

Logical lines are identified by their start offsets in an immutable snapshot.
The client reflows display rows independently. On source exit it retains the
selection in its local buffer and restores live input.

- Expose bounded history through stable line identifiers and logical text coordinates.
- Add search, match navigation, selection, and Unicode-aware extraction across soft wraps.
- Keep selection separate from process input and preserve the daemon read-only guard.
- Copy through the attached client. Remote clipboard writes require explicit user action;
  child OSC 52 requests remain denied by default.

Acceptance: exact Unicode extraction; correct soft-wrap handling; selection remains valid
through output, resize, source exit, and history eviction. Cover clipboard-unavailable fallback.

The 59 Rust tests and the isolated history PTY check passed. The PTY captures
the exact OSC 52 bytes without touching the desktop clipboard and checks the
local fallback after resize, history eviction, and source exit.

## M3. Public read/send/wait/events interface

Status: complete.

The protocol is version 3 with typed read, targeted send, wait, subscribe, cancel
and unsubscribe requests, sequenced output/exit events in a bounded per-session
ring, bounded subscriber queues with gap reporting, and a stable error-code schema.
Read and send resolve a session without acquiring the interactive attachment.

- Extend the existing authenticated Unix socket with typed read, targeted send, wait,
  and event subscriptions. Add script-friendly JSON CLI commands.
- Permit concurrent readers without stealing the interactive lease.
- Include sequence numbers, bounded subscriber queues, gap reporting, timeouts,
  cancellation, and a stable error schema.
- Give send operations explicit target and submission semantics; do not implicitly execute text.

Acceptance: an external client can inspect an attached pane, send to a specified target,
wait for output, and resume an event subscription. Slow readers cannot stall PTYs.

The 60 Rust tests and the isolated API script (`scripts/verify_api.py`, 37 checks)
passed. The script covers read while attached, targeted submit semantics, wait
timeout and cancellation, subscription resume, slow-subscriber gap reporting and
the JSON CLI commands.

## M4. Program status and attention navigation

Status: complete.

Process lifecycle, explicit status labels, and attention reports are separate window
state. Reports are available through CLI and JSON management commands, using the
invoking window environment for shell integration. The sidebar shows attention and
status indicators; configurable actions cycle attention and acknowledge explicitly.
Exit events carry the window ID, status or error, and PID.

- Separate process lifecycle from attention state.
- Support explicit status and attention reports through the CLI/API, with optional shell integration.
- Add sidebar indicators and configurable next/previous attention actions.
- Acknowledge attention explicitly. Silence alone does not imply completion.

Acceptance: a background pane requests attention, becomes discoverable, and clears its
indicator on acknowledgement. Exit and failure events carry accurate process identity.

The isolated `verify_attention.py` check and Rust suite cover reporting, sidebar
indicators, navigation, acknowledgement, status clearing, validation errors, and
exit-event process identity.

## M5. Terminal popups

Status: complete. Depends on phases 1 and 3.

- Add daemon-owned popup PTYs with floating geometry, separate from normal tiling membership.
- Reuse terminal rendering, input guards, images, and process cleanup.
- Restore the previous focus on dismissal. Define transient and persistent popup lifetimes.

Acceptance: opening a popup does not resize tiled applications. Verify keyboard, mouse,
paste, image clipping, narrow views, resize, process exit, detach, and focus restoration.

Popups are daemon-owned floating PTYs addressed by stable `tN` IDs but excluded from
tiling membership, sidebar rows, layout recovery and `window list`. Geometry accepts
cells or percentages and clamps to the content area. The renderer reuses terminal
frames, cursor/mode propagation, mouse regions, paste routing, copy-mode guards,
history and image clipping. Transient popups dismiss on process exit; persistent
popups retain their final frame and exit status until explicit dismissal. Focus
restores to the previous popup or tiled window, and popups survive detach/reattach.
The isolated `verify_popups.py` script covers 25 checks for these behaviors, including
exit-event process identity and unchanged tiled sizes.

## M6. Layout recovery

Status: complete. Graceful shutdown saves the layout. Only managed shells can opt into restart.

- Store argv, cwd, explicitly allowed environment fields, and restart policy with each launch.
- Persist versioned layout snapshots with atomic replacement and bounded validation.
- Restore workspaces, membership, stacks, widths, focus, and hidden windows.
- Exclude live handles, attachment leases, transient overlays, and secrets from snapshots.
- Default to empty recoverable slots for arbitrary commands. Relaunch requires an explicit policy.

Acceptance: graceful restart restores the layout; corrupted snapshots fail safely; no
arbitrary command replay occurs; interrupted writes preserve the last valid snapshot.

Layout recovery does not restore process memory. Keeping applications alive across daemon
restart requires a separate PTY supervisor and is an additional architecture decision.

## Delivery rules

Complete and verify one phase before beginning the next. Keep changes reviewable and runnable.
Each phase ends with tests for its observable behavior plus existing disconnect, resize,
input, and process-identity regressions. Use isolated sockets and temporary jobs.
Do not terminate active user sessions to activate a development build.
