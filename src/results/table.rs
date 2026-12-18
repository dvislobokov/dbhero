use super::*;
use gpui_component::IconName;

type MenuAction = Box<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
use gpui_component::input::InputEvent;

// Only offer update/delete templates for scalar ids and ObjectIds. Embedded
// documents may depend on BSON field order, which a JSON round trip can lose.
fn mongo_id(cell: &db::Cell) -> Option<String> {
    if cell.kind != db::Kind::Document || cell.len() > 512 * 1024 {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_str(cell).ok()?;
    let id = doc.get("_id")?;
    if id.is_string()
        || id.is_boolean()
        || id.is_i64()
        || id.as_object().is_some_and(|o| {
            o.len() == 1
                && o.get("$oid")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Some(id.to_string());
    }
    None
}

pub(super) struct Filter {
    column: String,
    op: Operator,
    value: Entity<InputState>,
}

impl Workspace {
    pub fn browse_table(
        &mut self,
        index: usize,
        browse: Browse,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc().busy() {
            return;
        }
        if self.doc().output.pending_edits() {
            self.doc_mut().output.error = Some(editor::Problem::message(tr::edit_pending()));
            cx.notify();
            return;
        }
        self.doc_mut().output.pending = Some(browse);
        self.doc_mut().output.started = true;
        if !self.tables[index].loaded && !self.catalog.errors.contains_key(&index) {
            self.load_table(index, cx);
        }
        self.resume_tables(w, cx);
    }

    // Reuse the catalog request already started when opening a table. PK and FK
    // metadata arrive together. A failed introspection should still allow reading.
    pub fn resume_tables(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.catalog.refreshing() {
            return;
        }
        for tab in 0..self.docs.len() {
            let doc = &mut self.docs[tab];
            if doc.busy() || doc.output.pending.is_none() {
                continue;
            }
            let Some(index) = doc.table_index() else {
                continue;
            };
            let t = &self.tables[index];
            if !t.loaded && !self.catalog.errors.contains_key(&index) {
                self.load_table(index, cx);
                continue;
            }
            let mut spec = doc.output.pending.take().unwrap();
            spec.primary_desc = Preferences::current(cx).grid.primary_desc;
            let limit = if doc.output.grid.request.expected.is_some() {
                doc.output.grid.request.limit
            } else {
                Preferences::current(cx).page_size
            };
            match spec.request(&self.source, t, limit) {
                Ok(request) => {
                    self.execute(tab, vec![editor::Statement::plain(request)], false, w, cx)
                }
                Err(err) => {
                    doc.output.error = Some(editor::Problem::message(err.to_string()));
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn set_order(
        &mut self,
        order: Option<(usize, bool)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc().output.editing() {
            return;
        }
        let grid = &self.doc().output.grid;
        if self.source.dialect() == crate::editor::Dialect::Mongo
            && order.is_some_and(|(i, _)| i + 1 == grid.columns.len())
        {
            return;
        }
        if let (Some(index), Some(mut browse)) =
            (self.doc().table_index(), grid.request.browse.clone())
        {
            browse.order = order.map(|(i, desc)| (grid.columns[i].clone(), desc));
            self.browse_table(index, browse, w, cx);
        } else {
            self.doc_mut().output.sort = order;
            cx.notify();
        }
    }
    fn new_filter(&mut self, column: String, w: &mut Window, cx: &mut Context<Self>) {
        let value = input(tr::param_value(), "", w, cx);
        cx.subscribe_in(&value, w, |s, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                s.accept_filter(w, cx);
            }
        })
        .detach();
        value.update(cx, |v, cx| v.focus(w, cx));
        self.doc_mut().output.predicate = Some(Filter {
            column,
            op: Operator::Equal,
            value,
        });
        cx.notify();
    }
    fn accept_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.doc().busy() {
            return;
        }
        if let Some(f) = &self.doc().output.predicate {
            let filter =
                Predicate::new(f.column.clone(), f.op, f.value.read(cx).value().to_string());
            self.add_filter(filter, w, cx);
        }
    }
    fn add_filter(&mut self, filter: Predicate, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.doc().table_index()
            && let Some(mut browse) = self.doc().output.grid.request.browse.clone()
        {
            browse.filters.push(filter);
            self.browse_table(index, browse, w, cx);
        }
    }

    pub(super) fn table_menu(
        &self,
        mut menu: PopupMenu,
        target: Target,
        view: WeakEntity<Workspace>,
        cx: &App,
    ) -> PopupMenu {
        let Some(index) = self.doc().table_index() else {
            return menu;
        };
        let grid = &self.doc().output.grid;
        let column = match target {
            Target::Cell(_, j) | Target::Header(j) => j,
        };
        let name = grid.columns[column].clone();
        let id = self.doc().id;
        let action = |label: String, callback: MenuAction| {
            let view = view.clone();
            let grid = grid.clone();
            PopupMenuItem::new(label)
                .disabled(self.doc().busy())
                .on_click(move |_, w, cx| {
                    let _ = view.update(cx, |s, cx| {
                        if s.doc().id == id
                            && Arc::ptr_eq(&s.doc().output.grid, &grid)
                            && !s.doc().busy()
                        {
                            callback(s, w, cx);
                        }
                    });
                })
        };
        if self.source.dialect() == crate::editor::Dialect::Mongo {
            let t = &self.tables[index];
            if !t.view {
                let full = self.source.table_name(&t.schema, &t.name);
                let insert = format!("{full}.insertOne({{\n  \n}});");
                menu = menu.item(action(
                    tr::mongo_insert_console().into(),
                    Box::new(move |s, w, cx| s.add_console(insert.clone(), None, w, cx)),
                ));
                if let Target::Cell(row, _) = target
                    && let Some(id) = grid.rows[row].last().and_then(mongo_id)
                {
                    let update = format!(
                        "{full}.updateOne({{_id: {{$eq: {id}}}}}, {{\n  $set: {{\n    // {}\n  }}\n}});",
                        tr::mongo_set_fields()
                    );
                    let delete = format!("{full}.deleteOne({{_id: {{$eq: {id}}}}});");
                    menu = menu
                        .item(action(
                            tr::mongo_update_console().into(),
                            Box::new(move |s, w, cx| s.add_console(update.clone(), None, w, cx)),
                        ))
                        .item(action(
                            tr::mongo_delete_console().into(),
                            Box::new(move |s, w, cx| s.add_console(delete.clone(), None, w, cx)),
                        ));
                }
            }
            if column + 1 == grid.columns.len() {
                return menu;
            }
        }
        if self.editable_table(cx)
            && let Target::Cell(row, col) = target
        {
            let out = &self.doc().output;
            let change = out.change(row);
            let deleted = change.is_some_and(|c| c.action == db::edit::Action::Delete);
            let t = &self.tables[index];
            let field = &t.fields[col];
            menu = menu
                .separator()
                .when(!deleted, |menu| {
                    menu.item(action(
                        tr::edit_data().into(),
                        Box::new(move |s, w, cx| {
                            s.doc_mut().output.select((row, col), false, w);
                            s.edit_cell(w, cx)
                        }),
                    ))
                })
                .when(
                    !deleted && !matches!(field.editor, db::edit::Editor::Enum(_)),
                    |menu| {
                        menu.item(action(
                            tr::edit_null().into(),
                            Box::new(move |s, w, cx| s.set_cell_null(row, col, w, cx)),
                        ))
                    },
                )
                .item(
                    action(
                        tr::edit_update().into(),
                        Box::new(move |s, w, cx| {
                            s.doc_mut().output.select((row, col), false, w);
                            s.edit_selected(false, w, cx)
                        }),
                    )
                    .disabled(deleted),
                )
                .item(action(
                    tr::edit_insert().into(),
                    Box::new(|s, w, cx| s.add_row(w, cx)),
                ))
                .item(
                    action(
                        tr::edit_delete().into(),
                        Box::new(move |s, w, cx| {
                            s.doc_mut().output.select((row, col), false, w);
                            s.mark_delete(false, w, cx)
                        }),
                    )
                    .disabled(deleted),
                )
                .item(
                    action(
                        tr::edit_undo().into(),
                        Box::new(move |s, w, cx| {
                            s.doc_mut().output.select((row, col), false, w);
                            s.mark_delete(true, w, cx)
                        }),
                    )
                    .disabled(change.is_none()),
                );
        }
        if self.doc().output.pending_edits() {
            return menu;
        }
        if let Target::Cell(row, _) = target {
            for link in &self.tables[index].links {
                if let Some(related) = Browse::related(link, grid, row)
                    && self
                        .tables
                        .iter()
                        .any(|t| t.name == link.table && t.schema == link.schema)
                {
                    let caption = format!("{}.{} · {}", link.schema, link.table, link.name);
                    let dest = (link.schema.clone(), link.table.clone());
                    menu = menu.item(action(
                        tr::open_related(caption),
                        Box::new(move |s, w, cx| {
                            if let Some(i) = s
                                .tables
                                .iter()
                                .position(|t| t.schema == dest.0 && t.name == dest.1)
                            {
                                s.open_table_with(
                                    i,
                                    Some(Page::Data),
                                    Some(related.clone()),
                                    w,
                                    cx,
                                );
                            }
                        }),
                    ));
                }
            }
            let filter = Predicate::matching(&name, &grid.rows[row][column]);
            menu = menu.item(action(
                tr::filter_value().into(),
                Box::new(move |s, w, cx| s.add_filter(filter.clone(), w, cx)),
            ));
        }
        menu.item(action(
            tr::server_filter().into(),
            Box::new(move |s, w, cx| s.new_filter(name.clone(), w, cx)),
        ))
        .separator()
    }

    pub(super) fn table_filters(&self, cx: &mut Context<Self>) -> Option<Div> {
        let index = self.doc().table_index()?;
        let out = &self.doc().output;
        let browse = out.grid.request.browse.as_ref()?;
        let p = self.palette();
        let mut panel = col().flex_none();
        if !browse.filters.is_empty() {
            let mut list = row()
                .id("server-filters")
                .overflow_x_scroll()
                .flex_none()
                .bg(p.panel)
                .h(px(34.))
                .px_2()
                .child(glyph("filter"))
                .child(
                    div()
                        .text_color(p.muted)
                        .text_xs()
                        .child(tr::filter_applied()),
                );
            for (i, f) in browse.filters.iter().enumerate() {
                let val = if f.op.unary() {
                    String::new()
                } else {
                    f.value.chars().take(40).collect()
                };
                list = list.child(
                    p.button(
                        ("remove-condition", i),
                        "close",
                        format!("{} {} {val}", f.column, f.op.label()),
                    )
                    .bg(p.selected)
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if let Some(mut spec) = v.doc().output.grid.request.browse.clone()
                            && i < spec.filters.len()
                        {
                            spec.filters.remove(i);
                            v.browse_table(index, spec, w, cx);
                        }
                    })),
                );
            }
            panel = panel.child(
                list.child(p.button("clear-filters", "", tr::clear_filters()).on_click(
                    cx.listener(move |s, _, w, cx| {
                        if let Some(mut spec) = s.doc().output.grid.request.browse.clone() {
                            spec.filters.clear();
                            s.browse_table(index, spec, w, cx)
                        }
                    }),
                )),
            );
        }
        if let Some(f) = &out.predicate {
            let op = f.op;
            let view = cx.weak_entity();
            let operators = Button::new("operator")
                .small()
                .ghost()
                .label(op.label())
                .icon(IconName::ChevronDown)
                .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, _| {
                    for variant in Operator::ALL {
                        let view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(variant.label())
                                .checked(op == variant)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |s, cx| {
                                        if let Some(f) = s.doc_mut().output.predicate.as_mut() {
                                            f.op = variant;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });
            let filter = p
                .strip()
                .gap_1()
                .px_2()
                .child(glyph("filter"))
                .child(div().max_w(px(155.)).truncate().child(f.column.clone()))
                .child(operators)
                .child(
                    div()
                        .flex_1()
                        .when(!op.unary(), |d| d.child(Input::new(&f.value).small())),
                )
                .child(
                    p.button("apply-filter", "check", tr::apply_filter())
                        .text_color(p.blue)
                        .on_click(cx.listener(|s, _, w, cx| s.accept_filter(w, cx))),
                )
                .child(p.button("cancel-filter", "close", "").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.doc_mut().output.predicate = None;
                        cx.notify();
                    },
                )));
            panel = panel.child(motion::reveal("table-filter", filter, cx));
        }
        Some(panel)
    }
}

#[cfg(test)]
mod mongo_tests {
    use super::{db, mongo_id};
    #[test]
    fn mongo_write_template_quotes_ids_and_excludes_objects() {
        let id = |s: &str| mongo_id(&db::Cell::new(s, db::Kind::Document));
        assert_eq!(id(r#"{"_id":"a\";x"}"#).as_deref(), Some(r#""a\";x""#));
        assert_eq!(id(r#"{"_id":123}"#).as_deref(), Some("123"));
        assert_eq!(
            id(r#"{"_id":{"$oid":"1234567890abcdefabcdef01"}}"#).as_deref(),
            Some(r#"{"$oid":"1234567890abcdefabcdef01"}"#)
        );
        assert!(id(r#"{"_id":{"$ne":null}}"#).is_none());
        assert!(id(r#"{"k":42}"#).is_none());
    }
}
