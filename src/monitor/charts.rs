use super::*;

pub(super) fn chart(d: &Dashboard, p: Palette, rates: bool) -> Div {
    let (title, first, second, primary, secondary) = if rates {
        (
            tr::stats_transactions(),
            tr::stats_commit(),
            tr::stats_rollback(),
            p.good,
            p.bad,
        )
    } else {
        (
            tr::stats_monitor(),
            tr::stats_activity(),
            tr::stats_blocked(),
            p.blue,
            p.bad,
        )
    };
    let pair = |s: &Reading| if rates { s.rates } else { s.activity };
    let value = d.samples.back().and_then(pair);
    let at = d.samples.back().map(|s| s.at).unwrap_or_else(Instant::now);
    let span = d
        .samples
        .front()
        .map_or(0., |s| at.saturating_duration_since(s.at).as_secs_f32());
    let points: Vec<_> = d
        .samples
        .iter()
        .map(|s| {
            let age = at.saturating_duration_since(s.at).as_secs_f32();
            (1. - age / span.max(1.), pair(s))
        })
        .collect();
    let max = points
        .iter()
        .filter_map(|s| s.1)
        .map(|(a, b)| a.max(b))
        .fold(0., f64::max);
    let high = if rates {
        (max * 10.).ceil().max(1.) / 10.
    } else {
        max.ceil().max(1.)
    };
    let label = |n: f64| {
        if rates {
            format!("{n:.2}")
        } else {
            format!("{n:.0}")
        }
    };
    let legend = |name: &'static str, tint: Rgba, v: Option<f64>| {
        row()
            .gap_1()
            .min_w_0()
            .child(div().rounded_full().bg(tint).size(px(6.)).flex_none())
            .child(div().min_w_0().truncate().child(name).text_color(p.muted))
            .child(bold(v.map_or_else(|| "—".into(), label)).text_color(tint))
    };
    let plot = canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let x = bounds.origin.x;
            let y = bounds.origin.y + px(3.);
            let width = (bounds.size.width - px(4.)).max(px(1.));
            let height = (bounds.size.height - px(6.)).max(px(1.));
            for n in 0..=3 {
                let at = y + height * (n as f32 / 3.);
                w.paint_quad(fill(Bounds::new(point(x, at), size(width, px(1.))), p.line));
            }
            for (index, tint) in [primary, secondary].into_iter().enumerate() {
                let mut pen = PathBuilder::stroke(px(1.8));
                let mut started = false;
                let mut last = None;
                for (ratio, values) in &points {
                    let Some(values) = values else {
                        started = false;
                        last = None;
                        continue;
                    };
                    let n = if index == 0 { values.0 } else { values.1 };
                    let pos = point(x + width * (*ratio), y + height * (1. - (n / high) as f32));
                    if !started {
                        pen.move_to(pos);
                        started = true;
                    } else {
                        pen.line_to(pos);
                    }
                    last = Some(pos);
                }
                if let Ok(path) = pen.build() {
                    w.paint_path(path, tint);
                }
                if let Some(at) = last {
                    w.paint_quad(
                        fill(
                            Bounds::new(
                                point(at.x - px(2.5), at.y - px(2.5)),
                                size(px(5.), px(5.)),
                            ),
                            tint,
                        )
                        .corner_radii(px(3.)),
                    );
                }
            }
        },
    )
    .size_full();
    col()
        .flex_1()
        .min_w_0()
        .gap_2()
        .px_3()
        .py_2()
        .bg(p.panel)
        .rounded(px(5.))
        .border_1()
        .border_color(p.line)
        .child(
            row()
                .child(bold(title).min_w_0().truncate())
                .child(div().flex_1())
                .child(div().text_xs().text_color(p.muted).child(format!(
                    "{:.0}:{:02}",
                    (span / 60.).floor(),
                    span as u64 % 60
                ))),
        )
        .child(
            row()
                .h(px(72.))
                .child(
                    col()
                        .h_full()
                        .text_xs()
                        .text_color(p.muted)
                        .justify_between()
                        .child(label(high))
                        .child("0"),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .relative()
                        .child(plot)
                        .when(value.is_none(), |v| {
                            v.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(tr::stats_wait_rate()),
                            )
                        }),
                ),
        )
        .child(
            row()
                .text_xs()
                .justify_between()
                .child(legend(first, primary, value.map(|v| v.0)))
                .child(legend(second, secondary, value.map(|v| v.1))),
        )
}
