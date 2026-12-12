use crate::layout::{self, Chrome, Layout};
use crate::model::{Action, Model, Presentation, Scope, Width};
use crate::render;

fn single_workspace() -> Model {
    let mut model = Model::demo();
    model.workspaces.truncate(1);
    model.shown.truncate(1);
    model.workspaces[0].width = Width::Fraction(1, 1);
    model
}

fn compute(model: &mut Model, width: u16, height: u16) -> Layout {
    layout::compute(model, width, height, Chrome::Minimal, false)
}

#[test]
fn exact_minimal_geometry_and_stable_widths() {
    let mut model = single_workspace();
    let first = compute(&mut model, 100, 25);
    assert_eq!(first.tiles[0].rect, layout::Rect::new(0, 1, 49, 24));
    assert_eq!(first.tiles[1].rect, layout::Rect::new(50, 1, 49, 24));
    let original_ids: Vec<_> = first.tiles.iter().map(|t| t.window).collect();
    model.apply(Action::Column(1), 24).unwrap();
    model.apply(Action::Spawn, 24).unwrap();
    model
        .apply(Action::SetWidth(Width::Fraction(1, 2)), 24)
        .unwrap();
    let three = compute(&mut model, 100, 25);
    assert_eq!(model.workspaces[0].offset, 49);
    for (tile, logical_x) in three.tiles.iter().zip([0, 50, 100]) {
        assert_eq!(tile.rect.width, 49);
        assert_eq!(tile.rect.x + model.workspaces[0].offset, logical_x);
        assert_eq!(tile.rect.height, 24);
    }
    assert_eq!(three.tiles[0].window, original_ids[0]);
    assert_eq!(three.tiles[1].window, original_ids[1]);
    model.apply(Action::Column(-1), 24).unwrap();
    model.apply(Action::Column(-1), 24).unwrap();
    let returned = compute(&mut model, 100, 25);
    assert_eq!(returned.tiles[0].rect, first.tiles[0].rect);
    assert_eq!(returned.tiles[1].rect, first.tiles[1].rect);
}

#[test]
fn consume_expel_and_maximize_keep_window_identity() {
    let mut model = single_workspace();
    let initial = compute(&mut model, 100, 25);
    let ids: Vec<_> = initial.tiles.iter().map(|t| t.window).collect();
    model.apply(Action::Consume, 24).unwrap();
    let stacked = compute(&mut model, 100, 25);
    assert_eq!(stacked.tiles[0].rect, layout::Rect::new(0, 1, 49, 12));
    assert_eq!(stacked.tiles[1].rect, layout::Rect::new(0, 14, 49, 11));
    assert_eq!(model.focused_window(), Some(ids[0]));
    model.apply(Action::Maximize, 24).unwrap();
    let full = compute(&mut model, 100, 25);
    assert!(full.tiles.iter().all(|t| t.rect.width == 100));
    assert_eq!(full.tiles[0].rect.height, 12);
    model.apply(Action::Maximize, 24).unwrap();
    model.apply(Action::Expel, 24).unwrap();
    let expelled = compute(&mut model, 100, 25);
    assert!(
        expelled
            .tiles
            .iter()
            .all(|t| t.rect.width == 49 && t.rect.height == 24)
    );
    for id in ids {
        assert!(expelled.tiles.iter().any(|t| t.window == id));
    }
    assert_eq!(model.workspaces[0].columns.len(), 2);
}

#[test]
fn outer_and_inner_widths_and_default_frames_are_exact() {
    let mut model = Model::demo();
    let minimal = compute(&mut model, 100, 25);
    assert_eq!(minimal.workspaces[0].rect.width, 49);
    assert_eq!(minimal.workspaces[1].rect.x, 50);
    assert!(minimal.tiles.iter().all(|tile| tile.rect.width == 24));
    let framed = layout::compute(&mut model, 100, 25, Chrome::Framed, false);
    assert_eq!(
        Chrome::Framed.content(framed.tiles[0].rect),
        layout::Rect::new(1, 2, 22, 22)
    );
}

#[test]
fn weighted_rounding_is_deterministic() {
    assert_eq!(layout::heights(&[1, 1], 24, 3), vec![12, 11]);
    assert_eq!(layout::heights(&[1, 2], 24, 3), vec![9, 14]);
    assert_eq!(layout::heights(&[1, 1], 3, 3), vec![3, 3]);
}

#[test]
fn stack_height_weights_follow_windows_through_reorder_and_expel() {
    let mut model = single_workspace();
    model.apply(Action::Consume, 24).unwrap();
    let selected = model.focused_window().unwrap();
    model.apply(Action::Height(1), 24).unwrap();
    let resized = compute(&mut model, 100, 25);
    assert!(resized.tiles[0].rect.height > resized.tiles[1].rect.height);
    model.apply(Action::MoveWindow(1), 24).unwrap();
    model.apply(Action::Expel, 24).unwrap();
    let window = model.workspaces[0]
        .columns
        .iter()
        .flat_map(|column| &column.windows)
        .find(|window| window.id == selected)
        .unwrap();
    assert_eq!(window.weight, 2);
    model.validate().unwrap();
}

#[test]
fn tiny_terminal_scrolls_stacks_without_zero_content_sizes() {
    let mut model = single_workspace();
    model.apply(Action::Consume, 24).unwrap();
    model.apply(Action::Window(1), 24).unwrap();
    let tiny = layout::compute(&mut model, 8, 4, Chrome::Framed, false);
    assert!(tiny.tiles.iter().all(|t| {
        let content = Chrome::Framed.content(t.rect);
        content.width > 0 && content.height >= 3
    }));
    assert!(model.workspaces[0].columns[0].vertical_offset > 0);
    let focused = tiny
        .tiles
        .iter()
        .find(|t| Some(t.window) == model.focused_window())
        .unwrap();
    assert_eq!(focused.rect.y, 1);
}

#[test]
fn center_allows_end_padding_and_fixed_width_survives_parent_resize() {
    let mut model = single_workspace();
    model.apply(Action::Center, 24).unwrap();
    let centered = compute(&mut model, 100, 25);
    assert_eq!(centered.tiles[0].rect.x, 25);
    model.apply(Action::SetWidth(Width::Cells(80)), 24).unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[0].rect.width, 80);
    assert_eq!(compute(&mut model, 160, 48).tiles[0].rect.width, 80);
    assert_eq!(layout::reveal(100, 120, 80, 0, false), 100);
}

#[test]
fn presentations_are_independent_and_zoom_restores_current_membership() {
    let mut model = Model::demo();
    model.apply(Action::Workspace(1), 24).unwrap();
    model.apply(Action::Present, 24).unwrap();
    let mixed = compute(&mut model, 100, 25);
    assert_eq!(mixed.tiles.len(), 3);
    assert_eq!(model.workspaces[0].presentation, Presentation::Tiled);
    model.apply(Action::ZoomWorkspace, 24).unwrap();
    let zoom = compute(&mut model, 100, 25);
    assert_eq!(zoom.tiles.len(), 2);
    assert_eq!(zoom.workspaces[0].rect.width, 100);
    model.apply(Action::ZoomWindow, 24).unwrap();
    assert_eq!(compute(&mut model, 80, 24).tiles.len(), 1);
    model.apply(Action::Close, 24).unwrap();
    model.apply(Action::Restore, 24).unwrap();
    model.validate().unwrap();
    assert!(matches!(model.scope, Scope::Workspace(_)));
    model.apply(Action::Restore, 24).unwrap();
    let restored = compute(&mut model, 80, 24);
    assert_eq!(restored.tiles.len(), 3);
    assert_eq!(model.scope, Scope::Overview);
}

#[test]
fn empty_view_can_be_managed_and_hidden_workspace_keeps_its_windows() {
    let mut model = Model::demo();
    let ids: Vec<_> = model
        .workspaces
        .iter()
        .flat_map(|w| {
            w.columns
                .iter()
                .flat_map(|c| c.windows.iter().map(|w| w.id))
        })
        .collect();
    model.apply(Action::HideWorkspace, 24).unwrap();
    model.apply(Action::HideWorkspace, 24).unwrap();
    assert!(compute(&mut model, 80, 24).tiles.is_empty());
    assert!(model.focused.is_none());
    model.apply(Action::ShowAll, 24).unwrap();
    let revealed = compute(&mut model, 80, 24);
    assert_eq!(revealed.tiles.len(), ids.len());
    assert!(revealed.tiles.iter().all(|t| ids.contains(&t.window)));
}

#[test]
fn rejected_consume_is_atomic() {
    let mut model = single_workspace();
    let before = format!("{model:?}");
    assert!(model.apply(Action::Consume, 3).is_err());
    assert_eq!(format!("{model:?}"), before);
}

#[test]
fn expelling_a_single_window_is_a_noop() {
    let mut model = single_workspace();
    let before = format!("{model:?}");
    model.apply(Action::Expel, 24).unwrap();
    assert_eq!(format!("{model:?}"), before);
}

#[test]
fn zoom_restore_recovers_focus_when_the_saved_window_still_exists() {
    let mut model = single_workspace();
    let original = model.focused_window();
    model.apply(Action::ZoomWorkspace, 24).unwrap();
    model.apply(Action::Column(1), 24).unwrap();
    assert_ne!(model.focused_window(), original);
    model.apply(Action::Restore, 24).unwrap();
    assert_eq!(model.focused_window(), original);
    model.apply(Action::ZoomWorkspace, 24).unwrap();
    model.apply(Action::Close, 24).unwrap();
    model.apply(Action::Restore, 24).unwrap();
    assert_ne!(model.focused_window(), original);
    model.validate().unwrap();
}

#[test]
fn scripted_mutations_preserve_invariants_at_normal_and_tiny_sizes() {
    let actions = [
        Action::Spawn,
        Action::Close,
        Action::Column(-1),
        Action::Column(1),
        Action::Window(-1),
        Action::Window(1),
        Action::Workspace(1),
        Action::Workspace(-1),
        Action::Consume,
        Action::Expel,
        Action::CycleWidth,
        Action::Maximize,
        Action::Center,
        Action::ZoomWindow,
        Action::ZoomWorkspace,
        Action::Restore,
        Action::Present,
        Action::HideWorkspace,
        Action::ShowAll,
        Action::MoveColumn(-1),
        Action::MoveColumn(1),
        Action::MoveWindow(-1),
        Action::MoveWindow(1),
    ];
    for seed in [1u64, 19, 887] {
        let mut random = seed;
        let mut model = Model::demo();
        for step in 0..400 {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            let action = actions[(random >> 32) as usize % actions.len()];
            let _ = model.apply(action, 24);
            model
                .validate()
                .unwrap_or_else(|error| panic!("seed={seed} step={step}: {error}"));
            let (width, height) = [(100, 25), (80, 24), (160, 48), (12, 5), (1, 1)][step % 5];
            let layout = layout::compute(&mut model, width, height, Chrome::Framed, false);
            for tile in &layout.tiles {
                let content = Chrome::Framed.content(tile.rect);
                assert!(
                    content.width > 0 && content.height > 0,
                    "seed={seed} step={step}"
                );
            }
            for (index, tile) in layout.tiles.iter().enumerate() {
                let visible = tile.rect.intersection(tile.clip);
                for other in layout.tiles.iter().skip(index + 1) {
                    let overlap = visible.intersection(other.rect.intersection(other.clip));
                    assert!(
                        overlap.width == 0 || overlap.height == 0,
                        "seed={seed} step={step}"
                    );
                }
            }
            let frame = render::compose(&model, &layout, &layout.tiles, true, None, "");
            assert!(frame.plain().is_ascii());
            assert_eq!(frame.cells.len(), usize::from(width) * usize::from(height));
        }
    }
}

#[test]
fn untrusted_actions_cannot_divide_by_zero_or_overflow_navigation() {
    let mut model = Model::demo();
    for action in [
        Action::SetWidth(Width::Fraction(1, 0)),
        Action::WorkspaceWidth(Width::Fraction(0, 0)),
        Action::SetWidth(Width::Cells(u16::MAX)),
        Action::Column(i32::MAX),
        Action::Window(i32::MIN),
        Action::Height(i32::MAX),
    ] {
        let before = format!("{model:?}");
        assert!(model.apply(action, 24).is_err());
        assert_eq!(before, format!("{model:?}"));
    }
}

fn automatic_workspace() -> Model {
    let mut model = single_workspace();
    model.workspaces[0].columns.truncate(1);
    model.workspaces[0].width = Width::Auto;
    model.workspaces[0].columns[0].width = Width::Auto;
    model
}

#[test]
fn automatic_columns_fill_then_share_and_reclaim_the_viewport() {
    let mut model = automatic_workspace();
    let original = model.focused_window().unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[0].rect.width, 100);
    model.apply(Action::Spawn, 24).unwrap();
    let two = compute(&mut model, 100, 25);
    assert_eq!(two.tiles[0].rect, layout::Rect::new(0, 1, 50, 24));
    assert_eq!(two.tiles[1].rect, layout::Rect::new(51, 1, 49, 24));
    model.apply(Action::Spawn, 24).unwrap();
    let three = compute(&mut model, 100, 25);
    assert_eq!(
        three.tiles.iter().map(|t| t.rect.width).collect::<Vec<_>>(),
        vec![33, 33, 32]
    );
    assert_eq!(model.workspaces[0].offset, 0);
    // A narrow view scrolls at the minimum width, then expanding clears stale offsets.
    compute(&mut model, 20, 25);
    assert!(model.workspaces[0].offset > 0);
    let expanded = compute(&mut model, 160, 48);
    assert_eq!(model.workspaces[0].offset, 0);
    assert_eq!(
        expanded.tiles.last().unwrap().rect.x + expanded.tiles.last().unwrap().rect.width,
        160
    );
    model.apply(Action::Close, 24).unwrap();
    model.apply(Action::Close, 24).unwrap();
    let single = compute(&mut model, 100, 25);
    assert_eq!(single.tiles[0].window, original);
    assert_eq!(single.tiles[0].rect, layout::Rect::new(0, 1, 100, 24));
}

#[test]
fn automatic_widths_respect_overrides_and_resume_after_maximize() {
    let mut model = automatic_workspace();
    model.apply(Action::Spawn, 24).unwrap();
    model.apply(Action::SetWidth(Width::Cells(30)), 24).unwrap();
    let manual = compute(&mut model, 100, 25);
    assert_eq!(manual.tiles[0].rect.width, 69);
    assert_eq!(manual.tiles[1].rect.width, 30);
    assert_eq!(compute(&mut model, 160, 48).tiles[1].rect.width, 30);
    model.apply(Action::SetWidth(Width::Auto), 24).unwrap();
    model.apply(Action::Maximize, 24).unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[1].rect.width, 100);
    model.apply(Action::Maximize, 24).unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[1].rect.width, 49);
    model.apply(Action::Column(-1), 24).unwrap();
    model.apply(Action::Consume, 24).unwrap();
    let stacked = compute(&mut model, 100, 25);
    assert!(stacked.tiles.iter().all(|t| t.rect.width == 100));
    assert_eq!(
        stacked.tiles.iter().map(|t| t.rect.height).sum::<i32>() + 1,
        24
    );
    model.apply(Action::Expel, 24).unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[1].rect.width, 49);
}

#[test]
fn automatic_workspaces_share_only_the_displayed_set() {
    let mut model = Model::demo();
    for workspace in &mut model.workspaces {
        workspace.width = Width::Auto;
        workspace.columns.truncate(1);
        workspace.columns[0].width = Width::Auto;
    }
    let shared = compute(&mut model, 100, 25);
    assert_eq!(shared.workspaces[0].rect.width, 50);
    assert_eq!(shared.workspaces[1].rect, layout::Rect::new(51, 1, 49, 24));
    model.apply(Action::HideWorkspace, 24).unwrap();
    assert_eq!(compute(&mut model, 100, 25).tiles[0].rect.width, 100);
    model.apply(Action::ShowAll, 24).unwrap();
    let restored = compute(&mut model, 100, 25);
    assert_eq!(
        restored.tiles.iter().map(|t| t.rect.width).sum::<i32>() + 1,
        100
    );
}
