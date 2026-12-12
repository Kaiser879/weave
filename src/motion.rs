use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::layout::{Layout, Rect, Tile};
use crate::model::WindowId;

#[derive(Clone)]
struct Transition {
    from: Tile,
    to: Tile,
}

pub struct Motion {
    transitions: BTreeMap<WindowId, Transition>,
    presented: Vec<Tile>,
    started: Instant,
    duration: Duration,
    pub reduced: bool,
    pub transition_duration: Duration,
}

impl Motion {
    pub fn new(reduced: bool) -> Self {
        Self {
            transitions: BTreeMap::new(),
            presented: Vec::new(),
            started: Instant::now(),
            duration: Duration::ZERO,
            reduced,
            transition_duration: Duration::from_millis(180),
        }
    }

    pub fn retarget(&mut self, layout: &Layout, now: Instant, snap: bool) {
        let old: BTreeMap<_, _> = self
            .presented
            .iter()
            .cloned()
            .map(|tile| (tile.window, tile))
            .collect();
        self.transitions = layout
            .tiles
            .iter()
            .map(|tile| {
                let from = old.get(&tile.window).cloned().unwrap_or_else(|| {
                    let mut start = tile.clone();
                    let inset = (tile.rect.width / 10).max(1);
                    start.rect.x += inset;
                    start.rect.y += 2;
                    start.rect.width = (tile.rect.width - inset * 2).max(1);
                    start.rect.height = (tile.rect.height - 2).max(1);
                    start
                });
                (
                    tile.window,
                    Transition {
                        from,
                        to: tile.clone(),
                    },
                )
            })
            .collect();
        self.started = now;
        self.duration = if snap || self.reduced {
            Duration::ZERO
        } else {
            self.transition_duration
        };
    }

    pub fn active(&self, now: Instant) -> bool {
        !self.reduced && now.saturating_duration_since(self.started) < self.duration
    }

    pub fn sample(&self, now: Instant) -> Vec<Tile> {
        let t = if self.duration.is_zero() || self.reduced {
            1.0
        } else {
            (now.saturating_duration_since(self.started).as_secs_f64()
                / self.duration.as_secs_f64())
            .min(1.0)
        };
        // Critically damped spring, normalized to settle at the exact final cell.
        let spring = |v: f64| 1.0 - (1.0 + 7.0 * v) * (-7.0 * v).exp();
        let eased = spring(t) / spring(1.0);
        self.transitions
            .values()
            .map(|transition| {
                let mut tile = transition.to.clone();
                tile.rect = interpolate(transition.from.rect, tile.rect, eased);
                tile.clip = interpolate(transition.from.clip, tile.clip, eased);
                tile
            })
            .collect()
    }

    pub fn emphasis(&self, now: Instant) -> f64 {
        if !self.active(now) || self.duration.is_zero() {
            return 0.0;
        }
        (1.0 - now.saturating_duration_since(self.started).as_secs_f64()
            / self.duration.as_secs_f64())
        .max(0.0)
    }

    pub fn present(&mut self, now: Instant) -> Vec<Tile> {
        self.presented = self.sample(now);
        self.presented.clone()
    }
}

fn interpolate(from: Rect, to: Rect, t: f64) -> Rect {
    let edge = |a: i32, b: i32| (f64::from(a) + f64::from(b - a) * t).round() as i32;
    let x = edge(from.x, to.x);
    let y = edge(from.y, to.y);
    Rect::new(
        x,
        y,
        edge(from.x + from.width, to.x + to.width) - x,
        edge(from.y + from.height, to.y + to.height) - y,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        layout::{self, Chrome},
        model::{Action, Model},
    };

    #[test]
    fn interruption_starts_at_current_geometry_and_resize_snaps() {
        let mut model = Model::demo();
        let now = Instant::now();
        let mut motion = Motion::new(false);
        let first = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&first, now, true);
        motion.present(now);
        model.apply(Action::Spawn, 24).unwrap();
        let next = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&next, now, false);
        let midway = now + Duration::from_millis(70);
        let presented = motion.present(midway);
        model.apply(Action::Column(-1), 24).unwrap();
        let reverse = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&reverse, midway, false);
        for tile in motion.sample(midway) {
            assert_eq!(
                tile.rect,
                presented
                    .iter()
                    .find(|old| old.window == tile.window)
                    .unwrap()
                    .rect
            );
        }
        motion.retarget(&reverse, midway, true);
        assert!(!motion.active(midway));
        assert_eq!(motion.sample(midway)[0].rect, reverse.tiles[0].rect);
    }

    #[test]
    fn closed_tiles_never_return_and_timers_settle() {
        let mut model = Model::demo();
        let now = Instant::now();
        let mut motion = Motion::new(false);
        let first = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&first, now, true);
        motion.present(now);
        model.apply(Action::Spawn, 24).unwrap();
        let spawned = model.focused_window().unwrap();
        let opening = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&opening, now, false);
        let midway = now + Duration::from_millis(50);
        motion.present(midway);
        model.apply(Action::Close, 24).unwrap();
        let closed = layout::compute(&mut model, 100, 25, Chrome::Minimal, false);
        motion.retarget(&closed, midway, false);
        for elapsed in [0, 30, 90, 180, 300] {
            let time = midway + Duration::from_millis(elapsed);
            assert!(
                motion
                    .sample(time)
                    .iter()
                    .all(|tile| tile.window != spawned)
            );
        }
        assert!(!motion.active(midway + Duration::from_millis(180)));
        motion.reduced = true;
        motion.retarget(&closed, midway, false);
        assert!(!motion.active(midway));
        for tile in motion.sample(midway) {
            assert_eq!(
                tile.rect,
                closed
                    .tiles
                    .iter()
                    .find(|end| end.window == tile.window)
                    .unwrap()
                    .rect
            );
        }
    }
}
