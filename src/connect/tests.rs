use super::{Form, Manager, Port, Root, Source, Tls};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

fn setup(cx: &mut TestAppContext) -> (Entity<Manager>, &mut VisualTestContext) {
    cx.update(crate::init_components);
    let mut manager = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Manager {
            form: Form::new(w, cx),
            profiles: vec![],
            busy: false,
            light: false,
            editing: None,
            remember: false,
        });
        manager = Some(view.clone());
        Root::new(view, w, cx)
    });
    cx.simulate_resize(size(px(1160.), px(900.)));
    cx.run_until_parked();
    (manager.unwrap(), cx)
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let area = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing control {id}"));
    cx.simulate_click(area.center(), Modifiers::none());
    cx.run_until_parked();
}

fn draft(view: &Entity<Manager>, cx: &mut VisualTestContext) -> Source {
    view.read_with(cx, |v, cx| {
        let (p, s) = v.form.draft(cx).unwrap().unwrap();
        p.prepare(&s).unwrap()
    })
}

#[gpui::test]
fn mongo_uses_direct_endpoint_and_auth_source(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-5", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.dialect(), crate::editor::Dialect::Mongo);
    assert_eq!(src.endpoint(), "localhost:27017");
    assert_eq!(src.label(), "test");
    assert!(
        matches!(src,Source::Driver(p) if p.auth_source=="admin" && p.options.tls==Tls::VerifyFull)
    );
    click("connection-tab-1", cx);
    click("connection-tls-disable", cx);
    assert!(
        matches!(draft(&manager,cx),Source::Driver(p) if p.options.tls==Tls::Disable && p.options.port==27017)
    );
}

#[gpui::test]
fn cassandra_keyspace_and_tls(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-9", cx);
    let driver = draft(&manager, cx);
    assert_eq!(driver.dialect(), crate::editor::Dialect::Cassandra);
    assert_eq!(driver.label(), "system");
    assert_eq!(driver.endpoint(), "localhost:9042");
    click("connection-tab-1", cx);
    click("connection-tls-disable", cx);
    assert!(
        matches!(draft(&manager,cx),Source::Driver(p) if p.options.tls==Tls::Disable && p.options.port==9042)
    );
}

#[gpui::test]
fn clickhouse_uses_https_and_preserves_a_custom_port(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-8", cx);
    let ch = draft(&manager, cx);
    assert_eq!(ch.dialect(), crate::editor::Dialect::ClickHouse);
    assert_eq!(ch.endpoint(), "localhost:8443");
    assert_eq!(ch.label(), "default");
    click("connection-tab-1", cx);
    click("connection-tls-disable", cx);
    assert_eq!(draft(&manager, cx).endpoint(), "localhost:8123");
    cx.update(|w, cx| {
        manager.update(cx, |v, cx| {
            v.form
                .field(Port)
                .update(cx, |field, cx| field.set_value("28123", w, cx));
        })
    });
    click("connection-tls-verify-full", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.endpoint(), "localhost:28123");
    assert!(matches!(src, Source::Driver(p) if p.options.tls == Tls::VerifyFull));
}
