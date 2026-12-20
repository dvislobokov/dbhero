use super::*;

#[derive(Clone, Copy)]
pub enum Panel<'a> {
    Form(&'a Form),
    Review(&'a Preview),
    Discard,
}

pub trait DialogHost: GridHost {
    fn value_mode(&mut self, i: usize, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.doc_mut().output_mut().edits;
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

    fn edit_form(form: &Form, p: Palette, cx: &Context<Self>) -> impl IntoElement + use<Self> {
        let insert = form.row.is_none_or(|i| i >= form.original.rows.len());
        let mut list = col()
            .id("edit-fields")
            .overflow_y_scroll()
            .track_scroll(&form.scroll)
            .bg(panel_tint(p.bg, cx))
            .min_h_0()
            .px_3()
            .py_1()
            .gap_1();
        for (i, e) in form.fields.iter().enumerate() {
            let f = &form.target.fields[i];
            let key = form.target.keys.contains(&i);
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
            if let Some(choice) = &e.choice {
                line = line
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .child(choices::control(choice)),
                    )
                    .child(
                        p.button(("restore-enum", i), "undo", "")
                            .px_1()
                            .tooltip(move |w, cx| {
                                Tooltip::new(if insert {
                                    tr::edit_default()
                                } else {
                                    tr::edit_original()
                                })
                                .build(w, cx)
                            })
                            .on_click(cx.listener(move |s, _, w, cx| s.reset_choice(i, w, cx))),
                    );
            } else if let Some(input) = &e.input {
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
                line = line.child(
                    p.button(("set-null", i), "", "NULL")
                        .text_xs()
                        .when(muted, |d| d.bg(p.selected).text_color(p.blue))
                        .on_click(
                            cx.listener(move |v, _, w, cx| v.value_mode(i, Mode::Null, w, cx)),
                        ),
                );
                if f.can_open_json() {
                    line = line.child(
                        p.button(("expand-json", i), "code", "JSON")
                            .text_color(p.blue)
                            .debug_selector(|| format!("expand-json-{i}"))
                            .on_click(cx.listener(move |s, _, w, cx| s.form_json(i, w, cx))),
                    );
                }
                if f.editor.json_root().is_none() {
                    line = line.child(
                        p.button(("empty", i), "", "\"\"")
                            .text_xs()
                            .when(
                                e.mode == Mode::Value && input.read(cx).value().is_empty(),
                                |d| d.bg(p.selected).text_color(p.blue),
                            )
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.value_mode(i, Mode::Value, w, cx);
                                if let Some(Modal::Form(form)) =
                                    &mut v.doc_mut().output_mut().edits.modal
                                    && let Some(input) = &form.fields[i].input
                                {
                                    input.update(cx, |v, cx| v.set_value("", w, cx));
                                }
                            })),
                    );
                }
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
            }
            list = list.child(line.border_b_1().border_color(p.line));
        }
        list
    }
    fn edit_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let out = &self.doc().output();
        if let Some(editor) = &out.edits.json {
            return Some(motion::dialog(editor.clone()));
        }
        let b = out.edits.buffer.as_ref()?;
        let panel = match out.edits.modal.as_ref()? {
            Modal::Form(form) => Panel::Form(form),
            Modal::Review { preview, .. } => Panel::Review(preview),
            Modal::Discard => Panel::Discard,
        };
        let name = format!("{}.{}", b.target.schema, b.target.name);
        Some(Self::edit_panel(panel, name, self.palette(), cx))
    }

    // Take the action once. The closing layer never owns an executable plan.
    fn close_edit_panel(&mut self, cx: &App) -> Option<Box<Plan>> {
        let p = self.palette();
        let edits = &mut self.doc_mut().output_mut().edits;
        let modal = edits.modal.take()?;
        let b = edits.buffer.as_ref()?;
        let name = format!("{}.{}", b.target.schema, b.target.name);
        match modal {
            Modal::Form(form) => self.dialogs().close(cx, move |cx| {
                Self::edit_panel(Panel::Form(&form), name.clone(), p, cx)
            }),
            Modal::Review { plan, preview } => {
                self.dialogs().close(cx, move |cx| {
                    Self::edit_panel(Panel::Review(&preview), name.clone(), p, cx)
                });
                return Some(plan);
            }
            Modal::Discard => self.dialogs().close(cx, move |cx| {
                Self::edit_panel(Panel::Discard, name.clone(), p, cx)
            }),
        }
        None
    }

    fn edit_panel(modal: Panel<'_>, name: String, p: Palette, cx: &Context<Self>) -> Div {
        let (title, action) = match modal {
            Panel::Form(form) => {
                let title =
                    if let Some(row) = form.row.filter(|&row| row < form.original.rows.len()) {
                        tr::edit_row_title(form.original.request.offset + row + 1)
                    } else {
                        tr::edit_add_title().to_owned()
                    };
                (title, tr::edit_stage())
            }
            Panel::Review(_) => (tr::edit_confirm().to_owned(), tr::edit_apply()),
            Panel::Discard => (tr::edit_discard_question().to_owned(), tr::edit_reset()),
        };
        let mut box_ui = dialog_frame(p).w(px(704.)).max_w_full().max_h_full().child(
            row()
                .p_3()
                .rounded_tl(DIALOG_INNER)
                .rounded_tr(DIALOG_INNER)
                .bg(toolbar_tint(p.panel, cx))
                .flex_none()
                .child(bold(title))
                .child(div().flex_1())
                .child(div().truncate().text_color(p.muted).child(name)),
        );
        match modal {
            Panel::Form(form) => {
                box_ui = box_ui.child(Self::edit_form(form, p, cx)).when_some(
                    form.error.clone(),
                    |d, error| {
                        d.child(
                            div()
                                .bg(panel_tint(p.panel, cx))
                                .text_color(p.bad)
                                .px_3()
                                .py_2()
                                .child(error),
                        )
                    },
                );
            }
            Panel::Review(preview) => {
                let [inserts, updates, deletes] = preview.counts;
                let summary = tr::edit_summary(inserts, updates, deletes);
                let text = &preview.text;
                let sql = text.clone();
                box_ui = box_ui
                    .child(
                        div()
                            .bg(panel_tint(p.panel, cx))
                            .px_3()
                            .pb_2()
                            .text_color(p.blue)
                            .child(preview.endpoint.clone()),
                    )
                    .child(
                        row()
                            .bg(panel_tint(p.panel, cx))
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
                            .bg(editor_tint(p.bg, cx))
                            .font_family(code_font())
                            .child(text.clone()),
                    )
                    .child(
                        div()
                            .bg(panel_tint(p.panel, cx))
                            .px_3()
                            .pt_2()
                            .text_xs()
                            .text_color(p.muted)
                            .child(tr::edit_review_note()),
                    )
                    .when(preview.match_all, |d| {
                        d.child(
                            div()
                                .px_3()
                                .pt_2()
                                .text_color(p.blue)
                                .child(tr::edit_match_all()),
                        )
                    })
                    .child(
                        div()
                            .bg(panel_tint(p.panel, cx))
                            .px_3()
                            .pt_2()
                            .text_color(if deletes > 0 { p.bad } else { p.text })
                            .child(tr::edit_warning()),
                    );
            }
            Panel::Discard => {}
        }
        let foot = row()
            .rounded_bl(DIALOG_INNER)
            .rounded_br(DIALOG_INNER)
            .bg(toolbar_tint(p.panel, cx))
            .p_3()
            .gap_2()
            .flex_none()
            .when(matches!(modal, Panel::Form(_)), |r| {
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
                    .debug_selector(|| "edit-confirm".to_owned())
                    .when(matches!(modal, Panel::Discard), |d| d.bg(rgb(0xb33838)))
                    .on_click(
                        cx.listener(|s, _, w, cx| match &s.doc().output().edits.modal {
                            Some(Modal::Form(_)) => s.stage_row(w, cx),
                            Some(Modal::Review { .. }) => s.commit_edits(w, cx),
                            Some(Modal::Discard) => s.discard(w, cx),
                            None => (),
                        }),
                    ),
            );
        motion::dialog(box_ui.child(foot))
            .when(matches!(modal, Panel::Form(_)), |d| {
                d.capture_action(cx.listener(|s, e: &gpui_component::input::Enter, w, cx| {
                    if e.secondary
                        && let Some(Modal::Form(form)) = &s.doc().output().edits.modal
                        && !form
                            .fields
                            .iter()
                            .any(|f| f.choice.as_ref().is_some_and(|v| v.read(cx).is_open()))
                    {
                        cx.stop_propagation();
                        w.prevent_default();
                        s.stage_row(w, cx);
                    }
                }))
            })
            .p_4()
    }
}
impl<V: GridHost> DialogHost for V {}
