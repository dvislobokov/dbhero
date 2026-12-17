use super::*;

impl Workspace {
    fn value_mode(&mut self, i: usize, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.doc_mut().output.edits;
        let (Some(Modal::Form(form)), Some(b)) = (&mut state.modal, &state.buffer) else {
            return;
        };
        let entry = &mut form.fields[i];
        let Some(input) = entry.input.as_mut() else {
            return;
        };
        let original = form
            .row
            .and_then(|row| b.original.rows.get(row))
            .map(|r| &r[i]);
        entry.mode = if mode == Mode::Original && original.is_some_and(|c| c.kind == db::Kind::Null)
        {
            Mode::Null
        } else if mode == entry.mode && mode != Mode::Original {
            Mode::Value
        } else {
            mode
        };
        if mode == Mode::Original {
            let value = original
                .filter(|c| c.kind != db::Kind::Null)
                .map_or("", |c| c.text.as_str());
            // Replace the input entity when resetting. Old change events must
            // not turn a reset into an explicit empty string.
            *input = make_input(value, "", i, w, cx);
        }
        if entry.mode != Mode::Null {
            input.update(cx, |v, cx| v.focus(w, cx));
        }
        form.error = None;
        cx.notify();
    }

    fn edit_form(&self, form: &Form, b: &Buffer, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let insert = form.row.is_none_or(|i| b.is_insert(i));
        let mut list = col()
            .id("edit-fields")
            .overflow_y_scroll()
            .track_scroll(&form.scroll)
            .bg(p.bg)
            .min_h_0()
            .px_3()
            .py_1()
            .gap_1();
        for (i, e) in form.fields.iter().enumerate() {
            let f = &b.target.fields[i];
            let key = b.target.keys.contains(&i);
            let name = col()
                .w(px(150.))
                .flex_shrink()
                .min_w(px(75.))
                .child(
                    row()
                        .gap_1()
                        .when(key, |r| r.child(glyph("key").text_color(p.blue)))
                        .child(div().truncate().child(f.name.clone())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .truncate()
                        .child(f.ty.clone()),
                );
            let mut line = row().flex_none().min_h(px(45.)).gap_1().child(name);
            if let Some(input) = &e.input {
                let muted = e.mode == Mode::Null;
                line = line.child(
                    div().flex().flex_1().min_w(px(95.)).child(
                        Input::new(input)
                            .small()
                            .flex_1()
                            .min_w_0()
                            .when(muted, |v| v.opacity(0.55)),
                    ),
                );
                if f.nullable {
                    line = line.child(
                        p.button(("set-null", i), "", "NULL")
                            .text_xs()
                            .when(muted, |d| d.bg(p.selected).text_color(p.blue))
                            .on_click(
                                cx.listener(move |v, _, w, cx| v.value_mode(i, Mode::Null, w, cx)),
                            ),
                    );
                } else {
                    line = line.child(div().w(px(46.)).flex_none());
                }
                line = line.child(
                    p.button(("empty", i), "", "\"\"")
                        .text_xs()
                        .when(
                            e.mode == Mode::Value && input.read(cx).value().is_empty(),
                            |d| d.bg(p.selected).text_color(p.blue),
                        )
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.value_mode(i, Mode::Value, w, cx);
                            if let Some(Modal::Form(form)) = &mut v.doc_mut().output.edits.modal
                                && let Some(input) = &form.fields[i].input
                            {
                                input.update(cx, |v, cx| v.set_value("", w, cx));
                            }
                        })),
                );
                line = line.child(
                    p.button(("restore-value", i), "undo", "")
                        .px_1()
                        .tooltip(move |w, cx| {
                            Tooltip::new(if insert {
                                tr::edit_default()
                            } else {
                                tr::edit_original()
                            })
                            .build(w, cx)
                        })
                        .on_click(
                            cx.listener(move |v, _, w, cx| v.value_mode(i, Mode::Original, w, cx)),
                        ),
                );
            } else {
                let label = form
                    .row
                    .and_then(|i| b.original.rows.get(i))
                    .map(|r| {
                        Preferences::current(cx)
                            .grid
                            .display(&r[i], b.original.temporal(i))
                    })
                    .unwrap_or_else(|| tr::edit_automatic().into());
                line = line
                    .child(div().flex_1().truncate().text_color(p.muted).child(label))
                    .child(glyph("shield"))
                    .child(div().text_xs().text_color(p.muted).child(tr::read_only()));
            }
            list = list.child(line.border_b_1().border_color(p.line));
        }
        list
    }
    pub fn edit_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let out = &self.doc().output;
        let b = out.edits.buffer.as_ref()?;
        let modal = out.edits.modal.as_ref()?;
        let p = self.palette();
        let (title, action) = match modal {
            Modal::Form(form) => {
                let title = if let Some(row) = form.row.filter(|&row| !b.is_insert(row)) {
                    tr::edit_row_title(b.original.request.offset + row + 1)
                } else {
                    tr::edit_add_title().to_owned()
                };
                (title, tr::edit_stage())
            }
            Modal::Review { .. } => (tr::edit_confirm().to_owned(), tr::edit_apply()),
            Modal::Discard => (tr::edit_discard_question().to_owned(), tr::edit_reset()),
        };
        let name = format!("{}.{}", b.target.schema, b.target.name);
        let mut box_ui = col()
            .w(px(704.))
            .max_w_full()
            .max_h_full()
            .rounded_lg()
            .bg(p.panel)
            .border_1()
            .border_color(p.line)
            .overflow_hidden()
            .child(
                row()
                    .p_3()
                    .flex_none()
                    .child(bold(title))
                    .child(div().flex_1())
                    .child(div().truncate().text_color(p.muted).child(name)),
            );
        match modal {
            Modal::Form(form) => {
                box_ui = box_ui
                    .child(self.edit_form(form, b, cx))
                    .when_some(form.error.clone(), |d, error| {
                        d.child(div().text_color(p.bad).px_3().py_2().child(error))
                    });
            }
            Modal::Review { text, .. } => {
                let count = |a| b.changes.iter().filter(|c| c.action == a).count();
                let summary = tr::edit_summary(
                    count(Action::Insert),
                    count(Action::Update),
                    count(Action::Delete),
                );
                let endpoint = format!(
                    "{}   ·   {}   ·   {}",
                    b.target.dialect.label(),
                    self.source.endpoint(),
                    self.source.label()
                );
                let sql = text.clone();
                box_ui = box_ui
                    .child(div().px_3().pb_2().text_color(p.blue).child(endpoint))
                    .child(
                        row()
                            .flex_none()
                            .px_3()
                            .pb_2()
                            .child(bold(summary))
                            .child(div().flex_1())
                            .child(p.button("copy-changes", "copy", "SQL").on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        sql.to_string(),
                                    ))
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("review-sql")
                            .overflow_scroll()
                            .min_h_0()
                            .max_h(px(340.))
                            .px_3()
                            .py_2()
                            .bg(p.bg)
                            .font_family(code_font())
                            .child(text.clone()),
                    )
                    .child(
                        div()
                            .px_3()
                            .pt_2()
                            .text_xs()
                            .text_color(p.muted)
                            .child(tr::edit_review_note()),
                    )
                    .child(
                        div()
                            .px_3()
                            .pt_2()
                            .text_color(if count(Action::Delete) > 0 {
                                p.bad
                            } else {
                                p.text
                            })
                            .child(tr::edit_warning()),
                    );
            }
            Modal::Discard => {}
        }
        let foot = row()
            .p_3()
            .gap_2()
            .flex_none()
            .when(matches!(modal, Modal::Form(_)), |r| {
                r.child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(tr::edit_local()),
                )
            })
            .justify_end()
            .child(
                p.button("edit-back", "", tr::cancel())
                    .on_click(cx.listener(|s, _, w, cx| s.dismiss_edit(w, cx))),
            )
            .child(
                p.primary_button("edit-confirm", action)
                    .when(matches!(modal, Modal::Discard), |d| d.bg(rgb(0xb33838)))
                    .on_click(
                        cx.listener(|s, _, w, cx| match &s.doc().output.edits.modal {
                            Some(Modal::Form(_)) => s.stage_row(w, cx),
                            Some(Modal::Review { .. }) => s.commit_edits(w, cx),
                            Some(Modal::Discard) => s.discard(w, cx),
                            None => (),
                        }),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .p_4()
                .occlude()
                .bg(rgba(0x00000077))
                .flex()
                .items_center()
                .justify_center()
                .child(box_ui.child(foot)),
        )
    }
}
