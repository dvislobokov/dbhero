//! The SQL Server operator graph uses the same node indices as the tree.
//! Inputs are to the right, with arrows pointing to their consumer.
use super::*;
use gpui_component::{scroll::ScrollableElement, tooltip::Tooltip};

const WIDTH: f32 = 226.;
const HEIGHT: f32 = 100.;
const STEP_X: f32 = WIDTH + 48.;
const STEP_Y: f32 = HEIGHT + 26.;

#[derive(Clone, Copy)]
struct Slot {
    parent: Option<usize>,
    x: f32,
    y: f32,
}

pub(super) struct Layout {
    slots: Vec<Slot>,
    warnings: Vec<usize>,
    width: f32,
    height: f32,
}

impl Layout {
    // Preorder guarantees that the last node of each subtree is a leaf.
    // Allocate one row per leaf, then center parents between the outer leaves.
    // No recursion, even for very deep plans or multi-statement batches.
    pub(super) fn new(nodes: &[Node]) -> Self {
        let mut slots = Vec::with_capacity(nodes.len());
        let mut warnings = Vec::new();
        let mut ancestors = Vec::new();
        let mut width = WIDTH;
        let mut y = 0.;
        for (i, node) in nodes.iter().enumerate() {
            if node.warned() {
                warnings.push(i);
            }
            ancestors.truncate(node.depth);
            let x = node.depth as f32 * STEP_X;
            width = width.max(x + WIDTH);
            slots.push(Slot {
                parent: ancestors.last().copied(),
                x,
                y,
            });
            ancestors.push(i);
            if node.end == i + 1 {
                y += STEP_Y;
            }
        }
        for (i, node) in nodes.iter().enumerate() {
            slots[i].y = (slots[i].y + slots[node.end - 1].y) * 0.5;
        }
        Self {
            slots,
            warnings,
            width,
            height: y - STEP_Y + HEIGHT,
        }
    }
}

#[derive(Default)]
pub struct View {
    pub(super) tree: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    camera: Option<Camera>,
    drag: Option<Point<Pixels>>,
    properties_scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
struct Camera {
    origin: Point<Pixels>,
    zoom: f32,
}

impl Camera {
    fn fit(layout: &Layout, size: Size<Pixels>, min_zoom: f32) -> Self {
        let width = f32::from(size.width);
        let height = f32::from(size.height);
        let zoom = ((width - 44.) / layout.width)
            .min((height - 44.) / layout.height)
            .clamp(min_zoom, 1.);
        let x = ((width - layout.width * zoom) / 2.).max(22.);
        let y = if layout.height * zoom <= height {
            (height - layout.height * zoom) / 2.
        } else {
            // Keep the first output visible when a readable scale can't fit the plan.
            height / 2. - (layout.slots[0].y + HEIGHT / 2.) * zoom
        };
        Self {
            origin: point(px(x), px(y)),
            zoom,
        }
    }

    fn at(self, x: f32, y: f32) -> Point<Pixels> {
        self.origin + point(px(x * self.zoom), px(y * self.zoom))
    }

    fn scale(&mut self, zoom: f32, anchor: Point<Pixels>) {
        let zoom = zoom.clamp(0.12, 2.);
        self.origin = anchor + (self.origin - anchor) * (zoom / self.zoom);
        self.zoom = zoom;
    }
}

impl View {
    fn camera(&self, layout: &Layout) -> Camera {
        self.camera
            .unwrap_or_else(|| Camera::fit(layout, self.bounds.get().size, 0.82))
    }

    fn reveal(&mut self, layout: &Layout, i: usize) {
        let size = self.bounds.get().size;
        if size.width <= px(0.) || size.height <= px(0.) {
            return;
        }
        let slot = layout.slots[i];
        let mut camera = self.camera(layout);
        let corner = camera.at(slot.x, slot.y);
        let shift = |position: Pixels, length: Pixels, extent: Pixels| {
            let last = extent - length - px(12.);
            if last < px(12.) {
                (extent - length) / 2. - position
            } else {
                position.clamp(px(12.), last) - position
            }
        };
        let offset = point(
            shift(corner.x, px(WIDTH * camera.zoom), size.width),
            shift(corner.y, px(HEIGHT * camera.zoom), size.height),
        );
        if offset != Point::default() {
            camera.origin += offset;
            self.camera = Some(camera);
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Tree(bool),
    Zoom(f32),
    Reset,
    Fit,
}

fn adjust<V: GridHost>(host: &mut V, action: Action, cx: &mut Context<V>) {
    let panel = &mut host.doc_mut().output_mut().plan;
    let PlanState::Ready(plan) = &panel.state else {
        return;
    };
    let Some(layout) = &plan.graph else { return };
    let view = &mut panel.graph;
    view.drag = None;
    match action {
        Action::Tree(tree) => {
            view.tree = tree;
            if view.tree
                && let Some(i) = panel.selected
            {
                panel
                    .collapsed
                    .retain(|&j| j >= i || plan.nodes[j].end <= i);
                let visible = plan.visible(&panel.collapsed);
                if let Ok(index) = visible.binary_search(&i) {
                    panel.scroll.scroll_to_item(index, ScrollStrategy::Center);
                }
            } else if let Some(i) = panel.selected {
                view.properties_scroll.set_offset(Point::default());
                view.reveal(layout, i);
            }
        }
        Action::Fit => view.camera = Some(Camera::fit(layout, view.bounds.get().size, 0.12)),
        Action::Zoom(_) | Action::Reset => {
            let mut camera = view.camera(layout);
            let zoom = match action {
                Action::Zoom(scale) => camera.zoom * scale,
                _ => 1.,
            };
            let size = view.bounds.get().size;
            camera.scale(zoom, point(size.width / 2., size.height / 2.));
            view.camera = Some(camera);
        }
    }
    cx.notify();
}

pub(super) fn controls<V: GridHost>(
    panel: &Panel,
    layout: &Layout,
    p: Palette,
    cx: &Context<V>,
) -> Div {
    let tree = panel.graph.tree;
    let mut bar = row()
        .h(px(36.))
        .flex_none()
        .px_2()
        .gap_1()
        .bg(p.panel)
        .border_b_1()
        .border_color(p.line);
    for (id, icon, title, mode) in [
        ("plan-graph", "diagram", tr::plan_graph(), false),
        ("plan-tree", "schema", tr::plan_tree(), true),
    ] {
        bar = bar.child(
            p.button(id, icon, title)
                .debug_selector(move || id.to_string())
                .when(tree == mode, |el| el.bg(p.selected).text_color(p.blue))
                .on_click(cx.listener(move |s, _, _, cx| adjust(s, Action::Tree(mode), cx))),
        );
    }
    if let Some(&next) = layout
        .warnings
        .iter()
        .find(|&&i| panel.selected.is_none_or(|current| i > current))
        .or(layout.warnings.first())
    {
        bar = bar.child(
            p.button("plan-warnings", "", format!("!  {}", tr::plan_warnings()))
                .debug_selector(|| "plan-warnings".into())
                .text_color(warning_color(p))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.doc_mut().output_mut().plan.selected = Some(next);
                    adjust(s, Action::Tree(tree), cx);
                })),
        );
    }
    let sql = match &panel.state {
        PlanState::Ready(plan) => {
            let mut root = panel.selected.unwrap_or_default();
            while let Some(parent) = layout.slots[root].parent {
                root = parent;
            }
            plan.nodes[root].fields["StatementText"]
                .as_str()
                .unwrap_or(&plan.sql)
        }
        _ => "",
    };
    let bar = bar.child(
        div()
            .flex_1()
            .min_w_0()
            .mx_2()
            .truncate()
            .text_size(px(12.))
            .text_color(p.muted)
            .font_family(dbhero_ui::code_font())
            .child(
                sql.chars()
                    .take(350)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect::<String>(),
            ),
    );
    if tree {
        return bar;
    }
    let tool = |id: &'static str, icon, hint: &'static str, action| {
        p.button(id, icon, "")
            .px_1()
            .debug_selector(move || id.to_string())
            .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            .on_click(cx.listener(move |s, _, _, cx| adjust(s, action, cx)))
    };
    bar.child(tool(
        "plan-zoom-out",
        "minus",
        tr::er_zoom_out(),
        Action::Zoom(1. / 1.2),
    ))
    .child(
        p.button(
            "plan-zoom-reset",
            "",
            format!("{:.0}%", panel.graph.camera(layout).zoom * 100.),
        )
        .w(px(52.))
        .justify_center()
        .px_0()
        .tooltip(|w, cx| Tooltip::new(tr::er_reset_zoom()).build(w, cx))
        .on_click(cx.listener(|s, _, _, cx| adjust(s, Action::Reset, cx))),
    )
    .child(tool(
        "plan-zoom-in",
        "plus",
        tr::er_zoom_in(),
        Action::Zoom(1.2),
    ))
    .child(tool("plan-fit", "fit", tr::er_fit(), Action::Fit))
}

pub(super) fn diagram<V: GridHost>(
    panel: &Panel,
    plan: &Plan,
    layout: &Layout,
    p: Palette,
    cx: &Context<V>,
) -> Div {
    let view = &panel.graph;
    let camera = view.camera(layout);
    let bounds = view.bounds.clone();
    let size = bounds.get().size;
    let owner = cx.weak_entity();
    let mut edges = Vec::new();
    let mut cards = Vec::new();
    for (i, slot) in layout.slots.iter().enumerate() {
        let start = camera.at(slot.x, slot.y);
        let end = camera.at(slot.x + WIDTH, slot.y + HEIGHT);
        if start.x < size.width && end.x >= px(0.) && start.y < size.height && end.y >= px(0.) {
            cards.push(card(
                i,
                &plan.nodes[i],
                panel.selected == Some(i),
                start,
                camera.zoom,
                p,
                cx,
            ));
        }
        let Some(parent) = slot.parent else { continue };
        let consumer = layout.slots[parent];
        let from = camera.at(slot.x, slot.y + HEIGHT / 2.);
        let to = camera.at(consumer.x + WIDTH, consumer.y + HEIGHT / 2.);
        if from.x >= px(0.)
            && to.x < size.width
            && from.y.min(to.y) < size.height
            && from.y.max(to.y) >= px(0.)
        {
            edges.push((
                from,
                to,
                panel.selected == Some(i) || panel.selected == Some(parent),
            ));
        }
    }
    let links = canvas(
        move |area, _, cx| {
            if bounds.replace(area).size != area.size {
                // The first layout establishes the viewport used for culling.
                // Schedule the measured render even when the window is idle.
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |s, cx| {
                        let panel = &mut s.doc_mut().output_mut().plan;
                        if !Rc::ptr_eq(&panel.graph.bounds, &bounds) {
                            return;
                        }
                        if let Some(i) = panel.selected
                            && let PlanState::Ready(plan) = &panel.state
                            && let Some(layout) = &plan.graph
                        {
                            panel.graph.reveal(layout, i);
                        }
                        cx.notify();
                    });
                });
            }
        },
        move |area, _, w, _| {
            w.with_content_mask(Some(ContentMask { bounds: area }), |w| {
                for active in [false, true] {
                    let mut path = PathBuilder::stroke(px(if active { 2. } else { 1.4 }));
                    let mut any = false;
                    for &(from, to, hot) in &edges {
                        if active != hot {
                            continue;
                        }
                        any = true;
                        let a = area.origin + from;
                        let b = area.origin + to;
                        let mid = (a.x + b.x) / 2.;
                        let arrow = px(5. * camera.zoom);
                        path.move_to(a);
                        path.line_to(point(mid, a.y));
                        path.line_to(point(mid, b.y));
                        path.line_to(b);
                        path.move_to(point(b.x + arrow, b.y - arrow));
                        path.line_to(b);
                        path.line_to(point(b.x + arrow, b.y + arrow));
                    }
                    if any && let Ok(path) = path.build() {
                        w.paint_path(path, if active { p.blue } else { p.muted });
                    }
                }
            });
        },
    )
    .absolute()
    .size_full();
    let pane = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .id("plan-canvas")
        .debug_selector(|| "plan-canvas".into())
        .cursor(if view.drag.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|s, e: &MouseDownEvent, _, cx| {
                s.doc_mut().output_mut().plan.graph.drag = Some(e.position);
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
            let view = &mut s.doc_mut().output_mut().plan.graph;
            let Some(previous) = view.drag else { return };
            if e.pressed_button == Some(MouseButton::Left) {
                let current = view.camera.get_or_insert(camera);
                current.origin += e.position - previous;
                view.drag = Some(e.position);
            } else {
                view.drag = None;
            }
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(end_drag))
        .on_mouse_up_out(MouseButton::Left, cx.listener(end_drag))
        .on_scroll_wheel(cx.listener(move |s, e: &ScrollWheelEvent, _, cx| {
            let view = &mut s.doc_mut().output_mut().plan.graph;
            let current = view.camera.get_or_insert(camera);
            let delta = e.delta.pixel_delta(px(18.));
            if e.modifiers.shift || (e.delta.precise() && !e.modifiers.secondary()) {
                current.origin += if e.modifiers.shift && delta.x == px(0.) {
                    point(delta.y, px(0.))
                } else {
                    delta
                };
            } else {
                let scale = (f32::from(delta.y) * 0.004).clamp(-0.45, 0.45).exp();
                current.scale(current.zoom * scale, e.position - view.bounds.get().origin);
            }
            cx.stop_propagation();
            cx.notify();
        }))
        .child(links)
        .children(cards);
    col()
        .flex_1()
        .child(
            row()
                .items_start()
                .flex_1()
                .min_h_0()
                .gap_0()
                .child(pane)
                .when_some(panel.selected, |el, i| {
                    el.child(properties(&plan.nodes[i], i, view, p, cx))
                }),
        )
        .child(
            row()
                .h(px(28.))
                .flex_none()
                .px_3()
                .border_t_1()
                .border_color(p.line)
                .text_size(px(12.))
                .text_color(p.muted)
                .child(div().truncate().child(tr::plan_graph_hint())),
        )
}

fn end_drag<V: GridHost>(s: &mut V, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<V>) {
    if s.doc_mut().output_mut().plan.graph.drag.take().is_some() {
        cx.notify();
    }
}

fn select<V: GridHost>(host: &mut V, i: usize, cx: &mut Context<V>) {
    let panel = &mut host.doc_mut().output_mut().plan;
    panel.selected = (panel.selected != Some(i)).then_some(i);
    panel.graph.properties_scroll.set_offset(Point::default());
    cx.notify();
}

pub(super) fn warning_color(p: Palette) -> Rgba {
    rgb(if p.light { 0x965300 } else { 0xffc76a })
}

fn card<V: GridHost>(
    i: usize,
    node: &Node,
    selected: bool,
    at: Point<Pixels>,
    zoom: f32,
    p: Palette,
    cx: &Context<V>,
) -> Stateful<Div> {
    let z = |n: f32| px(n * zoom);
    let warning = node.warned();
    let color = if warning {
        warning_color(p)
    } else if node.name.contains("Seek") {
        p.good
    } else {
        p.blue
    };
    let base = col()
        .id(("plan-operator", i))
        .debug_selector(move || format!("plan-operator-{i}"))
        .absolute()
        .left(at.x)
        .top(at.y)
        .w(z(WIDTH))
        .h(z(HEIGHT))
        .overflow_hidden()
        .rounded(z(6.))
        .border_1()
        .border_color(if selected { p.blue } else { p.line })
        .bg(if selected { p.selected } else { p.panel })
        .cursor_pointer()
        .hover(move |el| el.border_color(p.blue))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |s, _, _, cx| select(s, i, cx)));
    let name = row()
        .gap(z(6.))
        .min_w_0()
        .child(glyph(node.icon()).size(z(15.)).text_color(color))
        .child(
            div()
                .flex_1()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(node.name.clone()),
        )
        .when(warning, |el| el.child(bold("!").text_color(color)));
    if zoom < 0.52 {
        return base
            .justify_center()
            .px(z(10.))
            .text_size(z(18.))
            .child(name);
    }
    let logical = node.fields["LogicalOp"]
        .as_str()
        .filter(|v| *v != node.name);
    let target = if !node.object.is_empty() {
        node.object.clone()
    } else if let Some(op) = logical {
        op.to_owned()
    } else if let Some(expr) = node.fields["Expression"].as_str() {
        expr.chars().take(120).collect()
    } else {
        format!(
            "{} #{}",
            tr::plan_operator(),
            node.fields["NodeId"]
                .as_str()
                .map_or_else(|| i.to_string(), str::to_owned)
        )
    };
    let stat = |label: &'static str, text: String| {
        col()
            .flex_1()
            .child(
                div()
                    .text_size(z(11.))
                    .text_color(p.muted)
                    .truncate()
                    .child(label),
            )
            .child(
                div()
                    .text_size(z(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(text),
            )
    };
    let last = match node.time {
        Some(ms) => stat(tr::time_ms(), compact(ms, 2)),
        None => stat(tr::cost(), compact(node.cost, 4)),
    };
    let stats = row()
        .h(z(44.))
        .flex_none()
        .gap(z(7.))
        .px(z(10.))
        .border_t_1()
        .border_color(p.line)
        .child(stat(
            tr::plan_estimate_short(),
            node.estimate.map_or_else(|| "—".into(), |v| compact(v, 2)),
        ))
        .when_some(node.rows, |el, actual| {
            el.child(stat(tr::actual(), compact(actual, 0)))
        })
        .child(last);
    base.text_size(z(13.))
        .child(
            col()
                .flex_1()
                .justify_center()
                .px(z(10.))
                .gap(z(2.))
                .child(name)
                .child(
                    div()
                        .text_size(z(12.))
                        .text_color(p.muted)
                        .truncate()
                        .child(target),
                ),
        )
        .child(stats)
}

fn compact(value: f64, precision: usize) -> String {
    let mut formatted = format!("{value:.precision$}");
    if precision > 0 {
        formatted.truncate(formatted.trim_end_matches('0').trim_end_matches('.').len());
    }
    if formatted.len() > 8 || value != 0. && formatted == "0" {
        format!("{value:.2e}")
    } else {
        formatted
    }
}

fn properties<V: GridHost>(
    node: &Node,
    i: usize,
    view: &View,
    p: Palette,
    cx: &Context<V>,
) -> Stateful<Div> {
    let field = |key: &str, text: String| {
        let label = div()
            .text_size(px(12.))
            .text_color(p.muted)
            .child(key.to_owned());
        let value = div().font_family(dbhero_ui::code_font());
        if key.chars().count() <= 22 && text.chars().count() <= 12 && !text.contains('\n') {
            row()
                .w_full()
                .flex_none()
                .gap_2()
                .child(label.flex_1().min_w_0().truncate())
                .child(value.flex_none().whitespace_nowrap().child(text))
        } else {
            // Give wrapped SQL and warning details a definite measure inside the scroller.
            col()
                .w(px(272.))
                .max_w_full()
                .flex_none()
                .gap_0p5()
                .child(label.w_full().flex_none().truncate())
                .child(value.w_full().flex_none().child(text))
        }
    };
    let mut list = col()
        .w_full()
        .flex_none()
        .id(("plan-attributes", i))
        .debug_selector(|| "plan-attributes".into())
        .gap_2()
        .px_3()
        .py_2();
    for (key, title) in [
        ("Warnings", tr::plan_warnings()),
        ("QueryWarnings", tr::plan_query_warnings()),
    ] {
        let Some(warnings) = node.fields[key].as_object() else {
            continue;
        };
        list = list.child(
            bold(title)
                .w_full()
                .flex_none()
                .truncate()
                .text_color(warning_color(p)),
        );
        for (k, v) in warnings {
            let values = v
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(v));
            let text = values
                .iter()
                .map(|value| {
                    if let Some(attributes) = value.as_object() {
                        attributes
                            .iter()
                            .map(|(key, value)| {
                                format!("{} = {}", key, value.as_str().unwrap_or_default())
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        value.as_str().unwrap_or_default().to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            list = list.child(field(k, text));
        }
    }
    if !node.object.is_empty() {
        list = list.child(
            div()
                .w_full()
                .flex_none()
                .text_color(p.blue)
                .child(node.object.clone()),
        );
    }
    list = list
        .child(
            field(tr::estimated_rows(), node.estimate_text())
                .id("plan-estimated-rows")
                .debug_selector(|| "plan-estimated-rows".into()),
        )
        .when_some(node.rows, |el, n| {
            el.child(field(tr::plan_rows(), n.to_string()))
        })
        .when_some(node.loops, |el, n| {
            el.child(field(tr::plan_executions(), n.to_string()))
        })
        .when_some(node.time, |el, n| {
            el.child(field(tr::plan_elapsed(), tr::plan_ms(n)))
        })
        .child(field(tr::plan_subtree_cost(), node.cost.to_string()));
    for (key, value) in node.fields.as_object().unwrap() {
        if matches!(
            key.as_str(),
            "Warnings"
                | "QueryWarnings"
                | "PhysicalOp"
                | "EstimateRows"
                | "EstimatedTotalSubtreeCost"
        ) {
            continue;
        }
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        list = list.child(field(key, text));
    }
    col()
        .id("plan-properties")
        .debug_selector(|| "plan-properties".into())
        .w(px(300.))
        .max_w(relative(0.45))
        .flex_none()
        .h_full()
        .overflow_hidden()
        .border_l_1()
        .border_color(p.line)
        .bg(p.panel)
        .text_size(px(13.))
        .child(
            row()
                .h(px(38.))
                .flex_none()
                .pl_3()
                .pr_1()
                .border_b_1()
                .border_color(p.line)
                .child(bold(node.name.clone()).flex_1().truncate())
                .child(
                    p.button("close-plan-properties", "close", "")
                        .debug_selector(|| "close-plan-properties".into())
                        .on_click(cx.listener(move |s, _, _, cx| select(s, i, cx))),
                ),
        )
        .child(
            div()
                .id(("plan-scroll", i))
                .w_full()
                .flex_1()
                .min_h_0()
                .relative()
                .track_scroll(&view.properties_scroll)
                .overflow_y_scroll()
                .child(list)
                .vertical_scrollbar(&view.properties_scroll),
        )
}

#[cfg(test)]
mod tests {
    use super::{Camera, HEIGHT, STEP_X, STEP_Y, View, WIDTH, compact, mssql};
    use gpui::{Bounds, px, size};

    #[test]
    fn card_numbers_distinguish_tiny_costs_from_zero_and_fit_large_estimates() {
        assert_eq!(compact(0., 4), "0");
        assert_eq!(compact(120., 0), "120");
        assert_eq!(compact(1.25, 4), "1.25");
        assert_eq!(compact(0.000001, 4), "1.00e-6");
        assert_eq!(compact(4.59857e21, 2), "4.60e21");
    }

    #[test]
    fn switching_from_the_tree_reveals_a_distant_operator() {
        let xml = format!(
            "<ShowPlanXML>{}<RelOp/>{}</ShowPlanXML>",
            "<RelOp>".repeat(1000),
            "</RelOp>".repeat(1000)
        );
        let plan = mssql::parse(vec![xml], String::new()).unwrap();
        let layout = plan.graph.unwrap();
        let mut view = View::default();
        let size = size(px(720.), px(280.));
        view.bounds.set(Bounds::new(Default::default(), size));
        view.reveal(&layout, 1000);
        let camera = view.camera(&layout);
        let x = layout.slots[1000].x;
        assert!(camera.at(x, 0.).x >= px(0.));
        assert!(camera.at(x + WIDTH, 0.).x <= size.width);
        view.reveal(&layout, 0);
        assert!(view.camera(&layout).at(0., 0.).x >= px(0.));
    }

    #[test]
    fn separate_roots_and_uneven_branches_keep_their_own_leaf_rows() {
        let xml = "<ShowPlanXML><RelOp><RelOp><RelOp/><RelOp/></RelOp><RelOp/></RelOp><RelOp/></ShowPlanXML>";
        let plan = mssql::parse(vec![xml.to_owned()], String::new()).unwrap();
        let layout = plan.graph.unwrap();
        let slots = &layout.slots;
        assert_eq!(
            slots.iter().map(|s| s.parent).collect::<Vec<_>>(),
            [None, Some(0), Some(1), Some(1), Some(0), None]
        );
        assert_eq!(slots[0].y, STEP_Y);
        assert_eq!(slots[1].y, STEP_Y / 2.);
        assert_eq!(slots[4].y, STEP_Y * 2.);
        assert_eq!(slots[5].y, STEP_Y * 3.);
        assert_eq!(slots[2].x, STEP_X * 2.);
        assert_eq!(layout.height, STEP_Y * 3. + HEIGHT);
        let mut cam = Camera::fit(&layout, size(px(920.), px(600.)), 0.12);
        let anchor = cam.at(slots[3].x, slots[3].y);
        cam.scale(1.5, anchor);
        assert_eq!(cam.at(slots[3].x, slots[3].y), anchor);
    }
}
