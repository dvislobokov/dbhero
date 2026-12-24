use super::{Database, File, Manager, Port, Profile, Root, Settings, Source, Tls, User};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

fn setup(cx: &mut TestAppContext) -> (Entity<Manager>, &mut VisualTestContext) {
    let (manager, cx) = window_with_profiles(cx, Vec::new());
    assert!(cx.debug_bounds("driver-2").is_some());
    assert!(cx.debug_bounds("connection-profile-0").is_none());
    (manager, cx)
}

fn window_with_profiles(
    cx: &mut TestAppContext,
    profiles: Vec<Profile>,
) -> (Entity<Manager>, &mut VisualTestContext) {
    cx.update(crate::init_components);
    let mut manager = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| {
            Manager::new(
                profiles,
                Default::default(),
                Default::default(),
                false,
                w,
                cx,
            )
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

fn with_saved_profile(cx: &mut TestAppContext) -> (Entity<Manager>, &mut VisualTestContext) {
    let (manager, cx) = window_with_profiles(
        cx,
        vec![Profile::new(
            "Orders".into(),
            Settings::Sqlite {
                file: "orders.sqlite".into(),
            },
        )],
    );
    assert!(cx.debug_bounds("driver-2").is_none());
    assert!(cx.debug_bounds("connection-profile-0").is_some());
    (manager, cx)
}

#[gpui::test]
fn new_connection_only_shows_drivers(cx: &mut TestAppContext) {
    let (manager, cx) = with_saved_profile(cx);
    click("connection-create", cx);
    click("driver-1", cx);
    manager.read_with(cx, |m, _| {
        assert!(m.profiles.is_empty());
        assert!(m.editing.is_none());
        assert_eq!(m.form.driver, 1);
    });
}

#[gpui::test]
fn saved_picker_opens_only_the_chosen_profile(cx: &mut TestAppContext) {
    let (manager, cx) = with_saved_profile(cx);
    click("connection-profile-0", cx);
    assert!(cx.debug_bounds("driver-1").is_some());
    manager.read_with(cx, |m, _| {
        assert_eq!(m.editing, Some(m.profiles[0].id));
        assert_eq!(m.form.driver, 1);
    });
    click("driver-2", cx);
    manager.read_with(cx, |m, _| {
        assert!(m.profiles.is_empty());
        assert!(m.editing.is_none());
    });
}

#[gpui::test]
fn redis_acl_database_and_tls(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-7", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.dialect(), dbhero_editor::Dialect::Redis);
    assert_eq!(src.endpoint(), "localhost:6379");
    assert_eq!(src.label(), "0");
    assert!(matches!(src,Source::Driver(p) if p.options.tls==Tls::VerifyFull));
    click("connection-tab-1", cx);
    click("connection-tls-disable", cx);
    assert!(
        matches!(draft(&manager,cx),Source::Driver(p) if p.options.tls==Tls::Disable && p.options.port==6379)
    );
}

#[gpui::test]
fn mongo_uses_direct_endpoint_and_auth_source(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-5", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.dialect(), dbhero_editor::Dialect::Mongo);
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
    assert_eq!(driver.dialect(), dbhero_editor::Dialect::Cassandra);
    assert_eq!(driver.label(), "system");
    assert_eq!(driver.endpoint(), "localhost:9042");
    click("connection-tab-1", cx);
    click("connection-tls-disable", cx);
    assert!(
        matches!(draft(&manager,cx),Source::Driver(p) if p.options.tls==Tls::Disable && p.options.port==9042)
    );
}

#[gpui::test]
fn compatible_presets_fill_defaults(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("preset-cockroachdb", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.dialect(), dbhero_editor::Dialect::Pg);
    assert_eq!(src.endpoint(), "localhost:26257");
    manager.read_with(cx, |m, cx| {
        let value = |key| m.form.field(key).read(cx).value().to_string();
        assert_eq!(m.form.driver, 2);
        assert_eq!(m.form.preset, Some(0));
        assert_eq!(m.form.title(), "CockroachDB");
        assert_eq!(value(Port), "26257");
        assert_eq!(value(Database), "defaultdb");
        assert_eq!(value(User), "root");
    });
    click("driver-2", cx);
    manager.read_with(cx, |m, cx| {
        assert!(m.form.preset.is_none());
        assert_eq!(m.form.field(Port).read(cx).value().to_string(), "5432");
    });
    click("preset-greenplum", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.endpoint(), "localhost:5432");
    manager.read_with(cx, |m, cx| {
        let value = |key| m.form.field(key).read(cx).value().to_string();
        assert_eq!(m.form.driver, 2);
        assert_eq!(m.form.preset, Some(2));
        assert_eq!(m.form.title(), "Greenplum");
        assert_eq!(value(Port), "5432");
        assert_eq!(value(Database), "postgres");
        assert_eq!(value(User), "gpadmin");
    });
    click("preset-tidb", cx);
    let src = draft(&manager, cx);
    assert_eq!(src.endpoint(), "localhost:4000");
    assert_eq!(src.label(), "test");
    manager.read_with(cx, |m, _| {
        assert_eq!(m.form.driver, 3);
        assert_eq!(m.form.preset, Some(3));
    });
    click("preset-scylladb", cx);
    assert_eq!(draft(&manager, cx).endpoint(), "localhost:9042");
    manager.read_with(cx, |m, cx| {
        assert_eq!(m.form.driver, 9);
        assert_eq!(m.form.preset, Some(4));
        let (profile, _) = m.form.draft(cx).unwrap().unwrap();
        assert_eq!(profile.preset.as_deref(), Some("scylladb"));
    });
    // The last presets can be laid out below the scroll viewport. Scroll
    // from a visible row before using the lower rows' hit-test bounds.
    let position = cx.debug_bounds("preset-scylladb").unwrap().center();
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-500.))),
        ..Default::default()
    });
    cx.run_until_parked();
    click("preset-documentdb", cx);
    assert_eq!(draft(&manager, cx).endpoint(), "localhost:27017");
    manager.read_with(cx, |m, cx| {
        let value = |key| m.form.field(key).read(cx).value().to_string();
        assert_eq!(m.form.driver, 5);
        assert_eq!(m.form.preset, Some(6));
        assert_eq!(m.form.title(), "Amazon DocumentDB");
        assert_eq!(value(Database), "admin");
    });
    click("preset-yugabytedb", cx);
    assert_eq!(draft(&manager, cx).endpoint(), "localhost:5433");
    manager.read_with(cx, |m, cx| {
        let value = |key| m.form.field(key).read(cx).value().to_string();
        assert_eq!(m.form.driver, 2);
        assert_eq!(m.form.preset, Some(8));
        assert_eq!(m.form.title(), "YugabyteDB");
        assert_eq!(value(Port), "5433");
        assert_eq!(value(Database), "yugabyte");
        assert_eq!(value(User), "yugabyte");
    });
}

#[gpui::test]
fn clickhouse_uses_https_and_preserves_a_custom_port(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-8", cx);
    let ch = draft(&manager, cx);
    assert_eq!(ch.dialect(), dbhero_editor::Dialect::ClickHouse);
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

#[gpui::test]
fn duckdb_is_a_file_profile(cx: &mut TestAppContext) {
    let (manager, cx) = setup(cx);
    click("driver-10", cx);
    manager.read_with(cx, |m, cx| {
        assert_eq!(m.form.driver, 10);
        assert_eq!(m.form.title(), "DuckDB");
        assert!(m.form.draft(cx).is_err());
    });
    cx.update(|w, cx| {
        manager.update(cx, |v, cx| {
            v.form.field(File).update(cx, |field, cx| {
                field.set_value("data/analytics.duckdb", w, cx)
            });
        })
    });
    manager.read_with(cx, |m, cx| {
        let (profile, secrets) = m.form.draft(cx).unwrap().unwrap();
        assert_eq!(profile.name, "analytics.duckdb");
        assert_eq!(profile.driver(), 10);
        assert!(
            matches!(&profile.settings, Settings::Duckdb { file } if file.ends_with("analytics.duckdb"))
        );
        let src = profile.prepare(&secrets).unwrap();
        assert!(matches!(src, Source::DuckDb(_)));
        assert_eq!(src.dialect(), dbhero_editor::Dialect::DuckDb);
    });
}

#[gpui::test]
fn saved_duckdb_profile_fills_the_file_form(cx: &mut TestAppContext) {
    let (manager, cx) = window_with_profiles(
        cx,
        vec![Profile::new(
            "Analytics".into(),
            Settings::Duckdb {
                file: "a.duckdb".into(),
            },
        )],
    );
    click("connection-profile-0", cx);
    manager.read_with(cx, |m, cx| {
        assert_eq!(m.form.driver, 10);
        assert_eq!(m.form.field(File).read(cx).value().to_string(), "a.duckdb");
    });
}
