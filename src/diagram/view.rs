use super::{
    interactions::{Action, Flag, StringTarget},
    *,
};
use gpui_component::{
    Disableable, checkbox::Checkbox, scroll::ScrollableElement, tooltip::Tooltip,
};

const INSPECTOR_WIDTH: f32 = 316.;

fn separator(p: Palette) -> Div {
    div().w_px().h(px(18.)).bg(p.line).flex_none().mx_1()
}

fn tool(
    p: Palette,
    id: impl Into<ElementId>,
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
            return page.child(
                col()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap_3()
                    .text_color(p.muted)
                    .child(glyph("diagram").size(px(28.)))
                    .child(if busy { tr::loading() } else { tr::er_empty() })
                    .when(!busy, |v| {
                        v.child(
                            tool(
                                p,
                                "er-first-table",
                                "plus",
                                tr::er_add_table(),
                                tr::er_add_table(),
                                Action::AddTable,
                                cx,
                            )
                            .text_color(p.blue),
                        )
                    }),
            );
        }
        let camera = d.camera.clone();
        let world = scene.world;
        let shared = rc.clone();
        let selected = d.selected;
        let hover = d.hover;
        let linking = match d.linking {
            Linking::Source(node, col) => Some(Hit::Column(node, col)),
            _ => None,
        };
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
                        linking,
                        matches: &matches,
                    }
                    .draw(&mut screen, &shared.borrow());
                });
            },
        )
        .size_full();
        let drag = d.drag.is_some();
        let linking_mode = d.linking != Linking::Off;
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
            } else if linking_mode {
                CursorStyle::Crosshair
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
        let canvas = col()
            .relative()
            .flex_1()
            .overflow_hidden()
            .child(pane)
            .child(self.diagram_controls(d, cx));
        let center = if d.show_sql && !d.sql.is_empty() {
            crate::designer::preview::split(
                self.doc().id,
                canvas,
                self.diagram_sql_panel(d, cx),
                &d.sql_input,
                p,
                cx,
            )
        } else if d.show_sql {
            col()
                .flex_1()
                .child(canvas)
                .child(self.diagram_sql_panel(d, cx))
        } else {
            canvas
        };
        let body = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(center)
            .children(self.diagram_sidebar(d, cx));
        page.child(body).child(self.diagram_footer(d, &scene, cx))
    }

    fn diagram_bar(&self, d: &Diagram, cx: &Context<Self>) -> impl IntoElement + use<> {
        use Action::*;
        let p = self.palette();
        let busy = d.pending.is_some() || self.catalog.refreshing();
        let has_graph = d
            .scene
            .as_ref()
            .is_some_and(|s| !s.borrow().nodes.is_empty());
        let searching = !d.search.read(cx).value().trim().is_empty();
        // The toolbar spans the inspector as well as the drawing. Selecting a
        // draft must not make all its commands lose their labels.
        let width = d.camera.get().size.0
            + if d.form.is_some() {
                INSPECTOR_WIDTH
            } else {
                0.
            };
        let compact = width > 0. && width < if searching { 775. } else { 690. };
        let linking = d.linking != Linking::Off;
        let ready = d.scene.is_some() && !d.creating;
        let mut bar = p
            .strip()
            .id("er-toolbar")
            .gap_1()
            .px_2()
            .bg(toolbar_tint(p.bar, cx))
            .overflow_x_scroll();
        if has_graph {
            bar = bar.child(
                div()
                    .w(px(if compact { 160. } else { 224. }))
                    .min_w(px(125.))
                    .child(
                        Input::new(&d.search)
                            .small()
                            .prefix(glyph("search"))
                            .cleanable(true),
                    ),
            );
            if searching && d.outside.is_none() {
                let count = d.matches.len();
                let counter = if count == 0 {
                    "0".into()
                } else {
                    format!("{}/{}", d.match_index + 1, count)
                };
                bar = bar
                    .child(
                        div()
                            .flex_none()
                            .ml_1()
                            .text_size(px(12.))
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
                    );
            }
        }
        bar.child(div().flex_1().min_w(px(4.)))
            .child(
                tool(
                    p,
                    "er-new-table",
                    "plus",
                    tr::er_add_table(),
                    tr::er_add_table(),
                    AddTable,
                    cx,
                )
                .debug_selector(|| "er-new-table".to_string())
                .text_color(p.blue)
                .when(!ready, |b| b.opacity(0.45)),
            )
            .child(
                tool(
                    p,
                    "er-relation",
                    "fk",
                    if compact { "" } else { tr::er_link_mode() },
                    tr::er_link_mode(),
                    ToggleLink,
                    cx,
                )
                .when(linking, |b| b.bg(p.selected).text_color(p.blue))
                .when(!ready, |b| b.opacity(0.45)),
            )
            .child(
                tool(
                    p,
                    "er-sql-toggle",
                    "code",
                    if compact { "SQL" } else { tr::er_show_sql() },
                    if d.show_sql {
                        tr::er_hide_sql()
                    } else {
                        tr::er_show_sql()
                    },
                    ToggleSql,
                    cx,
                )
                .debug_selector(|| "er-sql-toggle".to_string())
                .when(d.show_sql, |b| b.bg(p.selected).text_color(p.blue)),
            )
            .child(separator(p))
            .child(
                tool(p, "er-refresh", "refresh", "", tr::refresh(), Refresh, cx)
                    .when(busy, |b| b.opacity(0.5)),
            )
            .when(has_graph, |bar| {
                bar.child(
                    tool(
                        p,
                        "er-svg",
                        "export",
                        if compact { "" } else { "SVG" },
                        tr::er_export(),
                        Export,
                        cx,
                    )
                    .when(d.saving, |b| b.opacity(0.45)),
                )
            })
    }

    fn diagram_controls(&self, d: &Diagram, cx: &Context<Self>) -> Stateful<Div> {
        use Action::*;
        let p = self.palette();
        let cam = d.camera.get();
        row()
            .id("er-canvas-tools")
            .absolute()
            .bottom_3()
            .left_3()
            .occlude()
            .max_w(relative(0.94))
            .overflow_x_scroll()
            .gap_0()
            .p_1()
            .text_size(px(12.))
            .bg(p.panel)
            .rounded(px(7.))
            .shadow_sm()
            .border_1()
            .border_color(p.line)
            .child(
                tool(
                    p,
                    "er-keys",
                    "key",
                    if cam.size.0 > 430. { tr::er_keys() } else { "" },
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
            .child(separator(p))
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
                .w(px(48.))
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
        if d.linking != Linking::Off {
            let hint = if matches!(d.linking, Linking::Source(..)) {
                tr::er_link_target()
            } else {
                tr::er_link_hint()
            };
            return bar
                .child(glyph("fk").text_color(p.blue))
                .child(detail(hint.into(), p));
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
            let mut bar = bar
                .child(glyph("fk").text_color(p.blue))
                .child(detail(edge_label(graph, edge), p));
            if graph.edges.len() > 1 {
                let n = graph.edges.len();
                bar = bar
                    .child(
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
                    );
            }
            if let Some(li) = scene.link_index(i) {
                let on_delete = d
                    .state
                    .draft
                    .links
                    .get(li)
                    .map(|l| l.on_delete.as_str())
                    .unwrap_or("");
                return bar
                    .child(
                        tool(
                            p,
                            "er-on-delete",
                            "",
                            format!(
                                "{} {}",
                                tr::er_on_delete(),
                                draft::Draft::on_delete_label(on_delete)
                            ),
                            tr::er_on_delete(),
                            CycleOnDelete(i),
                            cx,
                        )
                        .when(d.creating, |b| b.opacity(0.5)),
                    )
                    .child(tool(
                        p,
                        "er-copy-link",
                        "copy",
                        "",
                        tr::er_copy_join(),
                        Copy(StringTarget::Edge(i)),
                        cx,
                    ))
                    .child(
                        tool(
                            p,
                            "er-del-link",
                            "trash",
                            if width < 1000. {
                                ""
                            } else {
                                tr::er_remove_link()
                            },
                            tr::er_remove_link(),
                            DeleteLink(i),
                            cx,
                        )
                        .text_color(p.bad)
                        .when(d.creating, |b| b.opacity(0.5)),
                    );
            }
            return bar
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
        if scene.is_draft(i) {
            let node = &graph.nodes[i];
            let id = &node.id;
            let table_id = scene
                .draft_index(i)
                .and_then(|idx| d.state.draft.tables.get(idx))
                .map(|t| t.id);
            let mut bar = bar
                .child(glyph("grid").text_color(p.blue))
                .child(detail(format!("{}.{}", id.schema, id.name), p))
                .child(tool(
                    p,
                    "er-copy-table",
                    "copy",
                    "",
                    tr::copy_qualified(),
                    Copy(StringTarget::Table(i)),
                    cx,
                ));
            if let Some(table_id) = table_id {
                bar = bar.child(
                    tool(
                        p,
                        "er-del-table",
                        "trash",
                        if narrow { "" } else { tr::er_remove_table() },
                        tr::er_remove_table(),
                        DeleteTable(table_id),
                        cx,
                    )
                    .text_color(p.bad)
                    .when(d.creating, |b| b.opacity(0.5)),
                );
            }
            return bar;
        }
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

    fn diagram_sql_panel(&self, d: &Diagram, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let count = d.state.draft.tables.len();
        let disabled = d.creating || d.sql_error.is_some() || d.sql.is_empty();
        let compact = d.camera.get().size.0 < 620.;
        let (message, color) = if count == 0 {
            (tr::er_model_empty().to_owned(), p.muted)
        } else if let Some(error) = &d.sql_error {
            (error.clone(), p.bad)
        } else {
            (tr::er_model_ready(count), p.muted)
        };
        crate::designer::preview::header(p, cx)
            .child(tool(
                p,
                "er-hide-sql",
                "down",
                if compact { "SQL" } else { tr::er_show_sql() },
                tr::er_hide_sql(),
                Action::ToggleSql,
                cx,
            ))
            .child(
                div()
                    .id("er-sql-status")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(message.clone())
                    .tooltip(move |w, cx| Tooltip::new(message.clone()).build(w, cx)),
            )
            .when(!d.sql.is_empty(), |bar| {
                bar.child(tool(
                    p,
                    "er-copy-sql",
                    "copy",
                    if compact { "" } else { tr::er_copy_sql() },
                    tr::er_copy_sql(),
                    Action::CopySql,
                    cx,
                ))
            })
            .when(count > 0, |bar| {
                bar.child(
                    p.primary_button(
                        "er-apply-model",
                        if d.creating {
                            tr::er_applying_model()
                        } else {
                            tr::er_apply_model()
                        },
                    )
                    .h(px(28.))
                    .when_else(
                        disabled,
                        |b| b.opacity(0.45).cursor_default(),
                        |b| {
                            b.on_click(cx.listener(|v, _, w, cx| {
                                v.diagram_action(Action::ApplyModel, w, cx)
                            }))
                        },
                    ),
                )
            })
    }

    fn diagram_sidebar(&self, d: &Diagram, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let form = d.form.as_ref()?;
        let scene = d.scene.as_ref()?.borrow();
        let selected = d.selected.and_then(Hit::table)?;
        let table = d.state.draft.tables.get(scene.draft_index(selected)?)?;
        if table.id != form.table || form.fields.len() != table.columns.len() {
            return None;
        }
        let p = self.palette();
        let busy = d.creating;
        let table_id = table.id;
        let input = |bound: &form::Bound| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .h(px(26.))
                .child(Input::new(&bound.input).small().w_full().disabled(busy))
        };
        let title = |label: &'static str, field: &form::Bound| {
            col()
                .gap_1()
                .child(div().text_color(p.muted).truncate().child(label))
                .child(input(field).w_full().flex_none())
        };
        let header = row()
            .h(px(40.))
            .flex_none()
            .px_3()
            .child(glyph("grid").text_color(p.blue))
            .child(
                bold(tr::er_draft_table())
                    .text_size(px(13.))
                    .flex_1()
                    .truncate(),
            )
            .child(
                tool(
                    p,
                    "er-close-sidebar",
                    "close",
                    "",
                    tr::close(),
                    Action::DismissInspector,
                    cx,
                )
                .px_1(),
            );
        let properties = row()
            .w_full()
            .flex_none()
            .px_3()
            .pb_3()
            .gap_2()
            .child(
                title(tr::er_schema_label(), &form.schema)
                    .w(relative(0.34))
                    .flex_none()
                    .debug_selector(|| "er-schema-field".to_string()),
            )
            .child(
                title(tr::designer_table_name(), &form.name)
                    .flex_1()
                    .debug_selector(|| "er-name-field".to_string()),
            );
        let columns = row()
            .w_full()
            .flex_none()
            .h(px(36.))
            .px_3()
            .gap_1()
            .border_t_1()
            .border_b_1()
            .border_color(p.line)
            .bg(toolbar_tint(p.bar, cx))
            .child(bold(tr::columns()).truncate())
            .child(
                div()
                    .text_color(p.muted)
                    .child(table.columns.len().to_string()),
            )
            .child(div().flex_1())
            .child(
                tool(
                    p,
                    "er-add-column",
                    "plus",
                    tr::designer_add_column(),
                    tr::designer_add_column(),
                    Action::AddColumn(table_id),
                    cx,
                )
                .debug_selector(|| "er-add-column".to_string())
                .px_1()
                .text_color(p.blue),
            )
            .child(
                tool(
                    p,
                    "er-add-id",
                    "key",
                    "ID",
                    tr::designer_add_id(),
                    Action::AddId(table_id),
                    cx,
                )
                .px_1(),
            )
            .when(busy, |b| b.opacity(0.5));
        let mut list = col()
            .w_full()
            .flex_1()
            .id(("er-inspector-fields", table_id as usize))
            .overflow_y_scroll()
            .track_scroll(&d.inspector_scroll);
        for (i, (field, column)) in form.fields.iter().zip(&table.columns).enumerate() {
            let flag = move |kind: Flag| {
                cx.listener(move |s, on: &bool, w, cx| {
                    s.diagram_action(Action::SetFlag(table_id, i, kind, *on), w, cx)
                })
            };
            let active = matches!(d.selected, Some(Hit::Column(_, ci)) if ci == i);
            let flags = row()
                .w_full()
                .h(px(22.))
                .flex_none()
                .gap_2()
                .whitespace_nowrap()
                .justify_between()
                .child(
                    Checkbox::new(("er-sidebar-pk", i))
                        .small()
                        .label("PK")
                        .checked(column.primary)
                        .disabled(busy)
                        .on_click(flag(Flag::Primary)),
                )
                .child(
                    Checkbox::new(("er-sidebar-nn", i))
                        .small()
                        .label("NOT NULL")
                        .checked(column.not_null)
                        .disabled(busy)
                        .on_click(flag(Flag::NotNull)),
                )
                .child(
                    Checkbox::new(("er-sidebar-ai", i))
                        .small()
                        .label(tr::designer_auto_short())
                        .checked(column.identity)
                        .disabled(busy)
                        .on_click(flag(Flag::Identity)),
                );
            list = list.child(
                col()
                    .w_full()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(p.line)
                    .when(active, |v| v.bg(p.selected))
                    .child(
                        row()
                            .w_full()
                            .h(px(28.))
                            .flex_none()
                            .gap_1()
                            .child(
                                div()
                                    .w(px(19.))
                                    .flex_none()
                                    .text_color(if active { p.blue } else { p.muted })
                                    .child((i + 1).to_string()),
                            )
                            .child(
                                input(&field.name)
                                    .flex_1()
                                    .debug_selector(move || format!("er-column-name-{i}")),
                            )
                            .child(
                                tool(
                                    p,
                                    ("er-sidebar-remove", i),
                                    "trash",
                                    "",
                                    tr::er_remove_column(),
                                    Action::RemoveColumn(table_id, i),
                                    cx,
                                )
                                .px_1()
                                .when(busy, |b| b.opacity(0.5)),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .flex_none()
                            .h(px(26.))
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(26.))
                                    .debug_selector(move || format!("er-column-type-{i}"))
                                    .child(field.ty.render(busy)),
                            )
                            .child(input(&field.default).flex_1()),
                    )
                    .child(flags),
            );
        }
        Some(
            col()
                .id("er-sidebar")
                .debug_selector(|| "er-sidebar".to_string())
                .w(px(INSPECTOR_WIDTH))
                .flex_none()
                .max_w(relative(0.52))
                .h_full()
                .overflow_hidden()
                .border_l_1()
                .border_color(p.line)
                .bg(panel_tint(p.panel, cx))
                .text_size(px(12.))
                .text_color(p.text)
                .child(header)
                .child(properties)
                .child(columns)
                .child(list.vertical_scrollbar(&d.inspector_scroll)),
        )
    }
}
