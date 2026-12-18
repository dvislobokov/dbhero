use super::*;
use gpui_component::{Icon, IconName, scroll::ScrollableElement};

impl Designer {
    pub(super) fn caption(&self) -> String {
        let name = if self.design.name.is_empty() {
            "table_name"
        } else {
            &self.design.name
        };
        let target = format!("{}.{name}", self.design.schema);
        let database = self.source.label();
        if self.design.dialect.mysql() && self.design.schema == database {
            target
        } else {
            format!("{database} · {target}")
        }
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let title = match self.stage {
            Stage::Editing | Stage::Discard => msg::title(),
            Stage::Applying => msg::applying(),
            _ => msg::confirm_title(),
        };
        let context = if matches!(
            self.stage,
            Stage::Review | Stage::Applying | Stage::Unconfirmed
        ) {
            format!("{} · {}", self.caption(), self.source.endpoint())
        } else {
            self.caption()
        };
        let context = format!("{} · {context}", self.design.dialect.label());
        let hint = context.clone();
        p.strip()
            .bg(toolbar_tint(p.bar, cx))
            .h(px(48.))
            .gap_3()
            .child(logo(self.source.driver(), 21.))
            .child(bold(title).text_size(px(15.)).flex_none())
            .child(div().w(px(1.)).h(px(18.)).bg(p.line))
            .child(
                div()
                    .id("create-table-target")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.muted)
                    .child(context)
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
            )
            .when(!self.applying(), |d| {
                d.child(
                    p.button("create-table-close", "close", "")
                        .px_1()
                        .tooltip(|w, cx| Tooltip::new(msg::close()).build(w, cx))
                        .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                )
            })
    }

    pub(super) fn tree_index(&self, item: Item) -> usize {
        if item.group == Group::Table {
            return 0;
        }
        let mut row = 1;
        for group in draft::groups(self.design.dialect) {
            row += 1;
            if group == item.group {
                return row + item.index;
            }
            if !self.folded.contains(&group) {
                row += group.count(&self.design)
            }
        }
        0
    }

    fn object_row(&self, item: Item, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let root = item.group == Group::Table;
        let title = item.title(&self.design);
        let column_type = (item.group == Group::Columns).then(|| {
            if self.design.dialect == Dialect::Ms && self.column_drafts[item.index].computed {
                "PERSISTED"
            } else {
                self.design.columns[item.index].data_type.as_str()
            }
        });
        let hint = column_type.map_or_else(|| title.clone(), |ty| format!("{title} · {ty}"));
        let primary =
            item.group == Group::Columns
                && self.design.keys.iter().any(|k| {
                    k.primary && k.columns.contains(&self.design.columns[item.index].name)
                });
        let icon = if primary { "key" } else { item.group.icon() };
        row()
            .id(SharedString::from(format!(
                "ddl-item-{:?}-{}",
                item.group, item.index
            )))
            .flex_none()
            .h(px(30.))
            .pr_2()
            .pl(px(if root { 10. } else { 38. }))
            .gap_2()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |e| e.bg(p.hover))
            .when(self.selected == item, |e| {
                e.bg(p.selected).text_color(p.blue)
            })
            .when(root, |e| e.font_weight(FontWeight::SEMIBOLD))
            .child(glyph(icon).text_color(if primary || root { p.blue } else { p.muted }))
            .child(div().min_w_0().flex_1().truncate().child(title))
            .when_some(column_type, |e, ty| {
                e.child(
                    div()
                        .max_w(relative(0.42))
                        .text_xs()
                        .text_color(p.muted)
                        .truncate()
                        .child(if self.design.dialect == Dialect::Pg {
                            draft::short_type(ty)
                        } else {
                            ty.to_owned()
                        }),
                )
            })
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .on_click(cx.listener(move |v, _, w, cx| v.choose(item, w, cx)))
    }

    fn tree(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut list = col()
            .size_full()
            .id("ddl-tree")
            .overflow_y_scroll()
            .track_scroll(&self.tree_scroll)
            .p_2()
            .child(self.object_row(Item::default(), cx));
        for group in draft::groups(self.design.dialect) {
            let count = group.count(&self.design);
            let expanded = !self.folded.contains(&group);
            let title = group.title();
            let header = row()
                .id(("ddl-branch", group as usize))
                .flex_1()
                .min_w_0()
                .h(px(30.))
                .px_1()
                .gap_1()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.hover))
                .child(
                    glyph(if expanded { "down" } else { "right" })
                        .size(px(14.))
                        .text_color(p.muted)
                        .when(count == 0, |d| d.opacity(0.)),
                )
                .child(glyph("folder").text_color(p.blue))
                .child(div().ml_1().truncate().child(title))
                .child(div().text_xs().text_color(p.muted).child(count.to_string()))
                .on_click(cx.listener(move |v, _, w, cx| {
                    if count == 0 {
                        v.add(group, w, cx);
                    } else if !v.folded.remove(&group) {
                        v.folded.insert(group);
                    }
                    cx.notify();
                }));
            let add = p
                .button(("ddl-add", group as usize), "plus", "")
                .px_1()
                .h(px(24.))
                .tooltip(move |w, cx| {
                    Tooltip::new(format!("{} · {}", msg::add(), group.singular())).build(w, cx)
                })
                .on_click(cx.listener(move |v, _, w, cx| v.add(group, w, cx)));
            list = list.child(
                row()
                    .pl_1()
                    .gap_1()
                    .h(px(31.))
                    .flex_none()
                    .child(header)
                    .child(add),
            );
            if expanded {
                for index in 0..count {
                    list = list.child(self.object_row(Item { group, index }, cx));
                }
            }
        }
        div()
            .relative()
            .h_full()
            .bg(panel_tint(p.panel, cx))
            .w(relative(0.28))
            .min_w(px(241.))
            .max_w(px(335.))
            .border_r_1()
            .border_color(p.line)
            .child(list)
            .vertical_scrollbar(&self.tree_scroll)
    }

    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let item = self.selected;
        let table = item.group == Group::Table;
        let title = if table {
            msg::table_section().to_owned()
        } else {
            format!("{} · {}", item.group.singular(), item.title(&self.design))
        };
        let mut bar = row()
            .h(px(39.))
            .gap_1()
            .px_3()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .child(glyph(item.group.icon()).text_color(p.blue))
            .child(bold(title).ml_1().min_w_0().flex_1().truncate());
        if !table {
            for (id, delta, icon, hint, enabled) in [
                ("ddl-up", -1, IconName::ArrowUp, msg::up(), item.index > 0),
                (
                    "ddl-down",
                    1,
                    IconName::ArrowDown,
                    msg::down(),
                    item.index + 1 < item.group.count(&self.design),
                ),
            ] {
                bar = bar.child(
                    p.button(id, "", "")
                        .px_1()
                        .child(Icon::new(icon).small().text_color(p.muted))
                        .when(!enabled, |d| d.opacity(0.35).cursor_default())
                        .when(enabled, |d| {
                            d.on_click(cx.listener(move |v, _, w, cx| v.shift(delta, w, cx)))
                        })
                        .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx)),
                );
            }
            bar = bar.child(
                p.button("ddl-remove", "trash", "")
                    .px_1()
                    .tooltip(|w, cx| Tooltip::new(msg::remove()).build(w, cx))
                    .on_click(cx.listener(|v, _, w, cx| v.remove(w, cx))),
            );
        }
        if (table && !self.design.columns.is_empty()) || item.group == Group::Columns {
            bar = bar.child(
                p.button("ddl-column", "plus", msg::new_column())
                    .text_color(p.blue)
                    .on_click(cx.listener(|v, _, w, cx| v.add(Group::Columns, w, cx))),
            );
        }
        bar
    }

    fn editor(&self, cx: &Context<Self>) -> Div {
        div().flex().flex_1().min_h_0().child(self.tree(cx)).child(
            col()
                .flex_1()
                .bg(panel_tint(self.palette.bg, cx))
                .child(self.toolbar(cx))
                .child(self.properties(cx)),
        )
    }

    fn sql_panel(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let editing = matches!(self.stage, Stage::Editing | Stage::Discard);
        let mut bar = p
            .strip()
            .bg(toolbar_tint(p.bar, cx))
            .h(px(34.))
            .gap_2()
            .px_2()
            .border_t_1()
            .border_color(p.line);
        if editing {
            bar = bar.child(
                p.button(
                    "toggle-ddl-preview",
                    if self.expanded { "down" } else { "right" },
                    msg::preview(),
                )
                .px_1()
                .on_click(cx.listener(|v, _, _, cx| {
                    v.expanded = !v.expanded;
                    cx.notify();
                })),
            );
        } else {
            bar = bar.child(glyph("code")).child(bold(msg::preview()));
        }
        if self.validation.is_some() {
            bar = bar.child(div().text_xs().text_color(p.muted).child(msg::draft()));
        }
        bar = bar.child(div().flex_1());
        if self.can_review() && !self.applying() {
            bar = bar.child(
                p.button(
                    "ddl-copy",
                    if self.copied { "check" } else { "copy" },
                    if self.copied {
                        msg::copied()
                    } else {
                        msg::copy()
                    },
                )
                .text_xs()
                .when(self.copied, |d| d.text_color(p.good))
                .on_click(cx.listener(|v, _, w, cx| {
                    if v.can_review() {
                        if v.pending_highlight.is_some() {
                            v.highlight(w, cx);
                        }
                        cx.write_to_clipboard(ClipboardItem::new_string(v.sql.clone()));
                        v.copied = true;
                        cx.notify();
                    }
                })),
            );
        }
        col()
            .min_h_0()
            .child(bar)
            .when(editing, |d| {
                d.flex_none()
                    .when(self.expanded, |e| e.h(relative(0.32)).min_h(px(115.)))
            })
            .when(!editing, |d| d.flex_1())
            .when(self.expanded || !editing, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .bg(editor_tint(p.bg, cx))
                        .overflow_hidden()
                        .child(
                            Input::new(&self.preview)
                                .disabled(true)
                                .h_full()
                                .w_full()
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false),
                        ),
                )
            })
    }

    fn notice(&self, text: &str, color: Rgba, cx: &App) -> Div {
        row()
            .bg(panel_tint(self.palette.bg, cx))
            .px_4()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(self.palette.line)
            .child(glyph("shield").text_color(color))
            .child(
                div()
                    .text_color(color)
                    .flex_1()
                    .min_w_0()
                    .child(text.to_owned()),
            )
    }

    fn footer(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let status = self.error.as_deref().or(self.validation.as_deref());
        let mut bar = row()
            .flex_none()
            .px_4()
            .py_2()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .bg(toolbar_tint(p.bar, cx));
        let mut info = div().min_w_0().flex_1();
        let editing = matches!(self.stage, Stage::Editing | Stage::Discard);
        if editing && let Some(issue) = status {
            let hint = issue.to_owned();
            let color = if self.dirty { p.bad } else { p.muted };
            info = info.child(
                div()
                    .id("ddl-validation")
                    .truncate()
                    .text_color(color)
                    .child(issue.to_owned())
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
            );
        } else if editing && self.can_review() {
            info = info.child(
                row()
                    .gap_1()
                    .text_color(p.good)
                    .child(glyph("check").text_color(p.good))
                    .child(msg::ready()),
            );
        } else if self.applying() {
            info = info.child(div().text_color(p.muted).child(msg::wait()));
        }
        bar = bar.child(info);
        match self.stage {
            Stage::Editing | Stage::Discard => bar
                .child(
                    p.button("ddl-cancel", "", msg::cancel())
                        .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                )
                .child(
                    p.primary_button("ddl-review", msg::review())
                        .when(!self.can_review(), |d| d.opacity(0.4).cursor_default())
                        .when(self.can_review(), |d| {
                            d.on_click(cx.listener(|v, _, w, cx| v.review(w, cx)))
                        }),
                ),
            Stage::Review => {
                let enabled = self.options.as_ref().is_some_and(|o| o.can_create);
                bar.child(
                    p.button("ddl-back", "left", msg::back())
                        .on_click(cx.listener(|v, _, w, cx| v.back(w, cx))),
                )
                .child(
                    p.primary_button("ddl-apply", msg::confirm())
                        .when(!enabled, |d| d.opacity(0.4).cursor_default())
                        .when(enabled, |d| {
                            d.on_click(cx.listener(|v, e: &ClickEvent, w, cx| {
                                // A second click on Review at the same position is not consent.
                                if e.click_count() == 1 {
                                    v.apply(w, cx);
                                }
                            }))
                        }),
                )
            }
            Stage::Applying => bar.child(glyph("time")).child(msg::applying()),
            Stage::Unconfirmed => bar.child(
                p.button("ddl-dismiss", "", msg::close())
                    .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
            ),
        }
    }

    pub(super) fn discard_panel(p: Palette, cx: &Context<Self>) -> Div {
        motion::dialog(
            col()
                .w(px(520.))
                .max_w_full()
                .max_h_full()
                .bg(panel_tint(p.panel, cx))
                .border_1()
                .border_color(p.line)
                .rounded(px(8.))
                .shadow_lg()
                .p_5()
                .gap_3()
                .child(bold(msg::discard_title()).text_size(px(16.)))
                .child(div().text_color(p.muted).child(msg::unsaved()))
                .child(
                    row()
                        .mt_2()
                        .justify_end()
                        .child(
                            p.button("ddl-retain", "", msg::keep())
                                .on_click(cx.listener(|v, _, w, cx| v.back(w, cx))),
                        )
                        .child(
                            p.button("ddl-delete-draft", "trash", msg::discard())
                                .text_color(p.bad)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed::Cancelled))),
                        ),
                ),
        )
    }

    fn content(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut body = col().flex_1().overflow_hidden();
        if self.options.is_none() {
            let mut loading = col().flex_1().justify_center().items_center().p_5().gap_3();
            if let Some(error) = &self.loading_error {
                loading = loading
                    .child(div().text_color(p.bad).child(error.clone()))
                    .child(
                        p.button("ddl-retry", "refresh", msg::retry())
                            .on_click(cx.listener(|v, _, w, cx| v.load(w, cx))),
                    );
            } else {
                loading = loading.child(glyph("time")).child(msg::loading());
            }
            return body.bg(panel_tint(p.bg, cx)).child(loading);
        }
        if self.options.as_ref().is_some_and(|o| !o.can_create) {
            let reason = match self.design.dialect {
                Dialect::Sqlite => msg::sqlite_read_only(),
                Dialect::Ms => msg::ms_no_create(),
                _ => msg::no_create(),
            };
            body = body.child(self.notice(reason, p.bad, cx));
        }
        if matches!(self.source, Source::Demo(_)) {
            body = body.child(self.notice(msg::sqlite_memory(), p.blue, cx));
        }
        match self.stage {
            Stage::Editing | Stage::Discard => body = body.child(self.editor(cx)),
            Stage::Review | Stage::Applying | Stage::Unconfirmed => {
                let counts = draft::groups(self.design.dialect)
                    .filter(|g| g.count(&self.design) > 0)
                    .map(|g| format!("{}  {}", g.title(), g.count(&self.design)))
                    .collect::<Vec<_>>()
                    .join("     ·     ");
                let mut summary = col()
                    .bg(panel_tint(p.bg, cx))
                    .px_4()
                    .py_3()
                    .flex_none()
                    .gap_1()
                    .child(bold(counts))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(if self.design.dialect.mysql() {
                                msg::mysql_ddl()
                            } else {
                                msg::confirm_expl()
                            }),
                    );
                if self.stage == Stage::Review
                    && (!self.design.grants.is_empty() || !self.design.owner.is_empty())
                {
                    summary = summary.child(div().text_color(p.blue).child(msg::confirm_warning()));
                }
                if self.stage == Stage::Review
                    && (!self.design.checks.is_empty()
                        || !self.design.partition_key.is_empty()
                        || self
                            .design
                            .columns
                            .iter()
                            .any(|c| !c.default.is_empty() || !c.generated.is_empty())
                        || self.design.indexes.iter().any(|i| !i.predicate.is_empty()))
                {
                    summary =
                        summary.child(div().text_color(p.muted).child(msg::expression_warning()));
                }
                body = body.child(motion::reveal("ddl-review-summary", summary, cx));
                if self.stage == Stage::Unconfirmed {
                    body = body.child(self.notice(msg::unconfirmed(), p.bad, cx));
                }
                if let Some(error) = &self.error {
                    body = body.child(
                        div()
                            .id("ddl-error")
                            .max_h(px(110.))
                            .overflow_y_scroll()
                            .child(self.notice(error, p.bad, cx)),
                    );
                }
            }
        }
        body.child(self.sql_panel(cx))
    }
}

impl Render for Designer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let discard = (self.stage == Stage::Discard).then(|| Self::discard_panel(p, cx));
        let body = col()
            .size_full()
            .child(self.header(cx))
            .child(self.content(cx))
            .child(self.footer(cx));
        col()
            .relative()
            .size_full()
            .max_w(px(1340.))
            .max_h(px(950.))
            .border_1()
            .border_color(p.line)
            .rounded(px(8.))
            .overflow_hidden()
            .shadow_lg()
            .text_color(p.text)
            .id("create-table-dialog")
            .track_focus(&self.focus)
            .tab_group()
            .key_context("TableDesigner")
            .on_action(cx.listener(|v, _: &NextProperty, w, cx| v.tab(false, w, cx)))
            .on_action(cx.listener(|v, _: &PreviousProperty, w, cx| v.tab(true, w, cx)))
            .on_key_down(cx.listener(Self::key))
            .child(self.confirmation.stack(body, discard, w, cx))
    }
}
