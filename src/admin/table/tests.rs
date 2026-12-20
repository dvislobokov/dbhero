use super::{Editor, Field, Part, Source, TableEditor, TableId, alter};
use dbhero_engine::{COL, IDX};

fn customers(source: &Source, member: Option<(&'static str, String)>) -> TableEditor {
    let draft = alter::Draft::load(source, &TableId::new("main", "customers")).unwrap();
    TableEditor::new(draft, member)
}

#[test]
fn context_menu_preselects_the_requested_column_or_index() {
    let source = Source::demo();
    let t = customers(&source, Some((COL, "name".into())));
    assert!(matches!(t.selected, Part::Column(i) if t.draft.columns[i].name == "name"));
    assert_eq!(t.selection_index(), 3);
    let name = "idx_customers_city";
    let t = customers(&source, Some((IDX, name.into())));
    assert!(matches!(t.selected, Part::Index(i) if t.draft.indexes[i].name == name));
    let t = customers(&source, Some((IDX, "no_longer_present".into())));
    assert!(matches!(t.selected, Part::Table));
}

#[test]
fn new_indexes_follow_column_identity_through_renames_removals_and_undo() {
    let mut t = customers(&Source::demo(), None);
    let first = t.draft.columns.len();
    let second = first + 1;
    for name in ["temp", "amount"] {
        t.add_column();
        t.set_text(Field::Name, name.into());
        t.set_text(Field::DataType, "INTEGER".into());
    }
    t.add_index();
    let index = t.draft.indexes.len() - 1;
    t.set_text(Field::Name, "ix_amount".into());
    t.choose(Field::IndexColumn, second);
    t.choose(Field::IndexColumn, second);
    t.choose(Field::IndexColumn, 0);
    t.selected = Part::Column(second);
    assert!(!t.can_drop());
    t.set_text(Field::Name, "total".into());
    assert_eq!(t.indexes_for(second).next().unwrap().0, index);
    t.selected = Part::Column(first);
    t.remove();
    assert_eq!(t.index_fields[index], [first, 0]);
    assert_eq!(t.indexes_for(first).next().unwrap().0, index);
    assert_eq!(t.draft.indexes[index].columns, ["total", "id"]);
    t.undo_remove();
    assert_eq!(t.index_fields[index], [second, 0]);
    t.selected = Part::Index(index);
    t.remove();
    t.selected = Part::Column(second);
    t.set_text(Field::Name, "subtotal".into());
    t.undo_remove();
    assert_eq!(t.draft.indexes[index].columns, ["subtotal", "id"]);
    let p = t.preview().unwrap();
    assert!(p.sql.contains(r#"("subtotal", "id")"#));
    assert_eq!(p.changes.len(), 3);
    assert!(!p.destructive);
}

#[test]
fn original_index_link_survives_column_rename_without_rewriting_the_catalog() {
    let mut t = customers(&Source::demo(), Some((COL, "city".into())));
    let Part::Column(i) = t.selected else {
        panic!()
    };
    t.set_text(Field::Name, "location".into());
    let (_, index) = t.indexes_for(i).next().unwrap();
    assert_eq!(index.name, "idx_customers_city");
    assert_eq!(index.columns, ["city"]);
}

#[test]
fn review_is_bound_to_the_draft_and_detects_a_concurrent_change() {
    let source = Source::demo();
    let mut t = customers(&source, None);
    t.selected = Part::Column(0);
    assert!(!t.can_drop());
    t.selected = Part::Table;
    t.set_text(Field::Name, "buyers".into());
    let editor = Editor::Table(t);
    let preview = editor.preview().unwrap();
    let (_, before, after) = &preview.changes[0];
    assert_eq!((before.as_str(), after.as_str()), ("customers", "buyers"));
    let cmd = editor.command().unwrap();
    assert!(cmd.check(&source, "a different statement").is_err());
    cmd.check(&source, &preview.sql).unwrap();

    let mut concurrent = customers(&source, None);
    concurrent.add_column();
    concurrent.set_text(Field::Name, "from_another_editor".into());
    concurrent.set_text(Field::DataType, "TEXT".into());
    concurrent.draft.apply(&source).unwrap();
    assert!(cmd.check(&source, &preview.sql).is_err());
    assert!(cmd.apply(&source).is_err());
    let current = customers(&source, None);
    assert_eq!(
        current.draft.columns.last().unwrap().name,
        "from_another_editor"
    );
}

#[test]
fn dropping_an_index_requires_confirmation_and_can_be_undone() {
    let mut t = customers(&Source::demo(), Some((IDX, "idx_customers_city".into())));
    assert!(t.can_drop());
    t.remove();
    let preview = t.preview().unwrap();
    assert!(preview.destructive && !preview.warnings.is_empty());
    assert!(preview.sql.contains("DROP INDEX"));
    assert_eq!(preview.changes[0].2, "");
    t.undo_remove();
    assert!(!t.draft.changed());
}
