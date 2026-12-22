use super::{
    Camera, Graph, Hit, Rect, SavedDiagram, Scene, Scope, TableId, edge_label,
    model::join_sql,
    model::{Column, Edge, Node},
};
use dbhero_editor::Dialect;
use std::sync::Arc;

fn fixture() -> Arc<Graph> {
    let column = |name: &str, primary| Column {
        name: name.into(),
        ty: "int".into(),
        primary,
        nullable: false,
    };
    let mut fields = (0..35)
        .map(|i| column(&format!("field_{i}"), false))
        .collect::<Vec<_>>();
    fields.extend([column("tenant", true), column("parent_id", false)]);
    Arc::new(Graph {
        nodes: vec![
            Node {
                id: TableId::new("app", "items"),
                columns: fields,
            },
            Node {
                id: TableId::new("archive", "items"),
                columns: vec![column("tenant", true), column("id", true)],
            },
            Node {
                id: TableId::new("app", "Склад"),
                columns: vec![column("Заказ", false)],
            },
        ],
        edges: vec![Edge {
            name: "items_parent".into(),
            from: 0,
            to: 1,
            columns: vec![
                ("tenant".into(), "tenant".into()),
                ("parent_id".into(), "id".into()),
            ],
            optional: false,
            unique: false,
        }],
        truncated: false,
    })
}

#[test]
fn diagram_search_and_column_hits_use_real_indices() {
    let scene = Scene::new(fixture(), &SavedDiagram::default());
    assert_eq!(scene.find("ITEMS"), [Hit::Table(0), Hit::Table(1)]);
    assert_eq!(scene.find("APP.ITEMS"), [Hit::Table(0)]);
    assert_eq!(scene.find("archive.items.ID"), [Hit::Column(1, 1)]);
    assert_eq!(scene.find("заказ"), [Hit::Column(2, 0)]);
    assert_eq!(scene.find("Field_31"), [Hit::Column(0, 31)]);
    assert_eq!(scene.find("id")[0], Hit::Column(1, 1));
    assert!(scene.find("").is_empty());
    let card = &scene.cards[0];
    assert_eq!(card.hidden, 25);
    for column in [35, 36] {
        assert!(card.visible.contains(&column));
        let r = scene.nodes[0];
        let hit = Hit::Column(0, column);
        assert_eq!(
            scene.hit((r.x + 72., r.y + card.row_y(Some(column))), 1.),
            Some(hit)
        );
        assert!(scene.matches_edge(0, hit));
    }
    assert!(scene.matches_edge(0, Hit::Column(1, 1)));
    assert!(!scene.matches_edge(0, Hit::Column(0, 0)));
    let wire = &scene.wires[0];
    assert!(wire.windows(2).any(
        |p| scene.hit(((p[0].0 + p[1].0) / 2., (p[0].1 + p[1].1) / 2.), 1.) == Some(Hit::Edge(0))
    ));
}

#[test]
fn renamed_table_retains_its_diagram_scope_position_and_expansion() {
    let before = TableId::new("app", "items");
    let after = TableId::new("app", "stock");
    let other = TableId::new("archive", "items");
    let mut state = SavedDiagram {
        scope: Scope::Table(before.clone()),
        positions: vec![(other.clone(), (1., 2.)), (before.clone(), (3., 4.))],
        expanded: vec![before.clone(), other.clone()],
        ..Default::default()
    };
    state.rename_table(&before, &after);
    assert_eq!(state.scope, Scope::Table(after.clone()));
    assert_eq!(
        state.positions,
        [(other.clone(), (1., 2.)), (after.clone(), (3., 4.))]
    );
    assert_eq!(state.expanded, [after, other]);
    assert_eq!(state.title(), "ER · app.stock");
}

#[test]
fn manual_positions_survive_restore_filter_and_refresh_without_covering_new_tables() {
    let g = fixture();
    let state = SavedDiagram {
        scope: Scope::Table(g.nodes[0].id.clone()),
        positions: vec![
            (g.nodes[1].id.clone(), (-321.25, 44.)),
            (g.nodes[0].id.clone(), (200.5, -115.)),
        ],
        keys_only: true,
        ..Default::default()
    };
    let json = serde_json::to_string(&state).unwrap();
    assert!(!json.contains("parent_id") && !json.contains("items_parent"));
    let mut loaded: SavedDiagram = serde_json::from_str(&json).unwrap();
    let scene = Scene::new(g.clone(), &loaded);
    assert_eq!(scene.cards[0].visible, [35, 36]);
    assert!(scene.cards[2].visible.is_empty());
    let r = scene.nodes[2];
    assert_eq!(
        scene.hit((r.x + 42., r.y + r.h - 14.), 1.),
        Some(Hit::More(2))
    );
    loaded.keys_only = false;
    loaded.expanded.push(g.nodes[0].id.clone());
    let mut scene = Scene::new(g, &loaded);
    assert_eq!(scene.cards[0].visible.len(), 37);
    assert_eq!(scene.nodes[0].x, 200.5);
    assert_eq!(scene.nodes[1].x, -321.25);
    let anchor = scene.nodes[1];
    scene.drag(0, (anchor.x + 1., anchor.y - 4.));
    scene.finish_drag(0);
    assert_eq!(scene.nodes[1], anchor);
    for (i, &r) in scene.nodes.iter().enumerate() {
        assert!(scene.nodes[i + 1..].iter().all(|other| !other.overlaps(r)));
        assert!(scene.world.contains(r.center()));
    }
    assert!(
        scene
            .wires
            .iter()
            .flatten()
            .all(|&p| scene.world.contains(p))
    );
}

#[test]
fn zoom_at_pointer_preserves_anchor_across_resize_and_fit() {
    let world = Rect {
        x: -300.,
        y: -250.,
        w: 1470.,
        h: 670.,
    };
    let mut cam = Camera::default();
    cam.resize((273., 80.), (840., 730.), world);
    assert!(cam.area().contains((world.x, world.y)));
    assert!(cam.area().contains((world.x + world.w, world.y + world.h)));
    let anchor = (510.5, 205.125);
    let point = cam.world(anchor);
    for factor in [1.2, 0.2, 10., 0.6] {
        cam.scale_at(factor, Some(anchor));
        let (x, y) = cam.screen(point);
        assert!((x - anchor.0).abs() < 0.001 && (y - anchor.1).abs() < 0.001);
    }
    let center = cam.center;
    cam.resize((100., 60.), (500., 780.), world);
    assert_eq!(cam.center, center);
}

#[test]
fn navigation_brings_both_columns_back_into_the_viewport() {
    let scene = Scene::new(fixture(), &SavedDiagram::default());
    let mut cam = Camera::default();
    cam.resize((150., 90.), (680., 520.), scene.world);
    cam.auto_fit = false;
    cam.zoom = 2.;
    cam.center = (-900., -300.);
    cam.reveal_link(&scene, 0);
    assert!(scene.wires[0].iter().all(|&pt| cam.area().contains(pt)));
    let pos = cam.center;
    cam.reveal_link(&scene, 0);
    assert_eq!(cam.center, pos);
}

#[test]
fn joins_use_the_active_dialect_and_every_on_column() {
    let g = fixture();
    let edge = &g.edges[0];
    for (dialect, relation) in [
        (Dialect::Pg, r#""archive"."items""#),
        (Dialect::Sqlite, r#""archive"."items""#),
        (Dialect::Ms, "[archive].[items]"),
        (Dialect::Mysql, "`archive`.`items`"),
        (Dialect::Maria, "`archive`.`items`"),
    ] {
        let sql = join_sql(dialect, &g, edge, true);
        assert!(sql.contains(&format!("JOIN {relation} AS parent_row")));
        assert!(sql.contains("\n AND ") && sql.contains("parent_id") && !sql.contains("LEFT JOIN"));
        assert!(join_sql(dialect, &g, edge, false).contains(relation));
    }
    let label = edge_label(&g, edge);
    assert!(label.contains("0..* → 1") && label.contains("tenant, parent_id"));
}

#[test]
fn optional_self_join_with_quoted_names_executes_in_sqlite() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        r#"CREATE TABLE "group" ("key" INT PRIMARY KEY, "up""id" INT REFERENCES "group"("key"));
        INSERT INTO "group" VALUES (1,NULL),(2,1);"#,
    )
    .unwrap();
    let edge = Edge {
        from: 0,
        to: 0,
        optional: true,
        columns: vec![("up\"id".into(), "key".into())],
        ..Edge::default()
    };
    let graph = Graph {
        nodes: vec![Node {
            id: TableId::new("main", "group"),
            columns: vec![],
        }],
        ..Graph::default()
    };
    let sql = join_sql(Dialect::Sqlite, &graph, &edge, true);
    let mut stmt = db.prepare(&sql).unwrap();
    let mut rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(2)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    rows.sort();
    assert_eq!(rows, [(1, None), (2, Some(1))]);
}

fn draft_saved(pos: Option<(f32, f32)>) -> SavedDiagram {
    use super::draft::{Draft, DraftColumn, DraftLink, DraftTable, NodeRef};
    let column = |name: &str, primary, not_null| DraftColumn {
        name: name.into(),
        ty: "int".into(),
        primary,
        not_null,
        ..Default::default()
    };
    SavedDiagram {
        draft: Draft {
            tables: vec![DraftTable {
                id: 1,
                schema: "app".into(),
                name: "orders".into(),
                columns: vec![column("id", true, true), column("item_id", false, false)],
                pos,
            }],
            links: vec![DraftLink {
                id: 2,
                from: NodeRef::Draft(1),
                from_column: "item_id".into(),
                to: NodeRef::Catalog(TableId::new("app", "items")),
                to_column: "tenant".into(),
                on_delete: String::new(),
            }],
            next_id: 2,
        },
        ..Default::default()
    }
}

#[test]
fn draft_tables_and_links_are_merged_into_the_scene() {
    let scene = Scene::new(fixture(), &draft_saved(Some((1500., 900.))));
    assert_eq!(scene.catalog_nodes, 3);
    assert_eq!(scene.graph.nodes.len(), 4);
    assert_eq!(scene.graph.edges.len(), 2);
    assert!(scene.cards[3].draft && scene.cards[3].visible == [0, 1]);
    assert!(!scene.cards[0].draft);
    assert_eq!(scene.draft_index(3), Some(0));
    assert_eq!(scene.draft_index(0), None);
    assert!(scene.is_draft(3) && !scene.is_draft(2));
    assert_eq!(scene.link_index(0), None);
    assert_eq!(scene.link_index(1), Some(0));
    assert_eq!(scene.link_index(2), None);
    let edge = &scene.graph.edges[1];
    assert_eq!((edge.from, edge.to), (3, 0));
    assert_eq!(edge.columns, [("item_id".into(), "tenant".into())]);
    assert!(edge.optional);
    assert_eq!(scene.catalog.edges.len(), 1);
    assert_eq!((scene.nodes[3].x, scene.nodes[3].y), (1500., 900.));
    assert_eq!(scene.find("orders"), [Hit::Table(3)]);
    assert_eq!(scene.find("APP.ORDERS.ITEM_ID"), [Hit::Column(3, 1)]);
    let row = scene.cards[3].row_y(Some(1));
    let r = scene.nodes[3];
    assert_eq!(
        scene.hit((r.x + 72., r.y + row), 1.),
        Some(Hit::Column(3, 1))
    );
}

#[test]
fn draft_tables_without_a_position_are_placed_clear_of_other_cards() {
    let scene = Scene::new(fixture(), &draft_saved(None));
    let r = scene.nodes[3];
    for (i, other) in scene.nodes.iter().enumerate() {
        if i != 3 {
            assert!(!other.overlaps(r), "draft overlaps card {i}");
        }
    }
    assert!(scene.world.contains(r.center()));
    assert!(scene.world.x <= 1500. || scene.world.y <= 900.);
}
