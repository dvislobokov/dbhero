use super::*;
use gpui_component::{scroll::ScrollableElement, tooltip::Tooltip};

impl Dialog {
    fn navigation(&self, p: Palette, cx: &Context<Shell>) -> Div {
        let mut tabs = col()
            .id("settings-tabs")
            .overflow_y_scroll()
            .gap_1()
            .px_2()
            .pb_3()
            .flex_1();
        let mut has_grid = false;
        for tab in Tab::ALL {
            if !tab.matches(&self.query) {
                continue;
            }
            if tab.is_grid() && !has_grid {
                tabs = tabs.child(
                    bold(tr::grid_data())
                        .flex_none()
                        .mt_3()
                        .pb_1()
                        .px_2()
                        .text_xs()
                        .text_color(p.muted),
                );
                has_grid = true;
            }
            let active = self.tab == tab;
            tabs = tabs.child(
                row()
                    .id(("settings-tab", tab as usize))
                    .flex_none()
                    .px_2()
                    .h(px(34.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.selected).text_color(p.blue))
                    .when(!active, |d| d.hover(move |d| d.bg(p.hover)))
                    .child(glyph(tab.icon()).text_color(if active { p.blue } else { p.muted }))
                    .child(div().truncate().child(tab.title()))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(dialog) = &mut s.settings {
                            dialog.tab = tab;
                            dialog.scroll = ScrollHandle::new();
                            w.focus(&dialog.focus);
                            cx.notify();
                        }
                    })),
            );
        }
        col()
            .flex_none()
            .w(px(250.))
            .h_full()
            .bg(panel_tint(p.panel, cx))
            .border_r_1()
            .border_color(p.line)
            .child(
                div().p_3().child(
                    Input::new(&self.search)
                        .small()
                        .prefix(glyph("search"))
                        .cleanable(true),
                ),
            )
            .child(tabs)
    }

    fn preview(&self, p: Palette) -> Div {
        use dbhero_engine::{Kind, Temporal};
        let d = self.draft;
        let g = d.grid;
        let sample = col()
            .flex_none()
            .rounded(px(5.))
            .overflow_hidden()
            .border_1()
            .border_color(p.line);
        if self.tab == Tab::Appearance {
            // Paint against a fixed background to preview the two independent
            // opacities without changing the open workspace before Save.
            let backdrop = linear_gradient(
                125.,
                linear_color_stop(rgb(0x2877bb), if d.blur { 0. } else { 0.49 }),
                linear_color_stop(rgb(0x8185bc), if d.blur { 1. } else { 0.50 }),
            );
            let panel = dbhero_ui::panel_surface(p.panel, d.surface());
            let editor = dbhero_ui::editor_surface(p.bg, d.surface());
            let tree = col()
                .flex_none()
                .w(relative(0.32))
                .h_full()
                .bg(panel)
                .px_3()
                .py_2()
                .gap_1()
                .border_r_1()
                .border_color(p.line)
                .child(
                    row()
                        .child(glyph("schema").text_color(p.blue))
                        .child("public"),
                )
                .child(
                    row()
                        .h(px(28.))
                        .pl_4()
                        .rounded(px(3.))
                        .bg(p.selected)
                        .child(glyph("grid").text_color(p.blue))
                        .child(div().truncate().child("customers")),
                )
                .child(
                    row()
                        .h(px(28.))
                        .pl_4()
                        .child(glyph("grid").text_color(p.muted))
                        .child(div().truncate().child("orders")),
                );
            let sql = col()
                .flex_1()
                .h_full()
                .bg(editor)
                .font_family(code_font())
                .p_3()
                .gap_1()
                .child(
                    row()
                        .child(
                            div()
                                .text_color(dbhero_ui::sql_keyword(d.light))
                                .child("SELECT"),
                        )
                        .child("id, city"),
                )
                .child(
                    row()
                        .child(
                            div()
                                .text_color(dbhero_ui::sql_keyword(d.light))
                                .child("FROM"),
                        )
                        .child("customers"),
                )
                .child(
                    row()
                        .child(
                            div()
                                .text_color(dbhero_ui::sql_keyword(d.light))
                                .child("LIMIT"),
                        )
                        .child("10;"),
                );
            return sample
                .bg(backdrop)
                .text_color(p.text)
                .child(row().gap_0().h(px(108.)).child(tree).child(sql));
        }
        if self.tab == Tab::Editor {
            let word = |sql: &str| {
                div()
                    .text_color(dbhero_ui::sql_keyword(d.light))
                    .child(if d.uppercase {
                        sql.to_owned()
                    } else {
                        sql.to_lowercase()
                    })
            };
            return sample
                .bg(p.panel)
                .text_color(p.text)
                .font_family(code_font())
                .text_size(px(d.font_size.into()))
                .p_3()
                .child(row().child(word("SELECT")).child("id, city"))
                .child(row().child(word("FROM")).child("customers"))
                .child(row().child(word("WHERE")).child("orders > 0;"));
        }
        let height = px(g.row_height(d.compact));
        let cell = |width: f32, s: String| {
            div()
                .w(relative(width))
                .px_2()
                .h_full()
                .line_height(height)
                .when(g.column_lines, |d| d.border_r_1().border_color(p.line))
                .truncate()
                .child(s)
        };
        let pager = || {
            // The preview is illustrative. Nothing is fetched when changing a
            // page size, even if an open SQL console has a live result.
            let n = d.page_size.clamp(1, 10_000);
            row()
                .h(px(30.))
                .px_2()
                .flex_none()
                .bg(p.panel)
                .text_size(px(12.))
                .text_color(p.muted)
                .when(g.pager_bottom, |d| d.border_t_1())
                .when(!g.pager_bottom, |d| d.border_b_1())
                .border_color(p.line)
                .child(div().flex_1())
                .child(glyph("left"))
                .child(tr::page_range(1, 1, n))
                .child(glyph("right"))
                .child(div().ml_2().text_color(p.text).child(tr::page_rows(n)))
                .child(glyph("down"))
        };
        let mut table = sample
            .when(self.tab == Tab::Layout && !g.pager_bottom, |d| {
                d.child(pager())
            })
            .bg(p.bg)
            .text_color(p.text)
            .when(g.monospace, |d| d.font_family(code_font()))
            .text_size(px(g.font_size.into()))
            .child(
                row()
                    .gap_0()
                    .bg(p.bar)
                    .h(height)
                    .border_b_1()
                    .border_color(p.line)
                    .child(cell(0.26, "amount".into()))
                    .child(cell(0.46, "created_at".into()))
                    .child(cell(0.15, "paid".into()))
                    .child(cell(0.13, "note".into())),
            );
        for (i, (amount, stamp, paid)) in [
            ("1234567.8900", "2026-12-17 19:25:30+03", "t"),
            ("5678.00", "2026-12-18 00:17:02+03", "f"),
        ]
        .into_iter()
        .enumerate()
        {
            let timestamp = g.display(
                &dbhero_engine::Cell::new(stamp, Kind::Text),
                Some(Temporal::TimestampWithZone),
            );
            table = table.child(
                row()
                    .gap_0()
                    .h(height)
                    .when(i == 1 && g.striped, |d| d.bg(p.panel))
                    .when(i == 0 && g.row_lines, |d| {
                        d.border_b_1().border_color(p.line)
                    })
                    .child(
                        cell(0.26, g.number(amount))
                            .text_right()
                            .font_family(code_font()),
                    )
                    .child(
                        cell(0.46, timestamp.clone())
                            .id(("settings-date", i))
                            .tooltip(move |w, cx| Tooltip::new(timestamp.clone()).build(w, cx)),
                    )
                    .child(cell(
                        0.15,
                        g.display(&dbhero_engine::Cell::new(paid, Kind::Bool), None),
                    ))
                    .child(
                        cell(0.13, g.nulls.label().into())
                            .text_color(p.muted)
                            .italic(),
                    ),
            );
        }
        table.when(self.tab == Tab::Layout && g.pager_bottom, |d| {
            d.child(pager())
        })
    }

    fn form(&self, p: Palette, cx: &Context<Shell>) -> Div {
        if !self.tab.matches(&self.query) {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(div().text_color(p.muted).child(tr::grid_no_match()))
                .child(
                    p.button("clear-settings-filter", "close", tr::grid_clear_search())
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Some(dialog) = &s.settings {
                                dialog.search.update(cx, |field, cx| {
                                    field.set_value("", w, cx);
                                    field.focus(w, cx)
                                });
                            }
                        })),
                );
        }
        let mut fields = col()
            .id(("settings-body", self.tab as usize))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_5()
            .pb_5()
            .gap_4();
        for (name, items) in self.tab.groups() {
            let mut rows = items
                .iter()
                .filter(|item| item.matches(self.tab, name, &self.query))
                .peekable();
            if rows.peek().is_none() {
                continue;
            }
            let mut group = col().flex_none().gap_2().child(
                row()
                    .gap_3()
                    .child(bold(name).text_color(p.muted))
                    .child(div().flex_1().h(px(1.)).bg(p.line)),
            );
            for &field in rows {
                let mut line = col().flex_none().gap_1().child(
                    row()
                        .min_h(px(30.))
                        .gap_4()
                        .child(div().flex_1().min_w_0().child(field.title()))
                        .child(field.control(self, p, cx)),
                );
                if let Some(note) = field.note() {
                    line = line.child(div().text_color(p.muted).text_xs().child(note));
                }
                group = group.child(line);
            }
            fields = fields.child(group);
        }
        if !matches!(self.tab, Tab::Behavior | Tab::General) {
            fields = fields.child(
                col()
                    .gap_2()
                    .flex_none()
                    .child(bold(tr::grid_preview()).text_color(p.muted))
                    .child(self.preview(Palette::new(self.draft.light)))
                    .when(matches!(self.tab, Tab::Values | Tab::Formats), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(tr::grid_display_hint()),
                        )
                    }),
            );
        }
        col()
            .flex_1()
            .h_full()
            .bg(panel_tint(p.bg, cx))
            .child(
                row()
                    .h(px(54.))
                    .flex_none()
                    .px_5()
                    .when(self.tab.is_grid(), |d| {
                        d.child(div().text_color(p.muted).child(tr::grid_settings()))
                            .child(glyph("right").text_color(p.muted))
                    })
                    .child(bold(self.tab.title()).text_size(px(16.))),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(fields)
                    .vertical_scrollbar(&self.scroll),
            )
    }

    pub(in crate::shell) fn render(&self, p: Palette, cx: &mut Context<Shell>) -> Div {
        let panel = dialog_frame(p)
            .w(px(990.))
            .h(px(694.))
            .max_w_full()
            .max_h_full()
            .child(
                row()
                    .h(px(46.))
                    .rounded_tl(DIALOG_INNER)
                    .rounded_tr(DIALOG_INNER)
                    .bg(toolbar_tint(p.panel, cx))
                    .flex_none()
                    .px_4()
                    .border_b_1()
                    .border_color(p.line)
                    .child(glyph("settings").text_color(p.blue))
                    .child(bold(tr::settings()).text_size(px(15.)))
                    .child(div().flex_1())
                    .child(
                        p.button("close-settings", "close", "")
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss_settings(w, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation(p, cx))
                    .child(self.form(p, cx)),
            )
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .bg(panel_tint(p.panel, cx))
                        .px_4()
                        .py_2()
                        .text_color(p.bad)
                        .line_clamp(2)
                        .child(error),
                )
            })
            .child(
                row()
                    .flex_none()
                    .h(px(58.))
                    .rounded_bl(DIALOG_INNER)
                    .rounded_br(DIALOG_INNER)
                    .bg(toolbar_tint(p.panel, cx))
                    .border_t_1()
                    .border_color(p.line)
                    .px_4()
                    .when(self.tab.matches(&self.query), |d| {
                        d.child(
                            p.button("settings-reset", "undo", tr::grid_restore())
                                .text_color(p.muted)
                                .on_click(cx.listener(|s, _, w, cx| {
                                    if let Some(dialog) = &mut s.settings {
                                        dialog.tab.reset(&mut dialog.draft);
                                        if dialog.tab == Tab::Layout {
                                            let size = dialog.draft.page_size.to_string();
                                            dialog.page_size.update(cx, |field, cx| {
                                                field.set_value(size, w, cx)
                                            });
                                        }
                                        motion::set_enabled(dialog.draft.motion, cx);
                                        dialog.error = None;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        p.button("cancel-settings", "", tr::cancel())
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss_settings(w, cx))),
                    )
                    .child(
                        p.primary_button("save-settings", tr::save())
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(dialog) = &s.settings {
                                    s.save_settings(dialog.draft, w, cx);
                                }
                            })),
                    ),
            );
        motion::dialog(panel).track_focus(&self.focus)
    }
}
