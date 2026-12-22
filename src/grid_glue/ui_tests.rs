use crate::{InputState, Page, Root, Source, Workspace, catalog};
use dbhero_engine::edit::{self, Action};
use dbhero_grid::editing::{Modal, choices};
use dbhero_grid::*;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_component::IndexPath;
use std::time::Duration;

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing control {id}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
}

fn setup<'a>(
    cx: &'a mut TestAppContext,
    table: &str,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    setup_source(cx, Source::demo(), table)
}

fn setup_source<'a>(
    cx: &'a mut TestAppContext,
    src: Source,
    table: &str,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(crate::init_components);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let catalog = catalog::Prepared::new(&src, src.catalog().unwrap());
        let view = cx.new(|cx| Workspace::new(src, catalog, Default::default(), false, w, cx));
        workspace = Some(view.clone());
        Root::new(view, w, cx)
    });
    cx.simulate_resize(size(px(1500.), px(900.)));
    let view = workspace.unwrap();
    if table.is_empty() {
        settle(cx);
        return (view, cx);
    }
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            let i = v.tables.iter().position(|t| t.name == table).unwrap();
            v.open_table(i, Some(Page::Data), w, cx);
        })
    });
    settle(cx);
    assert!(view.read_with(cx, |v, cx| v.editable_table(cx)));
    (view, cx)
}

fn set_input(input: &Entity<InputState>, value: &str, cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        input.update(cx, |s, cx| {
            s.focus(w, cx);
            s.set_value(value.to_owned(), w, cx);
        })
    });
    settle(cx);
}

#[gpui::test]
fn sql_server_plan_and_results_stay_in_the_same_console(cx: &mut TestAppContext) {
    use dbhero_grid::explain::{PlanState, mssql};
    let (view, cx) = setup(cx, "");
    let grid = view.read_with(cx, |s, _| s.doc().output.grid.clone());
    let xml = r#"<ShowPlanXML><QueryPlan><RelOp PhysicalOp="Index Seek" EstimateRows="4"/></QueryPlan></ShowPlanXML>"#;
    let parsed = mssql::parse(vec![xml.to_owned()], "SELECT 1".into()).unwrap();
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let panel = &mut s.doc_mut().output.plan;
            panel.state = PlanState::Ready(parsed);
            panel.visible = true;
            cx.notify();
        })
    });
    settle(cx);
    click("plan-operator-0", cx);
    click("show-result", cx);
    view.read_with(cx, |s, _| {
        assert_eq!(s.docs.len(), 1);
        assert!(s.doc().is_sql());
        assert!(!s.doc().output.plan.visible);
        assert!(std::sync::Arc::ptr_eq(&s.doc().output.grid, &grid));
    });
    click("show-plan", cx);
    view.read_with(cx, |s, _| {
        assert!(s.doc().output.plan.visible);
        assert_eq!(s.doc().output.plan.selected, Some(0));
        assert!(s.doc().session_status().is_none());
    });
}

#[gpui::test]
fn complete_mongo_document_opens_the_json_viewer(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "customers");
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            let grid = std::sync::Arc::make_mut(&mut v.doc_mut().output.grid);
            std::sync::Arc::make_mut(&mut grid.rows[0])[2] = dbhero_engine::Cell::new(
                r#"{"_id":17,"doc":{"flag":true}}"#,
                dbhero_engine::Kind::Document,
            );
            let idx = v.doc().table_index().unwrap();
            v.tables[idx].transactional = false;
            assert!(v.prefer_json(0, 2));
            v.open_json(0, 2, w, cx);
            assert!(v.doc().output.edits.json.is_some());
            assert!(v.doc().output.edits.buffer.is_none());
        })
    });
    settle(cx);
    cx.simulate_keystrokes("escape");
    settle(cx);
    view.read_with(cx, |v, _| assert!(!v.doc().output.pending_edits()));
}

#[gpui::test]
fn plus_in_empty_keyless_table_stages_and_retries_after_a_database_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keyless.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE sample(id INTEGER AS (length(sample)) STORED, sample JSON NOT NULL)",
    )
    .unwrap();
    let (view, cx) = setup_source(cx, Source::File(path), "sample");
    assert!(view.read_with(cx, |v, _| v.doc().output.grid.rows.is_empty()));
    click("row-new", cx);
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert_eq!(out.selected, Some((0, 1)));
        assert!(out.edits.modal.is_none());
        assert!(out.change(0).unwrap().values.is_empty());
    });
    click("row-remove", cx);
    settle(cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.grid.rows.is_empty()));
    cx.simulate_keystrokes("insert");
    settle(cx);
    click("review-edits", cx);
    settle(cx);
    view.read_with(cx, |v, _| {
        let Some(Modal::Review { preview, .. }) = &v.doc().output.edits.modal else {
            panic!("missing SQL review")
        };
        assert!(preview.text.contains("DEFAULT VALUES"));
    });
    click("edit-confirm", cx);
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        let message = &out.error.as_ref().unwrap().message;
        assert!(message.contains("NOT NULL"), "{message}");
        assert_eq!(out.change(0).unwrap().action, Action::Insert);
    });
    click("result-cell-0-1", cx);
    cx.simulate_keystrokes("f2");
    settle(cx);
    let input = view.read_with(cx, |v, cx| {
        v.doc()
            .output
            .edits
            .json
            .as_ref()
            .unwrap()
            .read(cx)
            .input
            .clone()
    });
    let value = r#"{"ok":true}"#;
    set_input(&input, value, cx);
    click("json-apply", cx);
    settle(cx);
    click("review-edits", cx);
    settle(cx);
    click("edit-confirm", cx);
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.error.is_none() && !out.pending_edits());
        assert_eq!(out.grid.rows[0][1], value);
        assert_eq!(out.grid.rows[0][0], "11");
    });
    click("result-cell-0-1", cx);
    click("row-remove", cx);
    settle(cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.doc().output.change(0).unwrap().action),
        Action::Delete
    );
    click("row-revert", cx);
    settle(cx);
    assert!(view.read_with(cx, |v, _| !v.doc().output.pending_edits()));
}

#[gpui::test]
fn json_tree_and_source_stage_into_one_cell(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "orders");
    click("result-cell-0-3", cx);
    cx.simulate_keystrokes("f2");
    settle(cx);
    let editor = view
        .read_with(cx, |v, _| v.doc().output.edits.json.clone())
        .expect("JSON editor");
    let (input, search) = editor.read_with(cx, |v, _| (v.input.clone(), v.search.clone()));
    set_input(&search, "sku", cx);
    click("json-node-6", cx);
    click("json-copy-path", cx);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "$.items[0].sku"
    );
    click("json-copy-sql", cx);
    assert!(
        cx.read_from_clipboard()
            .unwrap()
            .text()
            .unwrap()
            .contains("JSON_EXTRACT(\"details\", '$.items[0].sku')")
    );
    click("json-node-6", cx);
    cx.simulate_input("Box-42");
    settle(cx);
    assert!(input.read_with(cx, |v, _| v.value().contains(r#""sku":"Box-42""#)));
    set_input(&search, "", cx);
    click("json-format", cx);
    settle(cx);
    assert!(input.read_with(cx, |v, _| v.value().contains('\n')));
    click("json-compact", cx);
    settle(cx);
    assert!(!input.read_with(cx, |v, _| v.value().contains('\n')));
    let invalid = "{\n  \"🎈я\": ]}";
    set_input(&input, invalid, cx);
    click("json-goto-error", cx);
    assert_eq!(
        input.read_with(cx, |v, _| v.cursor()),
        invalid.find(']').unwrap()
    );
    click("json-apply", cx);
    assert!(
        view.read_with(cx, |v, _| v.doc().output.edits.json.is_some()
            && v.doc().output.change(0).is_none())
    );
    let updated = r#"{"ok":true,"id":1234567890123456789012345,"ok":false}"#;
    cx.update(|w, cx| input.update(cx, |v, cx| v.set_value(updated.to_owned(), w, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("secondary-enter");
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.edits.json.is_none());
        assert_eq!(out.change(0).unwrap().values[&3], updated);
        assert!(out.edits.buffer.as_ref().unwrap().original.rows[0][3].contains("delivery"));
    });
    cx.simulate_keystrokes("f2");
    settle(cx);
    click("json-null", cx);
    settle(cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.doc().output.grid.rows[0][3].kind),
        dbhero_engine::Kind::Null
    );
    cx.simulate_keystrokes("f2");
    settle(cx);
    let input = view.read_with(cx, |v, cx| {
        v.doc()
            .output
            .edits
            .json
            .as_ref()
            .unwrap()
            .read(cx)
            .input
            .clone()
    });
    set_input(&input, "null", cx);
    click("json-apply", cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.doc().output.grid.rows[0][3].clone()),
        dbhero_engine::Cell::new("null", dbhero_engine::Kind::Text)
    );
}

#[gpui::test]
fn json_form_keeps_other_inputs_and_cancel_discards_only_the_document(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "orders");
    cx.update(|w, cx| view.update(cx, |v, cx| v.edit_selected(true, w, cx)));
    settle(cx);
    let amount = view.read_with(cx, |v, _| {
        let Some(Modal::Form(form)) = &v.doc().output.edits.modal else {
            panic!()
        };
        form.fields[2].input.clone().unwrap()
    });
    set_input(&amount, "175", cx);
    click("expand-json-3", cx);
    settle(cx);
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert_eq!(amount.read_with(cx, |v, _| v.value().to_string()), "175");
    click("expand-json-3", cx);
    settle(cx);
    let input = view.read_with(cx, |v, cx| {
        v.doc()
            .output
            .edits
            .json
            .as_ref()
            .unwrap()
            .read(cx)
            .input
            .clone()
    });
    set_input(&input, r#"{"shipment":"paid"}"#, cx);
    click("json-apply", cx);
    settle(cx);
    cx.update(|w, cx| view.update(cx, |v, cx| v.stage_row(w, cx)));
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        let change = &out.edits.buffer.as_ref().unwrap().changes[0];
        assert_eq!(change.action, Action::Insert);
        assert_eq!(change.values[&2], "175");
        assert_eq!(change.values[&3], r#"{"shipment":"paid"}"#);
    });
}

#[gpui::test]
fn enum_uses_a_selector_in_the_grid_and_both_row_forms(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "customers");
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            let i = v.doc().table_index().unwrap();
            let field = &mut v.tables[i].fields[3];
            field.editor = edit::Editor::mysql("enum('Москва','Казань','NULL','','a,b')");
            field.defaulted = true;
        })
    });
    cx.update(|w, cx| view.update(cx, |v, cx| v.set_cell_null(0, 3, w, cx)));
    assert!(view.read_with(cx, |v, _| v.doc().output.change(0).is_none()));
    click("result-cell-0-3", cx);
    cx.simulate_keystrokes("f2");
    settle(cx);
    view.read_with(cx, |v, cx| {
        let out = &v.doc().output;
        assert!(out.edits.inline.is_none());
        assert!(out.edits.choice.as_ref().unwrap().state.read(cx).is_open());
        assert!(!v.json_available(0, 3));
    });
    cx.simulate_keystrokes("down enter");
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.edits.choice.is_none());
        assert_eq!(out.change(0).unwrap().values[&3], "Казань");
    });
    for insert in [false, true] {
        cx.update(|w, cx| view.update(cx, |v, cx| v.edit_selected(insert, w, cx)));
        settle(cx);
        let (choice, name) = view.read_with(cx, |v, _| {
            let Some(Modal::Form(form)) = &v.doc().output.edits.modal else {
                panic!("missing form")
            };
            assert!(form.fields[3].input.is_none());
            (
                form.fields[3].choice.clone().unwrap(),
                form.fields[1].input.clone().unwrap(),
            )
        });
        if insert {
            assert_eq!(
                choice.read_with(cx, |s, _| s.selected_value().copied()),
                Some(choices::Pick::Default)
            );
            set_input(&name, "Ada", cx);
        }
        let option = if insert { 5 } else { 3 };
        cx.update(|w, cx| {
            choice.update(cx, |s, cx| {
                s.set_selected_index(Some(IndexPath::new(option)), w, cx)
            })
        });
        cx.update(|w, cx| view.update(cx, |v, cx| v.stage_row(w, cx)));
        settle(cx);
        view.read_with(cx, |v, _| {
            let out = &v.doc().output;
            let row = if insert { out.grid.rows.len() - 1 } else { 0 };
            let cell = &out.change(row).unwrap().values[&3];
            assert_eq!(cell.kind, dbhero_engine::Kind::Text);
            assert_eq!(cell.text, if insert { "" } else { "NULL" });
        });
    }
}

#[gpui::test]
fn json_query_result_stays_read_only(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "");
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            let statement =
                dbhero_editor::Statement::plain("SELECT details FROM orders WHERE id=1".into());
            v.execute(v.active, vec![statement], false, w, cx);
        })
    });
    crate::run::wait_for_console(&view, cx);
    settle(cx);
    let original = view.read_with(cx, |v, _| v.doc().output.grid.clone());
    click("result-cell-0-0", cx);
    cx.simulate_keystrokes("f2");
    settle(cx);
    assert!(cx.debug_bounds("json-apply").is_none());
    assert!(cx.debug_bounds("json-null").is_none());
    click("json-format", cx);
    settle(cx);
    click("json-node-1", cx);
    click("json-copy-fragment", cx);
    assert!(
        cx.read_from_clipboard()
            .unwrap()
            .text()
            .unwrap()
            .contains("city")
    );
    cx.simulate_keystrokes("secondary-enter");
    settle(cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.edits.json.is_some()));
    cx.simulate_keystrokes("escape");
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.edits.json.is_none() && out.edits.buffer.is_none());
        assert!(std::sync::Arc::ptr_eq(&out.grid, &original));
    });
}

#[gpui::test]
fn enum_search_filters_but_never_accepts_arbitrary_text(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "customers");
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            let i = v.doc().table_index().unwrap();
            v.tables[i].fields[3].editor = edit::Editor::mysql(
                "enum('Москва','Казань','NULL','','a,b','First','bar','needle','item','end')",
            );
        })
    });
    click("result-cell-0-3", cx);
    cx.simulate_keystrokes("f2");
    settle(cx);
    cx.simulate_input("zzz");
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    if view.read_with(cx, |v, _| v.doc().output.edits.choice.is_some()) {
        cx.simulate_keystrokes("escape");
    }
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.edits.choice.is_none() && out.change(0).is_none());
        assert_eq!(out.selected, Some((0, 3)));
    });
    cx.update(|w, cx| assert!(view.read(cx).doc().output.grid_focus.is_focused(w)));
    cx.simulate_keystrokes("f2");
    settle(cx);
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.edits.choice.is_none()));
    cx.simulate_keystrokes("f2");
    settle(cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.edits.choice.is_some()));
    cx.simulate_input("need");
    settle(cx);
    cx.simulate_keystrokes("down enter");
    settle(cx);
    view.read_with(cx, |v, _| {
        let out = &v.doc().output;
        assert!(out.edits.choice.is_none());
        assert_eq!(out.change(0).unwrap().values[&3], "needle");
    });
}

#[gpui::test]
fn nullable_text_can_opt_in_to_json_without_taking_over_other_types(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, "customers");
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            let i = v.doc().table_index().unwrap();
            v.tables[i].fields[3].ty = "text[]".into();
            assert!(!v.json_available(0, 3));
            assert!(v.json_available(0, 2));
            assert!(!v.prefer_json(0, 2));
            v.set_cell_null(0, 2, w, cx);
            assert!(v.json_available(0, 2));
            v.open_json(0, 2, w, cx);
        })
    });
    settle(cx);
    let input = view.read_with(cx, |v, cx| {
        v.doc()
            .output
            .edits
            .json
            .as_ref()
            .unwrap()
            .read(cx)
            .input
            .clone()
    });
    let json = r#"{"contact":"anna@example.com"}"#;
    set_input(&input, json, cx);
    click("json-apply", cx);
    view.read_with(cx, |v, _| {
        assert!(v.prefer_json(0, 2));
        let out = &v.doc().output;
        assert_eq!(out.change(0).unwrap().values[&2], json);
        assert_eq!(
            out.edits.buffer.as_ref().unwrap().original.rows[0][2],
            "anna@example.com"
        );
    });
}
