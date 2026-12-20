use super::*;
use gpui_component::resizable::{h_resizable, resizable_panel};
use std::ops::Range;

#[derive(Clone, Copy)]
enum CopyPart {
    Fragment,
    Path,
    Sql,
}

impl JsonEditor {
    fn copy(&mut self, part: CopyPart, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.as_ref() else {
            if matches!(part, CopyPart::Fragment) && matches!(self.status, Status::Valid) {
                cx.write_to_clipboard(ClipboardItem::new_string(self.source.to_string()));
                self.message = Some(tr::copied());
                cx.notify();
            }
            return;
        };
        let Some(node) = tree.nodes.get(self.selected) else {
            return;
        };
        let content = match part {
            CopyPart::Fragment => self.source[node.span.clone()].to_owned(),
            CopyPart::Path => tree.path(self.selected),
            CopyPart::Sql => {
                let Some(sql) = tree.sql(self.selected, &self.doc.column, self.doc.dialect) else {
                    return;
                };
                sql
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        self.message = Some(tr::copied());
        cx.notify();
    }

    fn tree_panel(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut panel = col().size_full().bg(panel_tint(p.panel, cx)).child(
            row()
                .h(px(45.))
                .flex_none()
                .px_2()
                .gap_1()
                .border_b_1()
                .border_color(p.line)
                .child(
                    Input::new(&self.search)
                        .small()
                        .flex_1()
                        .min_w_0()
                        .prefix(glyph("search")),
                )
                .child(
                    p.button("json-collapse", "collapse", "")
                        .px_1()
                        .tooltip(|w, cx| Tooltip::new(tr::json_tree()).build(w, cx))
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.open = HashSet::from([0]);
                            s.update_selection(0);
                            s.search.update(cx, |v, cx| v.set_value("", w, cx));
                            s.filter(cx);
                        })),
                ),
        );
        let Some(tree) = self.tree.clone() else {
            if matches!(self.status, Status::Valid) {
                panel = panel.child(div().p_3().text_color(p.muted).child(tr::json_large()));
            }
            return panel;
        };
        if self.rows.is_empty() {
            return panel.child(div().p_3().text_color(p.muted).child(tr::json_no_matches()));
        }
        let rows = self.rows.clone();
        let source = self.source.clone();
        let filtering = self.search.read(cx).text().len() != 0;
        let list = uniform_list(
            "json-nodes",
            rows.len(),
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .map(|pos| {
                        let i = rows[pos];
                        let node = &tree.nodes[i];
                        let expandable = node.children > 0;
                        let selected = s.selected == i;
                        let expanded = filtering || s.open.contains(&i);
                        let tint = match node.token {
                            b'"' => p.good,
                            b'{' | b'[' | b'n' => p.muted,
                            _ => p.blue,
                        };
                        let abbreviate = |v: &str| {
                            let mut out: String = v
                                .chars()
                                .take(128)
                                .map(|c| if c.is_control() { ' ' } else { c })
                                .collect();
                            if out.len() < v.len() {
                                out.push('…')
                            }
                            out
                        };
                        row()
                            .id(("json-node", i))
                            .debug_selector(move || format!("json-node-{i}"))
                            .w_full()
                            .h(px(26.))
                            .line_height(px(26.))
                            .pl(px(6. + (node.depth.min(9) as f32) * 13.))
                            .pr_2()
                            .gap_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(selected, |d| d.bg(p.selected))
                            .when(!selected, |d| d.hover(move |d| d.bg(p.hover)))
                            .child(div().w(px(16.)).flex_none().when(expandable, |d| {
                                d.child(glyph(if expanded { "down" } else { "right" }))
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .min_w_0()
                                    .max_w(relative(0.60))
                                    .child(abbreviate(&node.label())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .min_w_0()
                                    .text_color(tint)
                                    .child(abbreviate(&node.summary(&source))),
                            )
                            .on_click(cx.listener(move |v, _, w, cx| v.pick(i, w, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full();
        panel.child(col().p_1().flex_1().child(list))
    }

    fn source_panel(&self, p: Palette, cx: &Context<Self>) -> Div {
        let readonly = self.doc.destination == Destination::View;
        let valid = matches!(self.status, Status::Valid);
        col()
            .size_full()
            .child(
                row()
                    .h(px(45.))
                    .px_2()
                    .gap_1()
                    .bg(panel_tint(p.panel, cx))
                    .flex_none()
                    .border_b_1()
                    .border_color(p.line)
                    .child(bold(tr::json_text()).truncate().min_w_0())
                    .child(div().flex_1())
                    .children(
                        [
                            (true, "json-format", "format", tr::json_format()),
                            (false, "json-compact", "density", tr::json_minify()),
                        ]
                        .map(|(pretty, id, icon, label)| {
                            p.button(id, icon, label)
                                .debug_selector(move || id.to_owned())
                                .when(!valid, |b| b.opacity(0.4))
                                .when(valid, |b| {
                                    b.on_click(
                                        cx.listener(move |s, _, w, cx| s.format(pretty, w, cx)),
                                    )
                                })
                        }),
                    )
                    .child(
                        p.button("json-reset", "undo", "")
                            .tooltip(|w, cx| Tooltip::new(tr::json_reset()).build(w, cx))
                            .on_click(cx.listener(|s, _, w, cx| {
                                let initial = s
                                    .doc
                                    .original
                                    .as_ref()
                                    .filter(|v| v.kind != db::Kind::Null)
                                    .map_or_else(String::new, |v| v.text.clone());
                                s.update_selection(0);
                                s.replace(initial, w, cx);
                            })),
                    ),
            )
            .child(
                col().flex_1().bg(editor_tint(p.bg, cx)).p_2().child(
                    Input::new(&self.input)
                        .appearance(false)
                        .disabled(readonly)
                        .size_full()
                        .font_family(code_font())
                        .text_size(px(14.)),
                ),
            )
    }

    fn path_bar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let can_copy = self.tree.is_some();
        let sql_ok = self.can_copy_sql;
        row()
            .h(px(39.))
            .flex_none()
            .px_3()
            .gap_1()
            .bg(panel_tint(p.panel, cx))
            .border_t_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.blue)
                    .font_family(code_font())
                    .child(self.display_path.clone()),
            )
            .children(
                [
                    (
                        "json-copy-fragment",
                        if self.selected == 0 || !can_copy {
                            tr::json_copy()
                        } else {
                            tr::json_fragment()
                        },
                        CopyPart::Fragment,
                        can_copy || matches!(self.status, Status::Valid),
                    ),
                    ("json-copy-path", tr::json_path(), CopyPart::Path, can_copy),
                    ("json-copy-sql", tr::json_sql(), CopyPart::Sql, sql_ok),
                ]
                .map(|(id, label, part, enabled)| {
                    p.button(id, "copy", label)
                        .debug_selector(move || id.to_owned())
                        .when(!enabled, |b| b.opacity(0.4))
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |s, _, _, cx| s.copy(part, cx)))
                        })
                }),
            )
    }

    fn footer(&self, p: Palette, cx: &Context<Self>) -> Div {
        let readonly = self.doc.destination == Destination::View;
        let valid = matches!(self.status, Status::Valid);
        let (label, color) = match &self.status {
            Status::Checking => (tr::json_checking(), p.muted),
            Status::Error(error) => (error.as_str(), p.bad),
            Status::Syntax(error) => (error.message.as_str(), p.bad),
            Status::Valid => (self.message.unwrap_or_else(tr::json_valid), p.good),
            Status::Unset if readonly => ("SQL NULL", p.muted),
            Status::Unset if self.doc.original.is_none() && self.doc.defaulted => {
                (tr::json_default(), p.muted)
            }
            Status::Unset if self.doc.original.is_none() && !self.doc.nullable => {
                (tr::edit_required_value(), p.muted)
            }
            Status::Unset => (tr::json_null(), p.muted),
        };
        row()
            .rounded_bl(DIALOG_INNER)
            .rounded_br(DIALOG_INNER)
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .bg(toolbar_tint(p.bar, cx))
            .border_t_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(color)
                    .child(label.to_owned()),
            )
            .when(matches!(self.status, Status::Syntax(_)), |r| {
                r.child(
                    p.button("json-goto-error", "right", tr::json_jump())
                        .debug_selector(|| "json-goto-error".into())
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Status::Syntax(error) = &s.status {
                                s.jump(error.offset, w, cx);
                            }
                        })),
                )
            })
            .when(!readonly, |r| {
                r.child(
                    p.button("json-null", "", tr::json_set_null())
                        .debug_selector(|| "json-null".into())
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(Outcome::Apply(db::Cell::null()))),
                        ),
                )
            })
            .child(
                p.button(
                    "json-cancel",
                    "",
                    if readonly {
                        tr::json_done()
                    } else {
                        tr::cancel()
                    },
                )
                .debug_selector(|| "json-cancel".into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Outcome::Cancel))),
            )
            .when(!readonly, |r| {
                r.child(
                    p.primary_button("json-apply", tr::json_stage())
                        .debug_selector(|| "json-apply".into())
                        .when(!valid, |b| b.opacity(0.4))
                        .when(valid || matches!(self.status, Status::Checking), |b| {
                            b.on_click(cx.listener(|s, _, _, cx| s.apply(cx)))
                        }),
                )
            })
    }
}

impl Render for JsonEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(dbhero_ui::SurfacePrefs::current(cx).light);
        dialog_frame(p)
            .capture_action(cx.listener(|s, e: &gpui_component::input::Enter, w, cx| {
                if e.secondary {
                    cx.stop_propagation();
                    w.prevent_default();
                    s.apply(cx);
                }
            }))
            .capture_action(cx.listener(|_, _: &gpui_component::input::Escape, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                cx.emit(Outcome::Cancel);
            }))
            .w(px(1100.))
            .h(px(690.))
            .max_w_full()
            .max_h_full()
            .child(
                row()
                    .flex_none()
                    .h(px(46.))
                    .px_3()
                    .gap_2()
                    .rounded_tl(DIALOG_INNER)
                    .rounded_tr(DIALOG_INNER)
                    .bg(toolbar_tint(p.bar, cx))
                    .border_b_1()
                    .border_color(p.line)
                    .child(glyph("code").text_color(p.blue))
                    .child(bold(if self.doc.destination == Destination::View {
                        "JSON"
                    } else {
                        tr::json_edit()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(self.doc.column.clone()),
                    )
                    .when(self.doc.destination == Destination::View, |r| {
                        r.child(glyph("shield")).child(tr::read_only())
                    })
                    .child(div().text_color(p.muted).child(format!(
                        "{} · {} B",
                        self.doc.dialect.label(),
                        self.input.read(cx).text().len()
                    )))
                    .child(
                        p.button("json-close", "close", "")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Outcome::Cancel))),
                    ),
            )
            .child(
                col().flex_1().child(
                    h_resizable("json-split")
                        .child(
                            resizable_panel()
                                .size(px(320.))
                                .size_range(px(205.)..px(620.))
                                .child(self.tree_panel(p, cx)),
                        )
                        .child(
                            resizable_panel()
                                .size_range(px(360.)..px(1500.))
                                .child(self.source_panel(p, cx)),
                        ),
                ),
            )
            .child(self.path_bar(p, cx))
            .child(self.footer(p, cx))
    }
}
