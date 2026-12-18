use super::*;

impl TableEditor {
    fn object_row(&self, n: usize, p: Palette, cx: &Context<Dialog>) -> AnyElement {
        let d = &self.draft;
        let count = d.columns.len();
        if n == 1 || n == count + 2 {
            let (title, size) = if n == 1 {
                (ddl::columns(), count)
            } else {
                (ddl::indexes(), d.indexes.len())
            };
            return row()
                .w_full()
                .h(px(30.))
                .px_2()
                .text_color(p.muted)
                .child(glyph("folder").text_color(p.blue))
                .child(title)
                .child(size.to_string())
                .into_any_element();
        }
        let (part, icon, label, detail, changed) = if n == 0 {
            (
                Part::Table,
                "grid",
                d.name.as_str(),
                "",
                d.name != d.original.id.name,
            )
        } else if n < count + 2 {
            let i = n - 2;
            let col = &d.columns[i];
            (
                Part::Column(i),
                if col.primary { "key" } else { "columns" },
                col.name.as_str(),
                col.data_type.as_str(),
                col.original.is_none_or(|j| d.original.columns[j] != *col),
            )
        } else {
            let i = n - count - 3;
            let idx = &d.indexes[i];
            (
                Part::Index(i),
                "index",
                idx.name.as_str(),
                if idx.unique { "UNIQUE" } else { "" },
                idx.original.is_none(),
            )
        };
        let title = if label.is_empty() {
            ddl::draft()
        } else {
            label
        }
        .to_owned();
        let hint = format!("{title}  {detail}");
        row()
            .id(("structure-object", n))
            .w_full()
            .h(px(30.))
            .pr_2()
            .pl(px(if n > 0 { 26. } else { 8. }))
            .gap_2()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.hover))
            .when(self.selected == part, |s| {
                s.bg(p.selected).text_color(p.blue)
            })
            .child(glyph(icon).text_color(if changed || self.selected == part {
                p.blue
            } else {
                p.muted
            }))
            .child(div().min_w_0().flex_1().truncate().child(title))
            .child(
                div()
                    .max_w(relative(0.42))
                    .truncate()
                    .text_xs()
                    .text_color(p.muted)
                    .child(detail.to_owned()),
            )
            .when(changed, |r| {
                r.child(div().size(px(6.)).rounded_full().bg(p.blue))
            })
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .on_click(
                cx.listener(move |v, _, w, cx| v.edit_table(false, w, cx, |t| t.selected = part)),
            )
            .into_any_element()
    }

    fn sidebar(&self, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let d = &self.draft;
        let count = 3 + d.columns.len() + d.indexes.len();
        let list = uniform_list(
            "alter-objects",
            count,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                let Some(Editor::Table(t)) = &v.editor else {
                    return Vec::new();
                };
                range.map(|i| t.object_row(i, p, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(v.list.clone())
        .size_full();
        let toolbar =
            row()
                .h(px(42.))
                .flex_none()
                .px_2()
                .gap_1()
                .border_b_1()
                .border_color(p.line)
                .when(d.original.can_alter, |bar| {
                    bar.child(
                        p.button("alter-add-column", "plus", ddl::column())
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.edit_table(true, w, cx, Self::add_column)
                            })),
                    )
                })
                .when(d.original.can_index, |bar| {
                    bar.child(p.button("alter-add-index", "plus", ddl::index()).on_click(
                        cx.listener(|v, _, w, cx| v.edit_table(true, w, cx, Self::add_index)),
                    ))
                })
                .child(div().flex_1())
                .when(!self.undo.is_empty(), |bar| {
                    bar.child(
                        p.button("undo-drop", "undo", "")
                            .tooltip(|w, cx| Tooltip::new(tr::undo_drop()).build(w, cx))
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.edit_table(false, w, cx, Self::undo_remove)
                            })),
                    )
                });
        col()
            .w(relative(0.33))
            .min_w(px(246.))
            .max_w(px(370.))
            .h_full()
            .bg(panel_tint(p.panel, cx))
            .border_r_1()
            .border_color(p.line)
            .when(d.original.can_alter || d.original.can_index, |d| {
                d.child(toolbar)
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .p_2()
                    .child(list)
                    .vertical_scrollbar(&v.list),
            )
    }

    fn column(&self, i: usize, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let c = &self.draft.columns[i];
        let f = &v.fields;
        let mut form = properties(&v.scroll)
            .child(line(ddl::name()).child(f.input(Field::Name)))
            .child(line(ddl::type_name()).child(f.input(Field::DataType)).when(
                f.has(Field::TypePicker),
                |r| {
                    r.child(
                        row()
                            .w(px(140.))
                            .child(f.select(Field::TypePicker, ddl::catalog())),
                    )
                },
            ))
            .child(line(ddl::default_value()).child(f.input(Field::DefaultValue)))
            .child(
                line("").child(
                    Checkbox::new("alter-nullability")
                        .label(ddl::not_null())
                        .disabled(c.original.is_some() && !c.can_modify)
                        .checked(c.not_null)
                        .on_click(cx.listener(move |v, on: &bool, w, cx| {
                            if !v.editing() {
                                return;
                            }
                            if let Some(Editor::Table(t)) = &mut v.editor
                                && t.selected == Part::Column(i)
                                && let Some(c) = t.draft.columns.get_mut(i)
                                && (c.original.is_none() || c.can_modify)
                            {
                                c.not_null = *on;
                                v.update_preview(w, cx);
                            }
                        })),
                ),
            );
        if c.primary {
            form = form.child(note(p, ddl::pk_column()))
        }
        if c.original.is_none() || c.can_default {
            form = form.child(note(p, tr::default_examples()))
        }
        if let Some(original) = c.original {
            form = form.child(heading(p, tr::original_definition())).child(
                div()
                    .font_family(code_font())
                    .child(column_label(&self.draft.original.columns[original])),
            );
            if !c.can_modify || !c.can_default || !c.can_drop || !c.can_rename {
                form = form.child(note(p, tr::alter_locked()))
            }
        }
        let mut indexes = self.indexes_for(i).peekable();
        if indexes.peek().is_some() {
            form = form.child(heading(p, ddl::indexes()));
            for (n, index) in indexes {
                let name = if index.name.is_empty() {
                    ddl::draft().to_owned()
                } else {
                    index.name.clone()
                };
                let hint = index_label(index);
                form = form.child(
                    row()
                        .id(("column-index", n))
                        .h(px(30.))
                        .flex_none()
                        .rounded(px(4.))
                        .px_2()
                        .cursor_pointer()
                        .text_color(p.blue)
                        .hover(move |r| r.bg(p.hover))
                        .child(glyph("index").text_color(p.blue))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .when(index.unique, |r| r.child(note(p, "UNIQUE")))
                        .child(glyph("right").text_color(p.muted))
                        .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.edit_table(false, w, cx, |t| t.selected = Part::Index(n));
                        })),
                );
            }
        }
        col().flex_1().child(form)
    }

    fn index(&self, i: usize, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let idx = &self.draft.indexes[i];
        let new = idx.original.is_none();
        let mut form = properties(&v.scroll)
            .child(line(ddl::name()).child(v.fields.input(Field::Name)))
            .child(
                line("").child(
                    Checkbox::new("alter-unique")
                        .label(ddl::unique())
                        .checked(idx.unique)
                        .disabled(!new)
                        .on_click(cx.listener(move |v, on: &bool, w, cx| {
                            if !v.editing() {
                                return;
                            }
                            if let Some(Editor::Table(t)) = &mut v.editor
                                && t.selected == Part::Index(i)
                                && let Some(idx) = t.draft.indexes.get_mut(i)
                                && idx.original.is_none()
                            {
                                idx.unique = *on;
                                v.update_preview(w, cx);
                            }
                        })),
                ),
            )
            .child(heading(p, ddl::columns()));
        for (position, name) in idx.columns.iter().enumerate() {
            form = form.child(
                row()
                    .h(px(30.))
                    .child(
                        div()
                            .w(px(25.))
                            .text_color(p.muted)
                            .child((position + 1).to_string()),
                    )
                    .child(div().flex_1().truncate().child(name.clone()))
                    .when(new, |r| {
                        r.child(p.button(("unpick-column", position), "close", "").on_click(
                            cx.listener(move |v, _, w, cx| {
                                v.edit_table(false, w, cx, |t| {
                                    if t.selected == Part::Index(i)
                                        && position < t.index_fields[i].len()
                                    {
                                        t.index_fields[i].remove(position);
                                        t.sync_indexes();
                                    }
                                })
                            }),
                        ))
                    }),
            );
        }
        if v.fields.has(Field::IndexColumn) {
            form =
                form.child(row().child(v.fields.select(Field::IndexColumn, ddl::add_selected())));
        }
        if !new {
            form = form.child(note(
                p,
                if idx.can_drop {
                    tr::replace_index()
                } else {
                    tr::alter_locked()
                },
            ))
        }
        col().flex_1().child(form)
    }

    pub(in crate::admin) fn render(&self, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let d = &self.draft;
        let (label, form) = match self.selected {
            Part::Table => {
                let mut form = properties(&v.scroll)
                    .child(line(ddl::name()).child(v.fields.input(Field::Name)))
                    .child(
                        line(tr::original_definition())
                            .child(div().min_w_0().truncate().child(d.original.id.name.clone())),
                    )
                    .child(heading(p, tr::structure_summary()))
                    .child(line(ddl::columns()).child(d.columns.len().to_string()))
                    .child(line(ddl::indexes()).child(d.indexes.len().to_string()));
                form = form.child(note(
                    p,
                    if d.original.can_alter || d.original.can_index {
                        tr::alter_hint()
                    } else {
                        tr::alter_readonly()
                    },
                ));
                if d.original.dialect == Dialect::Sqlite {
                    form = form.child(note(p, tr::sqlite_alter()))
                }
                (ddl::table(), col().flex_1().child(form))
            }
            Part::Column(i) => (ddl::column(), self.column(i, v, cx)),
            Part::Index(i) => (ddl::index(), self.index(i, v, cx)),
        };
        let toolbar = row()
            .flex_none()
            .h(px(42.))
            .border_b_1()
            .border_color(p.line)
            .px_4()
            .child(bold(label))
            .child(div().flex_1())
            .when(self.can_drop(), |bar| {
                bar.child(
                    p.button("alter-remove", "trash", ddl::remove())
                        .text_color(p.bad)
                        .on_click(
                            cx.listener(|v, _, w, cx| v.edit_table(false, w, cx, Self::remove)),
                        ),
                )
            });
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.sidebar(v, cx))
            .child(
                col()
                    .relative()
                    .flex_1()
                    .bg(panel_tint(p.bg, cx))
                    .child(toolbar)
                    .child(form.vertical_scrollbar(&v.scroll)),
            )
    }
}
