/// A cubic bezier function like CSS `cubic-bezier`.
///
/// Builder:
///
/// https://cubic-bezier.com
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 {
    move |t: f32| {
        let one_t = 1.0 - t;
        let one_t2 = one_t * one_t;
        let t2 = t * t;
        let t3 = t2 * t;

        // The Bezier curve function for x and y, where x0 = 0, y0 = 0, x3 = 1, y3 = 1
        let _x = 3.0 * x1 * one_t2 * t + 3.0 * x2 * one_t * t2 + t3;
        let y = 3.0 * y1 * one_t2 * t + 3.0 * y2 * one_t * t2 + t3;

        y
    }
}

use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

/// Opt-in transitions. With no preference set the widget library keeps its
/// normal immediate rendering, including in applications other than DB Hero.
pub struct Motion(pub bool);
impl Global for Motion {}
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Motion>().is_some_and(|v| v.0)
}

/// Fade the surface, never the position of its click targets.
pub fn appear<E: IntoElement + Styled + 'static>(element: E, cx: &App) -> AnyElement {
    if !enabled(cx) {
        return element.into_any_element();
    }
    element
        .with_animation(
            "surface-enter",
            Animation::new(Duration::from_millis(125)),
            |el, t| el.opacity(1. - 0.45 * (1. - t).powi(3)),
        )
        .into_any_element()
}

pub(crate) struct Transition {
    from: f32,
    target: f32,
    changed: Instant,
}
impl Transition {
    pub(crate) fn new(on: bool) -> Self {
        let value = if on { 1. } else { 0. };
        Self {
            from: value,
            target: value,
            changed: Instant::now(),
        }
    }
    pub(crate) fn sample(&mut self, on: bool, w: &mut Window) -> f32 {
        let target = if on { 1. } else { 0. };
        let now = Instant::now();
        let value = self.value(now);
        if self.target != target {
            self.from = value;
            self.target = target;
            self.changed = now;
        }
        if (value - target).abs() > 0.002 {
            w.request_animation_frame();
            value
        } else {
            target
        }
    }
    fn value(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.changed).as_secs_f32() / 0.115).min(1.);
        self.target + (self.from - self.target) * (1. - t).powi(3)
    }
}

/// A non-blocking paint layer under the label. Only a hovered or fading
/// control requests frames. A reversal starts at the current shade.
pub fn hover_fill(color: Hsla, radius: Pixels, selected: bool) -> impl IntoElement {
    canvas(
        |bounds, w, cx| {
            let hit = w.insert_hitbox(bounds, HitboxBehavior::Normal);
            let state = enabled(cx).then(|| w.use_state(cx, |_, _| Transition::new(false)));
            (hit, state)
        },
        move |bounds, (hit, state), w, cx| {
            let on = selected || hit.is_hovered(w);
            let alpha = if let Some(state) = state {
                state.update(cx, |state, _| state.sample(on, w))
            } else if on {
                1.
            } else {
                0.
            };
            if alpha > 0.001 {
                w.paint_quad(fill(bounds, color.opacity(alpha)).corner_radii(radius));
            }
        },
    )
    .absolute()
    .inset_0()
}
