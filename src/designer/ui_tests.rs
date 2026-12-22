use super::tab::{Model, Section, TableDesigner};
use crate::{Root, Source, Workspace, catalog, documents::Content};
use dbhero_engine::diagram::Scope;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_component::input::InputState;

fn setup(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(crate::init_components);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let src = Source::demo();
        let catalog = catalog::Prepared::new(&src, src.catalog().unwrap());
        let view = cx.new(|cx| Workspace::new(src, catalog, Default::default(), false, w, cx));
        workspace = Some(view.clone());
        Root::new(view, w, cx)
    });
    cx.simulate_resize(size(px(1240.), px(800.)));
    cx.run_until_parked();
    (workspace.unwrap(), cx)
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn designer(view: &Workspace) -> &TableDesigner {
    let Content::Designer(d) = &view.doc().content else {
        panic!("expected a table designer")
    };
    d
}

fn enter(input: Entity<InputState>, value: &str, cx: &mut VisualTestContext) {
    cx.update(|w, cx| input.update(cx, |s, cx| s.set_value(value.to_owned(), w, cx)));
    cx.run_until_parked();
}

#[gpui::test]
fn removing_a_column_keeps_the_next_input_bound_to_its_visible_row(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.update(|w, cx| view.update(cx, |v, cx| v.open_new_table_designer("main".into(), w, cx)));
    cx.run_until_parked();
    let name = view.read_with(cx, |v, _| {
        designer(v).table_name.as_ref().unwrap().input.clone()
    });
    enter(name, "shipments", cx);
    click("designer-add-column", cx);
    click("designer-add-column", cx);
    click("designer-remove-column-0", cx);
    let remaining = view.read_with(cx, |v, _| {
        let d = designer(v);
        assert_eq!(d.rows.len(), 1);
        d.rows[0].name.input.clone()
    });
    enter(remaining, "tracking_code", cx);
    view.read_with(cx, |v, _| {
        let d = designer(v);
        let Some(Model::New(design)) = &d.model else {
            panic!("not a new table")
        };
        assert_eq!(design.columns[0].name, "tracking_code");
        assert!(
            d.preview_sql.contains("tracking_code"),
            "{:?}",
            d.preview_error
        );
    });
    click("designer-toggle-preview", cx);
    click("designer-tab-indexes", cx);
    click("designer-add-index", cx);
    view.read_with(cx, |v, _| {
        let d = designer(v);
        assert!(d.preview_collapsed && d.section == Section::Indexes);
        assert_eq!(d.index_rows.len(), 1);
    });
}

#[gpui::test]
fn er_column_type_can_be_chosen_with_mouse_or_keyboard_and_cancelled(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_diagram(Scope::Schema("main".into()), w, cx)
        })
    });
    cx.run_until_parked();
    click("er-new-table", cx);
    click("er-add-column", cx);
    let column_type = |cx: &VisualTestContext| {
        view.read_with(cx, |v, _| {
            v.doc().diagram().unwrap().snapshot().draft.tables[0].columns[1]
                .ty
                .clone()
        })
    };
    assert_eq!(column_type(cx), "INTEGER");
    click("er-column-type-1", cx);
    click("er-type-option-TEXT", cx);
    assert_eq!(column_type(cx), "TEXT");
    click("er-column-type-1", cx);
    cx.simulate_keystrokes("down escape");
    cx.run_until_parked();
    assert_eq!(column_type(cx), "TEXT");
    click("er-column-type-1", cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(column_type(cx), "REAL");
    click("er-column-type-1", cx);
    cx.simulate_input("varchar(120)");
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    click("er-type-option-varchar(120)", cx);
    assert_eq!(column_type(cx), "varchar(120)");
    click("er-column-type-1", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(column_type(cx), "varchar(120)");
}

#[gpui::test]
fn er_properties_retain_their_width_and_height_with_sql_open(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_diagram(Scope::Schema("main".into()), w, cx)
        })
    });
    cx.run_until_parked();
    click("er-new-table", cx);
    let before = cx.debug_bounds("er-sidebar").unwrap();
    assert!(cx.debug_bounds("er-column-name-0").unwrap().size.width > px(190.));
    click("er-sql-toggle", cx);
    for _ in 0..5 {
        click("er-add-column", cx);
    }
    let schema = cx.debug_bounds("er-schema-field").unwrap();
    let table = cx.debug_bounds("er-name-field").unwrap();
    assert!(schema.size.width >= px(80.) && table.size.width >= px(140.));
    assert_eq!(schema.origin.y, table.origin.y);
    assert_eq!(cx.debug_bounds("er-sidebar").unwrap().size, before.size);
    let last = cx.debug_bounds("er-column-name-5").unwrap();
    assert!(last.size.width > px(190.) && last.bottom() <= before.bottom());
    click("er-column-name-5", cx);
    cx.simulate_keystrokes("x");
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        let draft = v.doc().diagram().unwrap().snapshot().draft;
        assert!(draft.tables[0].columns[5].name.contains('x'));
    });
    assert!(cx.debug_bounds("er-add-column").unwrap().origin.y > table.origin.y);
}
