//! DB Hero addition. Animate only the paint coordinates of an opted-in input.
use gpui::{Pixels, Point, px};
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy)]
struct Motion {
    from: Point<Pixels>,
    to: Point<Pixels>,
    scroll: Point<Pixels>,
    moved: Instant,
    alpha: f32,
    visible: bool,
    blinked: Instant,
}

impl Motion {
    fn frame(self, now: Instant) -> (Point<Pixels>, f32, bool) {
        let t = (now.duration_since(self.moved).as_secs_f32() / 0.075).min(1.);
        let f = (now.duration_since(self.blinked).as_secs_f32() / 0.160).min(1.);
        let ease = 1. - (1. - t).powi(3);
        let position = if t >= 1. {
            self.to
        } else {
            self.from + (self.to - self.from) * ease
        };
        let target = if self.visible { 1. } else { 0. };
        let alpha = self.alpha + (target - self.alpha) * f * f * (3. - 2. * f);
        (
            position,
            alpha,
            (self.from != self.to && t < 1.) || (self.alpha != target && f < 1.),
        )
    }
}

#[derive(Default)]
pub(super) struct Caret(Cell<Option<Motion>>);

impl Caret {
    pub fn reset(&self) {
        self.0.set(None);
    }

    pub fn sample(
        &self,
        to: Point<Pixels>,
        scroll: Point<Pixels>,
        visible: bool,
        now: Instant,
    ) -> (Point<Pixels>, f32, bool) {
        let mut state = self.0.get().unwrap_or(Motion {
            from: to,
            to,
            scroll,
            moved: now,
            alpha: 1.,
            visible,
            blinked: now,
        });
        let (position, alpha, _) = state.frame(now);
        if state.to != to || state.scroll != scroll {
            // Snap on scrolling or long jumps, rather than crossing unrelated text.
            let delta = to - position;
            state.from =
                if state.scroll != scroll || delta.x.abs() > px(360.) || delta.y.abs() > px(85.) {
                    to
                } else {
                    position
                };
            state.to = to;
            state.scroll = scroll;
            state.moved = now;
            state.alpha = 1.;
            state.visible = visible;
            state.blinked = now;
        } else if state.visible != visible {
            state.alpha = alpha;
            state.visible = visible;
            state.blinked = now;
        }
        self.0.set(Some(state));
        state.frame(now)
    }
}
