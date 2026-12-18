use super::*;
use crate::designer::{NextProperty, PreviousProperty};

impl Dialog {
    fn header(&self, cx: &Context<Self>) -> Div {
        let p = self.p;
        let editing = matches!(self.stage, Stage::Editing | Stage::Discard);
        let title = if editing {
            self.request.title(self.source.dialect())
        } else {
            tr::admin_review()
        };
        let mut caption = self.request.caption(&self.source);
        if !editing {
            caption.push_str(" · ");
            caption.push_str(&self.source.endpoint());
        }
        let hint = caption.clone();
        p.strip()
            .h(px(48.))
            .bg(toolbar_tint(p.bar, cx))
            .rounded_tl(DIALOG_INNER)
            .rounded_tr(DIALOG_INNER)
            .child(logo(self.source.driver(), 21.))
            .child(bold(title).text_size(px(15.)).flex_none())
            .child(div().w(px(1.)).h(px(18.)).bg(p.line))
            .child(
                div()
                    .id("admin-target")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.muted)
                    .child(caption)
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
            )
            .when(!self.applying(), |bar| {
                bar.child(
                    p.button("close-admin", "close", "")
                        .tooltip(|w, cx| Tooltip::new(ddl::close()).build(w, cx))
                        .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                )
            })
    }

    fn review_summary(&self, cx: &Context<Self>) -> Div {
        let p = self.p;
        let cell = |text: &str, color: Rgba| {
            div()
                .flex_1()
                .min_w_0()
                .text_color(color)
                .child(if text.is_empty() {
                    "—".to_owned()
                } else {
                    text.to_owned()
                })
        };
        let mut list = col()
            .id("review-comparison")
            .min_h_0()
            .track_scroll(&self.review_scroll)
            .overflow_y_scroll()
            .bg(panel_tint(p.panel, cx))
            .px_4()
            .py_2()
            .gap_1();
        for warning in &self.preview.warnings {
            let color = if self.preview.destructive {
                p.bad
            } else {
                p.muted
            };
            list = list.child(
                row()
                    .flex_none()
                    .py_1()
                    .child(glyph("shield").text_color(color))
                    .child(div().flex_1().text_color(color).child(warning.clone())),
            );
        }
        list = list.child(
            row()
                .flex_none()
                .text_xs()
                .text_color(p.muted)
                .child(div().w(relative(0.23)))
                .child(bold(tr::before_change()).flex_1())
                .child(bold(tr::after_change()).flex_1()),
        );
        for (kind, before, after) in &self.preview.changes {
            list = list.child(
                row()
                    .flex_none()
                    .border_t_1()
                    .border_color(p.line)
                    .py_1()
                    .child(div().w(relative(0.23)).flex_none().child(kind.clone()))
                    .child(cell(before, if after.is_empty() { p.bad } else { p.muted }))
                    .child(cell(after, if before.is_empty() { p.good } else { p.text })),
            );
        }
        col()
            .relative()
            .max_h(relative(0.48))
            .child(list)
            .vertical_scrollbar(&self.review_scroll)
    }

    fn sql_panel(&self, cx: &Context<Self>) -> Div {
        let p = self.p;
        let editing = matches!(self.stage, Stage::Editing | Stage::Discard);
        let head = p
            .strip()
            .h(px(34.))
            .px_2()
            .border_t_1()
            .border_color(p.line)
            .bg(toolbar_tint(p.bar, cx))
            .when(editing, |b| {
                b.child(
                    p.button(
                        "admin-toggle",
                        if self.expanded { "down" } else { "right" },
                        ddl::preview(),
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.expanded = !v.expanded;
                        cx.notify();
                    })),
                )
            })
            .when(!editing, |b| {
                b.child(glyph("code")).child(bold(ddl::preview()))
            })
            .child(div().flex_1())
            .when(!self.preview.sql.is_empty(), |bar| {
                bar.child(
                    p.button(
                        "admin-copy",
                        if self.copied { "check" } else { "copy" },
                        if self.copied {
                            ddl::copied()
                        } else {
                            ddl::copy()
                        },
                    )
                    .text_xs()
                    .on_click(cx.listener(|v, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(v.preview.sql.clone()));
                        v.copied = true;
                        cx.notify();
                    })),
                )
            });
        col()
            .min_h_0()
            .child(head)
            .when(editing, |d| {
                d.flex_none()
                    .when(self.expanded, |d| d.h(relative(0.30)).min_h(px(100.)))
            })
            .when(!editing, |d| d.flex_1())
            .when(self.expanded || !editing, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .bg(editor_tint(p.bg, cx))
                        .when(self.preview.sql.is_empty(), |d| {
                            d.child(div().px_4().py_3().text_color(p.muted).child(
                                if self.preview.blocked.is_some() {
                                    ddl::preview_error()
                                } else {
                                    tr::no_change()
                                },
                            ))
                        })
                        .when(!self.preview.sql.is_empty(), |d| {
                            d.child(
                                Input::new(&self.sql)
                                    .h_full()
                                    .w_full()
                                    .disabled(true)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false),
                            )
                        }),
                )
            })
    }

    fn content(&self, cx: &Context<Self>) -> Div {
        let p = self.p;
        let Some(editor) = &self.editor else {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .p_5()
                .bg(panel_tint(p.bg, cx))
                .when_some(self.error.clone(), |d, e| {
                    d.child(div().text_color(p.bad).child(e)).child(
                        p.button("reload-admin", "refresh", ddl::retry())
                            .on_click(cx.listener(|v, _, w, cx| v.load(w, cx))),
                    )
                })
                .when(self.error.is_none(), |d| {
                    d.child(glyph("time")).child(tr::admin_loading())
                });
        };
        let mut body = col().flex_1().overflow_hidden();
        if matches!(self.stage, Stage::Editing | Stage::Discard) {
            body = body.child(match editor {
                Editor::Table(t) => t.render(self, cx),
                Editor::Access(a) => a.render(self, cx),
            });
        } else {
            body = body.child(self.review_summary(cx));
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .id("admin-error")
                    .overflow_y_scroll()
                    .max_h(px(106.))
                    .bg(panel_tint(p.bg, cx))
                    .text_color(p.bad)
                    .px_4()
                    .py_2()
                    .child(error.clone()),
            );
        }
        body.child(self.sql_panel(cx))
    }

    fn footer(&self, cx: &Context<Self>) -> Div {
        let p = self.p;
        let mut bar = row()
            .flex_none()
            .min_h(px(54.))
            .gap_2()
            .px_4()
            .py_2()
            .bg(toolbar_tint(p.bar, cx))
            .border_t_1()
            .border_color(p.line)
            .rounded_bl(DIALOG_INNER)
            .rounded_br(DIALOG_INNER);
        let mut info = div().flex_1().min_w_0();
        match self.stage {
            Stage::Editing | Stage::Discard => {
                if let Some(issue) = &self.preview.blocked {
                    let hint = issue.clone();
                    info = info.child(
                        div()
                            .id("admin-status")
                            .text_color(p.bad)
                            .line_clamp(2)
                            .child(issue.clone())
                            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
                    );
                } else if self.can_review() && self.error.is_none() {
                    info = info.child(
                        row()
                            .gap_1()
                            .text_color(p.good)
                            .child(glyph("check").text_color(p.good))
                            .child(ddl::ready()),
                    );
                }
                let review_label = if self.error.is_some() && self.editor.is_some() {
                    tr::retry()
                } else {
                    ddl::review()
                };
                bar = bar
                    .child(info)
                    .child(
                        p.button("admin-cancel", "", ddl::cancel())
                            .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                    )
                    .child(
                        p.primary_button("admin-review", review_label)
                            .when(!self.can_review(), |b| b.opacity(0.45).cursor_default())
                            .when(self.can_review(), |b| {
                                b.on_click(cx.listener(|v, _, w, cx| v.review(w, cx)))
                            }),
                    );
            }
            Stage::Checking => {
                bar = bar
                    .child(glyph("time"))
                    .child(info.child(tr::admin_checking()))
                    .child(
                        p.button("admin-cancel-check", "", ddl::cancel())
                            .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                    )
            }
            Stage::Review => {
                if self.preview.destructive {
                    info = info.child(
                        Checkbox::new("ack-risk")
                            .label(tr::admin_approved())
                            .checked(self.acknowledged)
                            .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                if v.stage == Stage::Review {
                                    v.acknowledged = *checked;
                                    cx.notify();
                                }
                            })),
                    );
                }
                bar = bar
                    .child(info)
                    .child(
                        p.button("admin-back", "left", ddl::back())
                            .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                    )
                    .child(
                        p.primary_button("admin-apply", tr::admin_apply())
                            .when(!self.can_apply(), |b| b.opacity(0.45).cursor_default())
                            .when(self.can_apply(), |b| {
                                b.on_click(cx.listener(|v, e: &ClickEvent, w, cx| {
                                    if e.click_count() == 1 {
                                        v.apply(w, cx)
                                    }
                                }))
                            }),
                    );
            }
            Stage::Applying => {
                bar = bar
                    .child(glyph("time"))
                    .child(info.child(tr::admin_applying()))
            }
            Stage::Unconfirmed => {
                bar = bar
                    .child(info.text_color(p.bad).child(tr::admin_uncertain()))
                    .child(
                        p.button("admin-close", "", ddl::close())
                            .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                    )
            }
        }
        bar
    }

    pub(super) fn discard_panel(p: Palette, cx: &Context<Self>) -> Div {
        motion::dialog(
            dialog_frame(p)
                .w(px(480.))
                .max_w_full()
                .bg(panel_tint(p.panel, cx))
                .p_5()
                .gap_3()
                .child(bold(tr::admin_discard()).text_size(px(16.)))
                .child(div().text_color(p.muted).child(tr::admin_unsaved()))
                .child(
                    row()
                        .mt_2()
                        .justify_end()
                        .child(
                            p.button("admin-keep", "", ddl::keep())
                                .on_click(cx.listener(|v, _, w, cx| v.dismiss(w, cx))),
                        )
                        .child(
                            p.button("admin-discard", "trash", ddl::discard())
                                .text_color(p.bad)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed::Cancelled))),
                        ),
                ),
        )
    }

    fn tab(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            if back {
                w.focus_prev()
            } else {
                w.focus_next()
            }
            if !self.focus.contains_focused(w, cx) || self.sql.focus_handle(cx).is_focused(w) {
                if let Some(first) = self.fields.first() {
                    w.focus(&first.focus_handle(cx));
                } else {
                    w.focus(&self.focus);
                }
            }
        }
        cx.stop_propagation();
        w.prevent_default();
    }
}

impl Render for Dialog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let discard = (self.stage == Stage::Discard).then(|| Self::discard_panel(p, cx));
        let body = col()
            .size_full()
            .child(self.header(cx))
            .child(self.content(cx))
            .child(self.footer(cx));
        let (width, height) = match self.request {
            Request::Table(..) => (1180., 820.),
            Request::Schema => (790., 650.),
            _ => (1010., 730.),
        };
        dialog_frame(p)
            .size_full()
            .max_w(px(width))
            .max_h(px(height))
            .text_color(p.text)
            .id("admin-dialog")
            .track_focus(&self.focus)
            .tab_group()
            .key_context("TableDesigner")
            .on_action(cx.listener(|v, _: &NextProperty, w, cx| v.tab(false, w, cx)))
            .on_action(cx.listener(|v, _: &PreviousProperty, w, cx| v.tab(true, w, cx)))
            .on_key_down(cx.listener(Self::key))
            .child(self.confirmation.stack(body, discard, w, cx))
    }
}
