use super::{
    interactions::{Action, StringTarget},
    *,
};
use gpui_component::tooltip::Tooltip;

fn tool(
    p: Palette,
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
    hint: &'static str,
    action: Action,
    cx: &Context<Workspace>,
) -> Stateful<Div> {
    p.button(id, icon, label)
        .px_1p5()
        .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
        .on_click(cx.listener(move |v, _, w, cx| v.diagram_action(action, w, cx)))
}

fn detail(text: String, p: Palette) -> Stateful<Div> {
    div()
        .id("er-detail")
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(p.text)
        .child(text.clone())
        .tooltip(move |w, cx| Tooltip::new(text.clone()).build(w, cx))
}

impl Workspace {
    pub(crate) fn diagram_page(&self, d: &Diagram, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let mut page = col()
            .flex_1()
            .size_full()
            .bg(p.bg)
            .child(self.diagram_bar(d, cx));
        let busy = d.pending.is_some() || self.catalog.refreshing();
        let Some(rc) = &d.scene else {
            let message = d.error.as_ref().or(self.catalog.refresh_error.as_ref());
            return page.child(
                col()
                    .p_5()
                    .text_color(if message.is_some() { p.bad } else { p.muted })
                    .child(message.cloned().unwrap_or_else(|| tr::loading().into())),
            );
        };
        let scene = rc.borrow();
        if let Some(message) = &self.catalog.refresh_error {
            page = page.child(
                div()
                    .child(message.clone())
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_color(p.bad),
            );
        }
        if let Some(id) = d.outside.clone() {
            page = page.child(
                row().bg(p.selected).px_2().flex_none().child(
                    p.button(
                        "er-beyond",
                        "diagram",
                        tr::er_open_match(format!("{}.{}", id.schema, id.name)),
                    )
                    .text_color(p.blue)
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.open_diagram(Scope::Table(id.clone()), w, cx)
                    })),
                ),
            );
        } else if scene.graph.truncated {
            page = page.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(p.blue)
                    .bg(p.selected)
                    .child(tr::er_limit()),
            );
        }
        if scene.nodes.is_empty() {
            return page.child(div().p_5().text_color(p.muted).child(if busy {
                tr::loading()
            } else {
                tr::er_empty()
            }));
        }
        let camera = d.camera.clone();
        let world = scene.world;
        let shared = rc.clone();
        let selected = d.selected;
        let hover = d.hover;
        let matches = d.matches.clone();
        let view = cx.weak_entity();
        let drawing = canvas(
            move |bounds, w, _| {
                let mut cam = camera.get();
                let previous = cam;
                cam.resize(
                    (bounds.origin.x.into(), bounds.origin.y.into()),
                    (bounds.size.width.into(), bounds.size.height.into()),
                    world,
                );
                camera.set(cam);
                if previous.zoom != cam.zoom || previous.size != cam.size {
                    w.on_next_frame(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
                cam
            },
            move |bounds, cam, w, cx| {
                w.with_content_mask(Some(ContentMask { bounds }), |w| {
                    let mut screen = paint::Screen { w, cx, cam };
                    screen.grid(p);
                    paint::View {
                        p,
                        clip: cam.area(),
                        zoom: cam.zoom,
                        selected,
                        hover,
                        matches: &matches,
                    }
                    .draw(&mut screen, &shared.borrow());
                });
            },
        )
        .size_full();
        let drag = d.drag.is_some();
        let pane = div()
            .id(("diagram-canvas", self.doc().id))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&d.focus)
            .cursor(if drag {
                CursorStyle::ClosedHand
            } else if matches!(hover, Some(Hit::More(_) | Hit::Edge(_))) {
                CursorStyle::PointingHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::diagram_down))
            .on_mouse_move(cx.listener(Self::diagram_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_diagram_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_diagram_drag(cx)),
            )
            .on_hover(cx.listener(|v, over: &bool, _, cx| {
                if !over
                    && let Some(view) = v.doc_mut().diagram_mut()
                    && view.hover.take().is_some()
                {
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(Self::diagram_scroll))
            .child(drawing);
        page.child(pane).child(self.diagram_footer(d, &scene, cx))
    }

    fn diagram_bar(&self, d: &Diagram, cx: &Context<Self>) -> impl IntoElement + use<> {
        use Action::*;
        let p = self.palette();
        let cam = d.camera.get();
        let width = cam.size.0;
        let narrow = width > 0. && width < 720.;
        let busy = d.pending.is_some() || self.catalog.refreshing();
        let has_graph = d
            .scene
            .as_ref()
            .is_some_and(|s| !s.borrow().nodes.is_empty());
        let search = !d.search.read(cx).value().trim().is_empty();
        let separator = || div().w_px().h(px(18.)).bg(p.line).flex_none().mx_1();
        let mut strip = p
            .strip()
            .id("er-toolbar")
            .gap_0()
            .px_2()
            .overflow_x_scroll();
        if width > 900. || !has_graph {
            let name = match d.scope() {
                Scope::Database => self.source.label(),
                Scope::Schema(s) => s.clone(),
                Scope::Table(t) => format!("{}.{}", t.schema, t.name),
            };
            strip = strip.child(
                row()
                    .min_w_0()
                    .mr_2()
                    .max_w(px(210.))
                    .child(glyph("diagram").text_color(p.blue))
                    .child(bold(name).truncate().min_w_0()),
            );
        }
        if has_graph {
            strip = strip
                .child(
                    div()
                        .min_w(px(106.))
                        .w(px(if narrow { 160. } else { 210. }))
                        .child(
                            Input::new(&d.search)
                                .small()
                                .prefix(glyph("search"))
                                .cleanable(true),
                        ),
                )
                .when(search && d.outside.is_none(), |strip| {
                    let count = d.matches.len();
                    let counter = if count == 0 {
                        "0".into()
                    } else {
                        format!("{}/{}", d.match_index + 1, count)
                    };
                    strip
                        .child(
                            div()
                                .flex_none()
                                .ml_2()
                                .text_color(if count == 0 { p.bad } else { p.muted })
                                .child(counter),
                        )
                        .child(
                            tool(
                                p,
                                "er-prev",
                                "left",
                                "",
                                tr::er_find_prev(),
                                Match(true),
                                cx,
                            )
                            .px_1(),
                        )
                        .child(
                            tool(
                                p,
                                "er-next",
                                "right",
                                "",
                                tr::er_find_next(),
                                Match(false),
                                cx,
                            )
                            .px_1(),
                        )
                })
                .child(div().flex_1().min_w(px(8.)))
                .child(
                    tool(
                        p,
                        "er-keys",
                        "key",
                        if narrow { "" } else { tr::er_keys() },
                        if d.state.keys_only {
                            tr::er_show_all()
                        } else {
                            tr::er_keys()
                        },
                        Keys,
                        cx,
                    )
                    .when(d.state.keys_only, |b| b.bg(p.selected).text_color(p.blue)),
                )
                .child(tool(
                    p,
                    "er-arrange",
                    "arrange",
                    "",
                    tr::er_layout(),
                    Arrange,
                    cx,
                ))
                .child(separator())
                .child(tool(
                    p,
                    "er-minus",
                    "minus",
                    "",
                    tr::er_zoom_out(),
                    Zoom(1. / 1.2),
                    cx,
                ))
                .child(
                    tool(
                        p,
                        "er-size",
                        "",
                        format!("{:.0}%", cam.zoom * 100.),
                        tr::er_reset_zoom(),
                        Zoom(1. / cam.zoom),
                        cx,
                    )
                    .w(px(49.))
                    .px_0()
                    .justify_center(),
                )
                .child(tool(
                    p,
                    "er-plus",
                    "plus",
                    "",
                    tr::er_zoom_in(),
                    Zoom(1.2),
                    cx,
                ))
                .child(tool(p, "er-fit", "fit", "", tr::er_fit(), Fit, cx))
                .child(separator());
        } else {
            strip = strip.child(div().flex_1());
        }
        strip
            .child(
                tool(
                    p,
                    "er-refresh",
                    "refresh",
                    if busy { tr::loading() } else { "" },
                    tr::refresh(),
                    Refresh,
                    cx,
                )
                .when(busy, |b| b.opacity(0.55)),
            )
            .when(has_graph, |bar| {
                bar.child(
                    tool(
                        p,
                        "er-svg",
                        "export",
                        if narrow { "" } else { "SVG" },
                        tr::er_export(),
                        Export,
                        cx,
                    )
                    .when(d.saving, |b| b.opacity(0.45)),
                )
            })
    }

    fn diagram_footer(&self, d: &Diagram, scene: &Scene, cx: &Context<Self>) -> Div {
        use Action::*;
        let p = self.palette();
        let graph = &scene.graph;
        let width = d.camera.get().size.0;
        let narrow = width > 0. && width < 760.;
        let bar = row()
            .h(px(36.))
            .border_t_1()
            .border_color(p.line)
            .bg(p.panel)
            .flex_none()
            .px_3()
            .gap_1()
            .text_size(px(12.))
            .text_color(p.muted);
        if let Some(notice) = &d.notice {
            return bar.child(detail(notice.clone(), p));
        }
        let Some(hit) = d.selected.or(d.hover) else {
            return bar
                .child(glyph("grid").text_color(p.blue))
                .child(
                    bold(format!("{} {}", tr::tables(), scene.nodes.len()))
                        .text_color(p.text)
                        .flex_none(),
                )
                .child(glyph("fk").ml_2().text_color(p.blue))
                .child(
                    bold(format!("{} {}", tr::foreign_keys(), graph.edges.len()))
                        .text_color(p.text)
                        .flex_none(),
                )
                .child(detail(tr::er_help().into(), p).ml_3().text_color(p.muted))
                .child(
                    row()
                        .id("er-legend")
                        .flex_none()
                        .ml_1()
                        .gap_1()
                        .child(glyph("key").size(px(14.)).text_color(p.muted))
                        .child("PK / FK")
                        .tooltip(|w, cx| Tooltip::new(tr::er_legend()).build(w, cx)),
                );
        };
        if let Hit::Edge(i) = hit {
            let edge = &graph.edges[i];
            return bar
                .child(glyph("fk").text_color(p.blue))
                .child(detail(edge_label(graph, edge), p))
                .when(graph.edges.len() > 1, |b| {
                    let n = graph.edges.len();
                    b.child(
                        tool(
                            p,
                            "er-prev-edge",
                            "left",
                            "",
                            tr::er_prev_link(),
                            SelectEdge((i + n - 1) % n),
                            cx,
                        )
                        .px_1(),
                    )
                    .child(div().flex_none().child(format!("{}/{n}", i + 1)))
                    .child(
                        tool(
                            p,
                            "er-next-edge",
                            "right",
                            "",
                            tr::er_next_link(),
                            SelectEdge((i + 1) % n),
                            cx,
                        )
                        .px_1(),
                    )
                })
                .child(tool(
                    p,
                    "er-copy-link",
                    "copy",
                    if width < 1000. {
                        ""
                    } else {
                        tr::er_copy_join()
                    },
                    tr::er_copy_join(),
                    Copy(StringTarget::Edge(i)),
                    cx,
                ))
                .child(
                    tool(
                        p,
                        "er-open-join",
                        "code",
                        "JOIN",
                        tr::er_open_join(),
                        JoinConsole(i),
                        cx,
                    )
                    .text_color(p.blue),
                );
        }
        let Some(i) = hit.table() else { return bar };
        let node = &graph.nodes[i];
        let id = &node.id;
        let suffix = if let Hit::Column(_, ci) = hit {
            let c = &node.columns[ci];
            let null = if c.nullable { "NULL" } else { "NOT NULL" };
            format!(".{}   {}  {null}", c.name, c.ty)
        } else {
            format!("   ·   {} {}", tr::columns(), node.columns.len())
        };
        let mut bar = bar
            .child(glyph("grid").text_color(p.blue))
            .child(detail(format!("{}.{}{suffix}", id.schema, id.name), p))
            .child(tool(
                p,
                "er-copy-table",
                "copy",
                "",
                tr::copy_qualified(),
                Copy(StringTarget::Table(i)),
                cx,
            ));
        if let Some(e) = scene.next_edge(hit) {
            bar = bar.child(tool(
                p,
                "er-link",
                "fk",
                if narrow { "" } else { tr::er_link() },
                tr::er_link(),
                SelectEdge(e),
                cx,
            ));
        }
        if !matches!(d.scope(),Scope::Table(t) if t==id) {
            bar = bar.child(tool(
                p,
                "er-related",
                "diagram",
                if narrow { "" } else { tr::er_related() },
                tr::er_related(),
                Related(i),
                cx,
            ));
        }
        bar.child(
            tool(
                p,
                "er-open",
                "grid",
                tr::open_data(),
                tr::open_data(),
                Open(i),
                cx,
            )
            .text_color(p.blue),
        )
    }
}
