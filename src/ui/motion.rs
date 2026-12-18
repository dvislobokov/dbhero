//! Motion for in-window dialogs. An action releases its model and focus immediately.
//! Only the outgoing presentation can survive for the last few frames.
use gpui::{prelude::*, *};
use gpui_component::animation::{Motion, enabled};
use std::time::{Duration, Instant};

const ENTER: Duration = Duration::from_millis(175);
const EXIT: Duration = Duration::from_millis(130);

pub(crate) fn set_enabled(on: bool, cx: &mut App) {
    if cx
        .try_global::<Motion>()
        .is_none_or(|motion| motion.0 != on)
    {
        cx.set_global(Motion(on));
    }
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Hidden,
    Opening(Instant),
    Open,
    Closing {
        start: Instant,
        from: f32,
    },
}

impl Phase {
    fn value(self, now: Instant) -> f32 {
        let fraction = |start, duration: Duration| {
            (now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32()).min(1.)
        };
        match self {
            Self::Hidden => 0.,
            Self::Opening(start) => {
                let t = fraction(start, ENTER);
                // A long cubic tail leaves several frames at the same physical pixel.
                t + 0.4 * t * (1. - t)
            }
            Self::Open => 1.,
            Self::Closing { start, from } => {
                let t = fraction(start, EXIT);
                from * (1. - t * t * (3. - 2. * t))
            }
        }
    }

    fn close(&mut self, now: Instant, animate: bool) {
        let from = self.value(now);
        *self = if animate && from > 0. {
            Self::Closing { start: now, from }
        } else {
            Self::Hidden
        };
    }

    fn advance(&mut self, now: Instant, open: bool, animate: bool) -> f32 {
        *self = match (*self, open, animate) {
            (_, true, false) => Self::Open,
            (Self::Hidden | Self::Closing { .. }, true, true) => Self::Opening(now),
            (phase, true, true) | (phase @ Self::Closing { .. }, false, true) => phase,
            _ => Self::Hidden,
        };
        let value = self.value(now);
        if open && value >= 1. {
            *self = Self::Open;
        } else if !open && value <= 0. {
            *self = Self::Hidden;
        }
        value
    }
}

pub(crate) fn dialog(panel: impl IntoElement) -> Div {
    div()
        .relative()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_3()
        .child(panel)
}

type Outgoing<V> = Box<dyn Fn(&mut Context<V>) -> Div>;

pub(crate) struct Layer<V: 'static> {
    phase: Phase,
    outgoing: Option<Outgoing<V>>,
}

impl<V: 'static> Default for Layer<V> {
    fn default() -> Self {
        Self {
            phase: Phase::Hidden,
            outgoing: None,
        }
    }
}

impl<V: 'static> Layer<V> {
    pub fn close(&mut self, cx: &App, render: impl Fn(&mut Context<V>) -> Div + 'static) {
        self.phase.close(Instant::now(), enabled(cx));
        self.outgoing =
            matches!(self.phase, Phase::Closing { .. }).then(|| Box::new(render) as Outgoing<V>);
    }

    pub fn stack(
        &mut self,
        body: Div,
        panel: Option<Div>,
        window: &Window,
        cx: &mut Context<V>,
    ) -> Div {
        let alpha = self
            .phase
            .advance(Instant::now(), panel.is_some(), enabled(cx));
        let closing = matches!(self.phase, Phase::Closing { .. });
        if !closing {
            self.outgoing = None;
        }
        // Dim only the underlying document. A solid scrim would mask the native
        // backdrop, and translucent text from the grid would compete with inputs.
        let prefs = crate::Preferences::current(cx);
        let dim = if !prefs.translucent && !prefs.editor_translucent {
            0.
        } else if prefs.light {
            0.50 * alpha
        } else {
            0.82 * alpha
        };
        let stack = div().relative().size_full().child(body.opacity(1. - dim));
        let Some(panel) = panel.or_else(|| self.outgoing.as_ref().map(|render| render(cx))) else {
            return stack;
        };
        if closing || matches!(self.phase, Phase::Opening(_)) {
            window.request_animation_frame();
        }
        let offset = lift(alpha, window.scale_factor());
        let scrim = if prefs.light {
            rgb(0x536479)
        } else {
            rgb(0x050a11)
        };
        // Move only the inner surface. The dimmer covers all four edges and
        // blocks clicks on the workspace even on the first transparent frame.
        stack.child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .occlude()
                .bg(Rgba {
                    a: 0.42 * alpha,
                    ..scrim
                })
                .child(panel.top(px(offset)).opacity(1. - (1. - alpha).powi(2)))
                .when(closing, |d| d.child(div().absolute().inset_0().occlude())),
        )
    }

    pub fn settled(&self) -> bool {
        matches!(self.phase, Phase::Open)
    }
}

fn lift(alpha: f32, scale: f32) -> f32 {
    ((1. - alpha) * 13. * scale).round() / scale
}

/// Short entrances for non-modal panels. Keep their final size throughout so
/// the grid and editor need only one layout change.
pub(crate) fn reveal(id: &'static str, panel: Div, cx: &App) -> AnyElement {
    if !enabled(cx) {
        return panel.into_any_element();
    }
    panel
        .with_animation(
            id,
            Animation::new(Duration::from_millis(150)),
            |panel, t| panel.opacity(1. - (1. - t).powi(3)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ENTER, EXIT, Instant, Phase, lift};

    #[test]
    fn last_frames_still_move_at_normal_and_high_dpi() {
        let start = Instant::now();
        let opening = Phase::Opening(start);
        for scale in [1., 1.25, 1.5, 2.] {
            let positions = [3, 2, 1, 0].map(|i| {
                let frame = start + ENTER - std::time::Duration::from_secs_f32(i as f32 / 60.);
                lift(opening.value(frame), scale)
            });
            assert!(positions.windows(2).all(|pair| pair[0] > pair[1]));
            assert_eq!(positions[3], 0.);
        }
    }

    #[test]
    fn redraws_advance_the_same_entrance_and_idle_frames_are_stable() {
        let start = Instant::now();
        let mut phase = Phase::Hidden;
        assert_eq!(phase.advance(start, true, true), 0.);
        let mut previous = 0.;
        for i in 1..=12 {
            let value = phase.advance(start + ENTER * i / 12, true, true);
            assert!(value > previous && value <= 1.);
            previous = value;
        }
        assert!(matches!(phase, Phase::Open));
        assert_eq!(phase.advance(start + ENTER * 2, true, true), 1.);
    }

    #[test]
    fn closing_during_entry_continues_from_the_visible_position() {
        let start = Instant::now();
        let mut phase = Phase::Hidden;
        phase.advance(start, true, true);
        let now = start + ENTER / 4;
        let from = phase.advance(now, true, true);
        phase.close(now, true);
        assert_eq!(phase.advance(now, false, true), from);
        assert_eq!(phase.advance(now + EXIT / 2, false, true), from * 0.5);
        assert_eq!(phase.advance(now + EXIT, false, true), 0.);
        assert!(matches!(phase, Phase::Hidden));
    }

    #[test]
    fn disabling_motion_settles_immediately_and_reenabling_does_not_replay() {
        let now = Instant::now();
        let mut phase = Phase::Hidden;
        assert_eq!(phase.advance(now, true, false), 1.);
        assert_eq!(phase.advance(now, true, true), 1.);
        phase.close(now, false);
        assert!(matches!(phase, Phase::Hidden));
        phase.advance(now, true, true);
        assert_eq!(phase.advance(now, true, false), 1.);
        phase.close(now, true);
        assert_eq!(phase.advance(now, false, false), 0.);
        assert!(matches!(phase, Phase::Hidden));
    }
}
