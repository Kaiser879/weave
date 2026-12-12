# M1 terminal captures

These images come from the real prototype's PTY output, parsed into terminal
cells and rasterized with a monospace font. All application content is fixture
data. The images are not desktop screenshots.

## Reference screens

- [Charcoal, 160×48, tiled](charcoal-160x48-tiled.png)
- [Charcoal, 80×24, mixed presentations](charcoal-80x24-mixed.png)
- [Light, 160×48, tiled](light-160x48-tiled.png)
- [Light, 80×24, mixed presentations](light-80x24-mixed.png)
- [Focused editor](charcoal-160x48-editor.png)
- [Vertical stack](interactions-stack.png)
- [Workspace picker](interactions-picker.png)
- [Empty workspace with workspace focus](empty-workspace-focused.png)
- [Empty displayed set](interactions-empty.png)
- [Narrow terminal](interactions-narrow.png)
- [Reduced motion and ASCII](reduced-ascii-settled.png)

Each captured screen has a `.txt` cell dump and a `.tsv` geometry file with
the same base name.

## Motion recordings

`interactions.cast` records insertion, interrupted scrolling, stacking, height
changes, expel, reorder, width changes, centering, nested zoom and restoration,
close during motion, and terminal resize.

`charcoal-80x24.cast`, `charcoal-160x48.cast`, and their light-theme equivalents
record mixed presentations and editor zoom. `reduced-ascii.cast` records the
snap-to-target profile. `empty-workspace.cast` records closing the final window
and creating a new one.

Open the `.cast` files with an asciicast v2 player.

## Exact geometry fixtures

- `minimal-three-columns.tsv` records 49-cell columns at screen x = -49, 1, 51,
  with inner scroll offset 49. Their logical strip x positions are 0, 50, 100.
- `minimal-100x25.tsv` records both workspace tiles and their inner columns.
- `framed-80x24.tsv` and `framed-160x48.tsv` record the default frame budget.
- `resize-history.tsv` records stack, expel, zoom, resize, and restore history.

Repeat the captures with [the capture driver](../../scripts/capture_prototype.py).
The [M1 walkthrough](../m1-prototype.md) documents dependencies and commands.
