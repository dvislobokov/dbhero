//! Type choices shared by the columns of one ER diagram. A search can also
//! produce a parameterized type, without sending a query to the database.
use super::*;
use dbhero_engine::{alter, create};
use gpui_component::{
    IndexPath,
    select::{Select, SelectDelegate, SelectEvent, SelectItem, SelectState},
};

#[derive(Clone)]
struct Item {
    value: SharedString,
    custom: bool,
}

impl SelectItem for Item {
    type Value = SharedString;
    fn title(&self) -> SharedString {
        self.value.clone()
    }
    fn value(&self) -> &SharedString {
        &self.value
    }
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let label = if self.custom {
            tr::er_use_type(self.value.clone()).into()
        } else {
            self.value.clone()
        };
        let value = self.value.clone();
        div()
            .debug_selector(move || format!("er-type-option-{value}"))
            .truncate()
            .child(label)
    }
}

/// Keep a single list for a large PostgreSQL catalog, only allocating
/// search results for the field with an open menu.
struct TypeList {
    choices: Rc<[Item]>,
    filtered: Option<Vec<Item>>,
}

impl TypeList {
    fn new(choices: &Rc<[Item]>, current: &str) -> (Self, Option<IndexPath>) {
        let mut choices = choices.clone();
        let mut pos = choices.iter().position(|v| v.value.as_ref() == current);
        if pos.is_none() && !current.trim().is_empty() {
            pos = Some(choices.len());
            let mut rows = choices.to_vec();
            rows.push(Item {
                value: current.to_owned().into(),
                custom: false,
            });
            choices = rows.into();
        }
        let selected = pos.map(|i| IndexPath::default().row(i));
        (
            Self {
                choices,
                filtered: None,
            },
            selected,
        )
    }

    fn rows(&self) -> &[Item] {
        self.filtered.as_deref().unwrap_or(&self.choices)
    }

    fn filter(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            self.filtered = None;
            return;
        }
        let lower = query.to_lowercase();
        let mut found = self
            .choices
            .iter()
            .filter(|item| item.value.to_lowercase().contains(&lower))
            .cloned()
            .collect::<Vec<_>>();
        found.sort_by_cached_key(|item| {
            let name = item.value.to_lowercase();
            (name != lower, !name.starts_with(&lower))
        });
        if !found
            .iter()
            .any(|entry| entry.value.eq_ignore_ascii_case(query))
        {
            found.push(Item {
                value: query.to_owned().into(),
                custom: true,
            });
        }
        self.filtered = Some(found);
    }
}

impl SelectDelegate for TypeList {
    type Item = Item;
    fn items_count(&self, _: usize) -> usize {
        self.rows().len()
    }
    fn item(&self, ix: IndexPath) -> Option<&Item> {
        self.rows().get(ix.row)
    }
    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Self::Item: SelectItem<Value = V>,
        V: PartialEq,
    {
        self.rows()
            .iter()
            .position(|v| v.value() == value)
            .map(|i| IndexPath::default().row(i))
    }
    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<SelectState<Self>>,
    ) -> Task<()> {
        self.filter(query);
        Task::ready(())
    }
}

pub(super) struct Catalog {
    choices: Rc<[Item]>,
    _load: Option<Task<()>>,
}

impl Catalog {
    fn choices(names: impl IntoIterator<Item = String>) -> Rc<[Item]> {
        names
            .into_iter()
            .map(|name| Item {
                value: name.into(),
                custom: false,
            })
            .collect()
    }

    pub fn new(source: Source, schema: String, doc_id: usize, cx: &mut Context<Workspace>) -> Self {
        let dialect = source.dialect();
        let choices = Self::choices(alter::types(dialect).iter().map(|name| (*name).to_owned()));
        // SQLite and SQL Server use the same fixed lists as ALTER. PostgreSQL
        // has user-defined types, and MySQL and MariaDB depend on the version.
        let load = matches!(
            dialect,
            dbhero_editor::Dialect::Pg
                | dbhero_editor::Dialect::Mysql
                | dbhero_editor::Dialect::Maria
        )
        .then(|| {
            let task = cx.background_executor().spawn(async move {
                create::Options::load(&source, &schema).map(|options| options.types)
            });
            cx.spawn(async move |this, cx| {
                let Ok(names) = task.await else { return };
                if names.is_empty() {
                    return;
                }
                let _ = this.update(cx, |view, cx| {
                    if let Some(d) = view
                        .docs
                        .iter_mut()
                        .find(|doc| doc.id == doc_id)
                        .and_then(Document::diagram_mut)
                        && let Some(catalog) = &mut d.type_catalog
                    {
                        catalog.choices = Self::choices(names);
                        cx.notify();
                    }
                });
            })
        });
        Self {
            choices,
            _load: load,
        }
    }
}

pub(super) struct Picker {
    menu: Entity<SelectState<TypeList>>,
    choices: Rc<[Item]>,
    _subscriptions: [Subscription; 2],
}

impl Picker {
    pub fn new(
        catalog: &Catalog,
        doc_id: usize,
        table: u64,
        index: usize,
        current: &str,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let choices = catalog.choices.clone();
        let (items, selected) = TypeList::new(&choices, current);
        let menu = cx.new(|cx| SelectState::new(items, selected, w, cx).searchable(true));
        let confirm = cx.subscribe_in(
            &menu,
            w,
            move |workspace, _, event: &SelectEvent<TypeList>, w, cx| {
                if let SelectEvent::Confirm(Some(ty)) = event {
                    workspace.diagram_text(
                        doc_id,
                        table,
                        form::Cell::ColumnType(index),
                        ty.to_string(),
                        cx,
                    );
                }
                workspace.reset_diagram_picker(doc_id, table, index, w, cx);
            },
        );
        let dismiss = cx.subscribe_in(&menu, w, move |workspace, _, _: &DismissEvent, w, cx| {
            workspace.reset_diagram_picker(doc_id, table, index, w, cx);
        });
        Self {
            menu,
            choices,
            _subscriptions: [confirm, dismiss],
        }
    }

    pub fn sync(
        &mut self,
        catalog: &Catalog,
        current: &str,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if Rc::ptr_eq(&self.choices, &catalog.choices) || self.menu.read(cx).is_open() {
            return;
        }
        self.choices = catalog.choices.clone();
        let (items, selected) = TypeList::new(&self.choices, current);
        self.menu.update(cx, |menu, cx| {
            menu.set_items(items, w, cx);
            menu.set_selected_index(selected, w, cx);
            cx.notify();
        });
    }

    pub fn render(&self, busy: bool) -> impl IntoElement + use<> {
        Select::new(&self.menu)
            .small()
            .w_full()
            .menu_width(px(254.))
            .placeholder(tr::designer_type())
            .search_placeholder(tr::er_search_type())
            .disabled(busy)
    }
}

impl Workspace {
    // The select retains its last search and filtered index. Reopening the
    // field should always show the complete list with the committed type.
    fn reset_diagram_picker(
        &mut self,
        doc_id: usize,
        table: u64,
        i: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self
            .docs
            .iter_mut()
            .find(|doc| doc.id == doc_id)
            .and_then(Document::diagram_mut)
        else {
            return;
        };
        let Some(catalog) = &d.type_catalog else {
            return;
        };
        let Some(field) = d
            .form
            .as_mut()
            .filter(|f| f.table == table)
            .and_then(|f| f.fields.get_mut(i))
        else {
            return;
        };
        let Some(column) = d.state.draft.table(table).and_then(|t| t.columns.get(i)) else {
            return;
        };
        let focused = field.ty.menu.read(cx).is_focused(w, cx);
        field.ty = Picker::new(catalog, doc_id, table, i, &column.ty, w, cx);
        if focused {
            w.focus(&field.ty.menu.focus_handle(cx));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, SelectDelegate, TypeList};

    #[test]
    fn type_search_keeps_parameterized_and_qualified_names_intact() {
        let names = Catalog::choices(["integer", "text", "app.mood"].map(str::to_string));
        let (mut types, selected) = TypeList::new(&names, "numeric(12, 4)");
        assert_eq!(
            types.item(selected.unwrap()).unwrap().value.as_ref(),
            "numeric(12, 4)"
        );
        types.filter("MOOD");
        assert_eq!(types.rows()[0].value.as_ref(), "app.mood");
        types.filter("text");
        assert_eq!(types.rows().len(), 1);
        assert!(!types.rows()[0].custom);
        types.filter(" varchar(120) ");
        assert!(types.rows()[0].custom);
        assert_eq!(types.rows()[0].value.as_ref(), "varchar(120)");
        types.filter("");
        assert_eq!(types.rows().len(), 4);
    }
}
