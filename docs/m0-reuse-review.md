# M0 reuse review: Herdr, dvtm, Zellij

Reviewed on 2026-12-10 with GitHub's public API and raw source URLs. The test
for a reuse boundary is narrower than "could this project be forked": a
candidate needs a public component that Weave can depend on or vendor without
copying its whole server, protocol, or application shell.

## Summary

| Candidate | Revision | License | Public boundary | Adapter |
|---|---|---|---|---|
| Herdr | `fc0f99a5c54e40e60270c4f91c20ebaef03bb924` | Apache-2.0 | No library crate; private binary modules and a `publish = false` FFI wrapper around a patched, vendored libghostty-vt | Not compiled |
| dvtm | `7bcf43f8dbd5c4a67ec573a1248114caa75fa3c2` | MIT/X Consortium | C `Vt` API coupled to ncurses `WINDOW*`; text-only content dump | Not compiled |
| Zellij | `34193e2753feaa30971fa67b1953683d7bf83788` | MIT | `zellij-server` owns its own grid; `zellij-terminal` is a GUI client; no reusable emulator crate | Not compiled |

No adapter was compiled because none of the candidates exposed a concrete
component boundary that would be smaller than the native backend already
selected. The native runtime already uses the same kind of emulator component
that these projects use internally.

## Herdr

- Repository: <https://github.com/herdrdev/herdr>
- Pinned commit: <https://github.com/herdrdev/herdr/commit/fc0f99a5c54e40e60270c4f91c20ebaef03bb924>
  (`master`, 2026-12-05, "docs: publish preview documentation")
- License: Apache-2.0, <https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/LICENSE>
- Package: `herdr` 0.9.5, a binary crate with private modules such as
  `src/layout.rs`, `src/pane.rs`, `src/pty/`, and `src/terminal/runtime.rs`.
- Bundled component: `crates/ghostty-vt`, version `0.0.0`,
  `publish = false`, Apache-2.0. It is a Rust FFI binding to a vendored
  `libghostty-vt` at source commit `44f2a44df7e8c4a0c6df3f7d872ef3d7ead88e51`
  (MIT, Ghostty contributors), with local patches documented in
  `vendor/libghostty-vt.patches.md`.
- Related PTY detail: Herdr patches crates.io's `portable-pty` with
  `[patch.crates-io] portable-pty = { path = "vendor/portable-pty" }`, so its
  process behavior is not stock `portable-pty` 0.9.0.

Reuse boundary: none that is both public and stable. `ghostty-vt` is a
workspace-private binding whose build expects Herdr's vendored native library
and patch set. Depending on it would mean vendoring that crate and the native
library, not calling a maintained public API.

## dvtm

- Repository: <https://github.com/martanne/dvtm>
- Pinned commit: <https://github.com/martanne/dvtm/commit/7bcf43f8dbd5c4a67ec573a1248114caa75fa3c2>
  (`master`, 2021-03-06, "Remove Travis CI configuration"; the repository's
  latest push is 2024-05-18 on another branch)
- License: MIT/X Consortium, <https://github.com/martanne/dvtm/blob/7bcf43f8dbd5c4a67ec573a1248114caa75fa3c2/LICENSE>
- Public API in `vt.h`: `vt_create`, `vt_resize`, `vt_process`, `vt_write`,
  `vt_draw(Vt*, WINDOW*, int, int)`, `vt_content_get`, `vt_cursor_visible`.
- The renderer is ncurses-coupled: the only draw target is a `WINDOW*`, and the
  content getter returns a text string with an optional color flag. There is no
  structured per-cell or mode accessor suitable for a Rust compositor.

Reuse boundary: not concrete for Weave. It would require an FFI shim plus
ncurses, and would still not expose the structured cells that the native path
already produces.

## Zellij

- Repository: <https://github.com/zellij-org/zellij>
- Pinned commit: <https://github.com/zellij-org/zellij/commit/34193e2753feaa30971fa67b1953683d7bf83788>
  (`main`, 2026-12-10, "upgrade glow, manpage generator, license all the things")
- License: MIT, <https://github.com/zellij-org/zellij/blob/34193e2753feaa30971fa67b1953683d7bf83788/LICENSE.md>
- `zellij-server/src/panes/grid.rs` is Zellij's own grid implementation;
  `zellij-server/src/panes/terminal_pane.rs` wraps it in `TerminalPane` and
  drives rendering through Zellij's protocol and plugin architecture.
- `zellij-terminal/src/lib.rs` is a native GUI client (`run(TerminalArgs,
  CliArgs)`), not an emulator library.
- The workspace declares `alacritty_terminal = { version = "0.26",
  default-features = false }` in `Cargo.toml`; this matches the emulator Weave
  tested, not a Zellij-provided abstraction over it.

Reuse boundary: no small component. Embedding `zellij-server` would mean
adopting its server, protocol, plugins, and session model rather than borrowing
a screen component. That is a different product architecture, not a backend
adapter for M0.

## Consequence

The native PTY plus `alacritty_terminal` path is the smallest implementation
that demonstrates the required ownership: one process and one emulator per
runtime, independent screens, and a copied frame for composition. Adding a
candidate adapter now would create maintenance surface without passing more M0
fixtures.
