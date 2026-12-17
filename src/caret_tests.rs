#[path = "../vendor/gpui-component/src/input/caret.rs"]
mod caret;

use caret::Caret;
use gpui::{point, px};
use std::time::{Duration, Instant};

#[test]
fn cursor_moves_without_jumping_and_fades_while_idle() {
    let c = Caret::default();
    let from = point(px(2.), px(4.));
    let to = point(px(40.), px(4.));
    let scroll = point(px(0.), px(0.));
    let start = Instant::now();
    let time = |ms| start + Duration::from_millis(ms);
    assert_eq!(c.sample(from, scroll, true, start), (from, 1., false));
    assert_eq!(c.sample(to, scroll, true, start), (from, 1., true));
    let x = c.sample(to, scroll, true, time(32)).0.x;
    assert!(x > from.x && x < to.x);
    assert_eq!(c.sample(to, scroll, true, time(80)), (to, 1., false));
    c.sample(to, scroll, false, time(500));
    let (_, alpha, moving) = c.sample(to, scroll, false, time(580));
    assert!(moving && (alpha - 0.5).abs() < 0.001);
    assert_eq!(c.sample(to, scroll, false, time(700)), (to, 0., false));
    assert_eq!(c.sample(from, to, true, time(810)), (from, 1., false));
    c.reset();
    assert_eq!(c.sample(to, scroll, true, time(811)), (to, 1., false));
}
