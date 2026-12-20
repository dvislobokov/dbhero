use crate::{Root, Source, Workspace, catalog};
use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext, px, size};

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn pin_page_switch_and_unpin_across_executions(cx: &mut TestAppContext) {
    cx.update(crate::init_components);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let source = Source::demo();
        let catalog = catalog::Prepared::new(&source, source.catalog().unwrap());
        let view = cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
        workspace = Some(view.clone());
        Root::new(view, w, cx)
    });
    cx.simulate_resize(size(px(1500.), px(900.)));
    cx.run_until_parked();
    let view = workspace.unwrap();
    let execute = |sql: &str, cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                let read = dbhero_engine::Read {
                    limit: 3,
                    ..sql.into()
                };
                v.execute(
                    v.active,
                    vec![dbhero_editor::Statement::plain(read)],
                    false,
                    w,
                    cx,
                );
            })
        });
        crate::run::wait_for_console(&view, cx);
    };
    execute("SELECT id FROM orders ORDER BY id", cx);
    click("pin-result-0", cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.sets[0].pinned));
    execute("SELECT 999", cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.doc().output.sets.len(), 2);
        assert_eq!(v.doc().output.grid.rows[0][0], "999");
    });
    click("result-0", cx);
    cx.update(|w, cx| view.update(cx, |v, cx| v.page_to(3, 3, w, cx)));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert!(v.doc().output.sets[0].pinned);
        assert_eq!(v.doc().output.grid.rows[0][0], "4");
    });
    execute("SELECT 123", cx);
    click("result-0", cx);
    assert!(view.read_with(cx, |v, _| v.doc().output.grid.rows[0][0] == "4"));
    click("pin-result-0", cx);
    execute("SELECT 456", cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.doc().output.sets.len(), 1);
        assert_eq!(v.doc().output.grid.rows[0][0], "456");
    });
}
