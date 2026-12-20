use super::*;
use fields::{OptionRow, Spec, heading, line, note, properties};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Table,
    Column(usize),
    Index(usize),
}

pub(super) struct TableEditor {
    pub draft: alter::Draft,
    selected: Part,
    // Preserve column identity through renames and temporary duplicate names.
    // Existing indexes keep their catalog definition for the backend diff.
    index_fields: Vec<Vec<usize>>,
    undo: Vec<Removal>,
}

enum Removal {
    Column(usize, alter::Column),
    Index(usize, alter::Index, Vec<usize>),
}

fn column_label(c: &alter::Column) -> String {
    let mut label = format!("{}  {}", c.name, c.data_type);
    if c.not_null {
        label.push_str(" NOT NULL")
    }
    if !c.default.is_empty() {
        label.push_str(" DEFAULT ");
        label.push_str(&c.default);
    }
    label
}

fn index_label(i: &alter::Index) -> String {
    format!(
        "{}{} ({})",
        if i.unique { "UNIQUE " } else { "" },
        i.name,
        i.columns.join(", ")
    )
}

impl TableEditor {
    pub(super) fn new(draft: alter::Draft, member: Option<(&'static str, String)>) -> Self {
        let selected = match member {
            Some((dbhero_engine::COL, name)) => draft
                .columns
                .iter()
                .position(|c| c.name == name)
                .map(Part::Column),
            Some((dbhero_engine::IDX, name)) => draft
                .indexes
                .iter()
                .position(|i| i.name == name)
                .map(Part::Index),
            _ => None,
        }
        .unwrap_or(Part::Table);
        Self {
            index_fields: vec![Vec::new(); draft.indexes.len()],
            draft,
            selected,
            undo: Vec::new(),
        }
    }

    pub(super) fn selection_index(&self) -> usize {
        match self.selected {
            Part::Table => 0,
            Part::Column(i) => i + 2,
            Part::Index(i) => self.draft.columns.len() + 3 + i,
        }
    }

    pub(super) fn specs(&self) -> Vec<Spec> {
        let d = &self.draft;
        match self.selected {
            Part::Table => vec![Spec::Text(
                Field::Name,
                d.name.clone(),
                "table_name",
                d.original.can_rename,
            )],
            Part::Column(i) => {
                let col = &d.columns[i];
                let new = col.original.is_none();
                let mut fields = vec![
                    Spec::Text(
                        Field::Name,
                        col.name.clone(),
                        "column_name",
                        new || col.can_rename,
                    ),
                    Spec::Text(
                        Field::DataType,
                        col.data_type.clone(),
                        ddl::type_name(),
                        new || col.can_modify,
                    ),
                    Spec::Text(
                        Field::DefaultValue,
                        col.default.clone(),
                        ddl::optional(),
                        new || col.can_default,
                    ),
                ];
                if new || col.can_modify {
                    fields.push(Spec::List(
                        Field::TypePicker,
                        d.types()
                            .iter()
                            .enumerate()
                            .map(|(i, label)| OptionRow(i, (*label).into()))
                            .collect(),
                        None,
                    ));
                }
                fields
            }
            Part::Index(i) => {
                let idx = &d.indexes[i];
                let mut fields = vec![Spec::Text(
                    Field::Name,
                    idx.name.clone(),
                    "index_name",
                    idx.original.is_none(),
                )];
                if idx.original.is_none() {
                    let available: Vec<_> = d
                        .columns
                        .iter()
                        .enumerate()
                        .filter(|(n, c)| {
                            !c.name.trim().is_empty() && !self.index_fields[i].contains(n)
                        })
                        .map(|(i, c)| OptionRow(i, c.name.clone()))
                        .collect();
                    if !available.is_empty() {
                        fields.push(Spec::List(Field::IndexColumn, available, None));
                    }
                }
                fields
            }
        }
    }

    fn sync_indexes(&mut self) {
        for (index, fields) in self.draft.indexes.iter_mut().zip(&self.index_fields) {
            if index.original.is_none() {
                index.columns = fields
                    .iter()
                    .map(|&i| self.draft.columns[i].name.clone())
                    .collect();
            }
        }
    }

    fn indexes_for(&self, column: usize) -> impl Iterator<Item = (usize, &alter::Index)> {
        let original = self.draft.columns[column]
            .original
            .map(|n| &self.draft.original.columns[n].name);
        self.draft
            .indexes
            .iter()
            .enumerate()
            .filter(move |(n, idx)| {
                if idx.original.is_some() {
                    original.is_some_and(|name| idx.columns.contains(name))
                } else {
                    self.index_fields[*n].contains(&column)
                }
            })
    }

    pub(super) fn set_text(&mut self, field: Field, value: String) {
        match (self.selected, field) {
            (Part::Table, Field::Name) => self.draft.name = value,
            (Part::Column(i), Field::Name) => {
                self.draft.columns[i].name = value;
                self.sync_indexes()
            }
            (Part::Column(i), Field::DataType) => self.draft.columns[i].data_type = value,
            (Part::Column(i), Field::DefaultValue) => self.draft.columns[i].default = value,
            (Part::Index(i), Field::Name) => self.draft.indexes[i].name = value,
            _ => (),
        }
    }

    pub(super) fn choose(&mut self, field: Field, index: usize) {
        match (self.selected, field) {
            (Part::Column(i), Field::TypePicker) => {
                self.draft.columns[i].data_type = self.draft.types()[index].into()
            }
            (Part::Index(i), Field::IndexColumn) if !self.index_fields[i].contains(&index) => {
                self.index_fields[i].push(index);
                self.sync_indexes();
            }
            _ => (),
        }
    }

    fn add_column(&mut self) {
        if !self.draft.original.can_alter {
            return;
        }
        self.selected = Part::Column(self.draft.columns.len());
        self.draft.columns.push(alter::Column::default());
    }

    fn add_index(&mut self) {
        if !self.draft.original.can_index {
            return;
        }
        self.selected = Part::Index(self.draft.indexes.len());
        self.draft.indexes.push(alter::Index::default());
        self.index_fields.push(vec![]);
    }

    fn can_drop(&self) -> bool {
        match self.selected {
            Part::Table => false,
            Part::Column(i) => {
                let c = &self.draft.columns[i];
                (c.original.is_none() || c.can_drop)
                    && !self.index_fields.iter().any(|cols| cols.contains(&i))
            }
            Part::Index(i) => {
                let idx = &self.draft.indexes[i];
                idx.original.is_none() || idx.can_drop
            }
        }
    }

    fn remove(&mut self) {
        if !self.can_drop() {
            return;
        }
        let entry = match self.selected {
            Part::Table => return,
            Part::Column(i) => {
                for n in self.index_fields.iter_mut().flatten() {
                    if *n > i {
                        *n -= 1
                    }
                }
                Removal::Column(i, self.draft.columns.remove(i))
            }
            Part::Index(i) => {
                Removal::Index(i, self.draft.indexes.remove(i), self.index_fields.remove(i))
            }
        };
        self.undo.push(entry);
        self.selected = Part::Table;
    }

    fn undo_remove(&mut self) {
        match self.undo.pop() {
            Some(Removal::Column(i, column)) => {
                for n in self.index_fields.iter_mut().flatten() {
                    if *n >= i {
                        *n += 1
                    }
                }
                self.draft.columns.insert(i, column);
                self.selected = Part::Column(i);
            }
            Some(Removal::Index(i, index, fields)) => {
                self.draft.indexes.insert(i, index);
                self.index_fields.insert(i, fields);
                self.selected = Part::Index(i);
                self.sync_indexes();
            }
            None => (),
        }
    }

    pub(super) fn preview(&self) -> anyhow::Result<Preview> {
        let d = &self.draft;
        let p = d.preview()?;
        let mut changes = Vec::with_capacity(p.changes);
        let mut diff = |label: &str, before: String, after: String| {
            changes.push((label.to_owned(), before, after))
        };
        if d.name != d.original.id.name {
            diff(ddl::table(), d.original.id.name.clone(), d.name.clone())
        }
        let cols: BTreeSet<_> = d.columns.iter().filter_map(|c| c.original).collect();
        for (i, c) in d.original.columns.iter().enumerate() {
            if !cols.contains(&i) {
                diff(ddl::column(), column_label(c), String::new())
            }
        }
        for c in &d.columns {
            let original = c.original.map(|i| &d.original.columns[i]);
            if original != Some(c) {
                diff(
                    ddl::column(),
                    original.map(column_label).unwrap_or_default(),
                    column_label(c),
                )
            }
        }
        let indexes: BTreeSet<_> = d.indexes.iter().filter_map(|i| i.original).collect();
        for (i, idx) in d.original.indexes.iter().enumerate() {
            if !indexes.contains(&i) {
                diff(ddl::index(), index_label(idx), String::new())
            }
        }
        for idx in d.indexes.iter().filter(|i| i.original.is_none()) {
            diff(ddl::index(), String::new(), index_label(idx));
        }
        Ok(Preview {
            sql: p.sql,
            destructive: p.destructive,
            warnings: p.warnings,
            changes,
            blocked: None,
        })
    }
}

impl Dialog {
    fn edit_table(
        &mut self,
        focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut TableEditor),
    ) {
        if !self.editing() {
            return;
        }
        let Some(Editor::Table(t)) = &mut self.editor else {
            return;
        };
        change(t);
        self.list
            .scroll_to_item(t.selection_index(), ScrollStrategy::Center);
        self.rebuild(focus, w, cx);
    }
}
