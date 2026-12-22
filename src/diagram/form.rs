//! Property form for the selected draft table. Inputs are rebuilt whenever the
//! selection changes; typing edits the draft model in place.
use super::*;
use gpui_component::input::InputEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Schema,
    Name,
    ColumnName(usize),
    ColumnType(usize),
    ColumnDefault(usize),
}

pub(super) struct Bound {
    pub input: Entity<InputState>,
    _sub: Subscription,
}

pub(super) struct Field {
    pub name: Bound,
    pub ty: types::Picker,
    pub default: Bound,
}

pub(super) struct Form {
    pub table: u64,
    pub schema: Bound,
    pub name: Bound,
    pub fields: Vec<Field>,
}

fn bind(
    cell: Cell,
    doc_id: usize,
    table: u64,
    placeholder: &str,
    value: &str,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) -> Bound {
    let input = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder(placeholder.to_owned())
            .default_value(value.to_owned())
    });
    let sub = cx.subscribe_in(
        &input,
        w,
        move |workspace: &mut Workspace, input, event: &InputEvent, _w, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                workspace.diagram_text(doc_id, table, cell, value, cx);
            }
        },
    );
    Bound { input, _sub: sub }
}

pub(super) fn build(
    doc_id: usize,
    table: &draft::DraftTable,
    catalog: &types::Catalog,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) -> Form {
    let schema = bind(
        Cell::Schema,
        doc_id,
        table.id,
        tr::schema(),
        &table.schema,
        w,
        cx,
    );
    let name = bind(
        Cell::Name,
        doc_id,
        table.id,
        tr::designer_table_name(),
        &table.name,
        w,
        cx,
    );
    let fields = table
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| Field {
            name: bind(
                Cell::ColumnName(i),
                doc_id,
                table.id,
                tr::designer_name(),
                &c.name,
                w,
                cx,
            ),
            ty: types::Picker::new(catalog, doc_id, table.id, i, &c.ty, w, cx),
            default: bind(
                Cell::ColumnDefault(i),
                doc_id,
                table.id,
                tr::designer_default(),
                &c.default,
                w,
                cx,
            ),
        })
        .collect();
    Form {
        table: table.id,
        schema,
        name,
        fields,
    }
}

impl Workspace {
    /// Rebuild the bound inputs and the SQL preview before the page is drawn.
    pub(crate) fn sync_diagram(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let doc_id = self.doc().id;
        let Some(d) = self.doc().diagram() else {
            return;
        };
        let want = d.selected.and_then(Hit::table).and_then(|node| {
            let scene = d.scene.as_ref()?.borrow();
            let index = scene.draft_index(node)?;
            Some(d.state.draft.tables.get(index)?.id)
        });
        let fresh_catalog = want
            .filter(|_| d.type_catalog.is_none())
            .and_then(|id| d.state.draft.table(id))
            .map(|table| {
                types::Catalog::new(self.source.clone(), table.schema.clone(), doc_id, cx)
            });
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        if d.sql_input.read(cx).value().as_ref() != d.sql.as_str() {
            d.sql_input
                .update(cx, |input, cx| input.set_value(d.sql.clone(), w, cx));
        }
        let Some(table) = want.and_then(|id| d.state.draft.table(id)) else {
            d.form = None;
            return;
        };
        if fresh_catalog.is_some() {
            d.type_catalog = fresh_catalog;
        }
        let Some(catalog) = &d.type_catalog else {
            return;
        };
        if let Some(form) = &mut d.form
            && form.table == table.id
        {
            for (field, column) in form.fields.iter_mut().zip(&table.columns) {
                field.ty.sync(catalog, &column.ty, w, cx);
            }
        } else {
            d.form = Some(build(doc_id, table, catalog, w, cx));
        }
    }

    pub(super) fn diagram_text(
        &mut self,
        doc_id: usize,
        table_id: u64,
        cell: Cell,
        value: String,
        cx: &mut Context<Self>,
    ) {
        {
            let Some(d) = self
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(Document::diagram_mut)
            else {
                return;
            };
            if d.creating {
                return;
            }
            let model = &mut d.state.draft;
            let Some(index) = model.tables.iter().position(|t| t.id == table_id) else {
                return;
            };
            match cell {
                Cell::Schema => model.tables[index].schema = value,
                Cell::Name => model.tables[index].name = value,
                Cell::ColumnName(col) => {
                    let Some(column) = model.tables[index].columns.get_mut(col) else {
                        return;
                    };
                    let before = std::mem::replace(&mut column.name, value);
                    let after = column.name.clone();
                    if before != after {
                        for link in &mut model.links {
                            if link.from == draft::NodeRef::Draft(table_id)
                                && link.from_column == before
                            {
                                link.from_column = after.clone();
                            }
                            if link.to == draft::NodeRef::Draft(table_id)
                                && link.to_column == before
                            {
                                link.to_column = after.clone();
                            }
                        }
                    }
                }
                Cell::ColumnType(col) => {
                    if let Some(column) = model.tables[index].columns.get_mut(col) {
                        column.ty = value;
                    }
                }
                Cell::ColumnDefault(col) => {
                    if let Some(column) = model.tables[index].columns.get_mut(col) {
                        column.default = value;
                    }
                }
            }
        }
        self.rebuild_model(doc_id, cx);
        self.save_tabs_later(cx);
        cx.notify();
    }
}
