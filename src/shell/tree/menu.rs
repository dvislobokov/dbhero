use super::*;
use crate::{Document, Source, admin::Request};
use dbhero_core::i18n as tr;
use dbhero_editor::DefinitionHost;
use dbhero_engine::access::Target;

#[derive(Clone, Copy)]
enum Action {
    Activate,
    OpenHit,
    CreateTable,
    ModifyTable,
    DesignTable,
    NewTableDesigner,
    Models,
    Generate,
    CreateSchema,
    ManageRoles,
    Privileges,
    Diagram,
    Monitor,
    Toggle,
    New,
    UseSchema,
    Insert,
    Definition,
    Connections,
    Close,
    RemoveConnection,
    Reload,
    Data,
    Structure,
    Ddl,
    Script(bool),
    RefreshTable,
    ReloadGroup,
}

// MySQL and MariaDB flatten the schema into the database row. SQLite also
// exposes the action on the file itself, including when it has no tables.
fn table_schema(node: Node, v: &Workspace) -> Option<&str> {
    let dialect = v.source.dialect();
    let target = match node {
        Root if dialect == dbhero_editor::Dialect::Sqlite => "main",
        Database if dialect.mysql() => v.catalog.namespace.database.as_str(),
        Schema(i) => &v.catalog.schemas.get(i)?.0,
        Folder(i, _) => {
            let table = v.tables.get(i)?;
            if !matches!(table.relation, "Tables" | "Partitioned tables") {
                return None;
            }
            &table.schema
        }
        _ => return None,
    };
    dbhero_engine::create::supports(dialect, target).then_some(target)
}

// Tables whose columns can become source-code models, with a dialog title.
fn model_scope(node: Node, v: &Workspace) -> Option<(String, Vec<usize>)> {
    use dbhero_editor::Dialect;
    let dialect = v.source.dialect();
    if matches!(dialect, Dialect::Mongo | Dialect::Redis) {
        return None;
    }
    let all = |keep: &dyn Fn(&dbhero_engine::Table) -> bool| -> Vec<usize> {
        (0..v.tables.len())
            .filter(|&i| keep(&v.tables[i]))
            .collect()
    };
    let (title, tables) = match node {
        Table(i) => {
            let t = v.tables.get(i)?;
            (format!("{}.{}", t.schema, t.name), vec![i])
        }
        Schema(i) => {
            let schema = v.catalog.schemas.get(i)?.0.clone();
            let tables = all(&|t| t.schema == schema);
            (schema, tables)
        }
        Database | Root
            if dialect.flat_schema() || matches!(dialect, Dialect::Sqlite | Dialect::DuckDb) =>
        {
            (v.source.label(), all(&|_| true))
        }
        _ => return None,
    };
    (!tables.is_empty()).then_some((title, tables))
}

fn privilege_target(node: Node, v: &Workspace) -> Option<Target> {
    let d = v.source.dialect();
    if !dbhero_engine::access::supports(d) {
        return None;
    }
    match node {
        Database if d.mysql() => Some(Target::Schema(v.catalog.namespace.database.clone())),
        Schema(i) => Some(Target::Schema(v.catalog.schemas.get(i)?.0.clone())),
        Table(i) => {
            let t = v.tables.get(i)?;
            Some(Target::Table {
                schema: t.schema.clone(),
                name: t.name.clone(),
                view: t.view,
            })
        }
        _ => None,
    }
}

fn alter_target(node: Node, v: &Workspace) -> Option<Request> {
    let (Table(i) | Group(i, _) | Member(i, ..)) = node else {
        return None;
    };
    let table = v.tables.get(i)?;
    if table.view
        || table.relation != "Tables"
        || !dbhero_engine::create::supports(v.source.dialect(), &table.schema)
    {
        return None;
    }
    if let Group(_, g) | Member(_, g, ..) = node
        && !matches!(
            table.groups.get(g)?.title,
            dbhero_engine::COL | dbhero_engine::IDX
        )
    {
        return None;
    }
    Some(Request::Table(
        dbhero_engine::diagram::TableId::new(&table.schema, &table.name),
        node.member(table),
    ))
}

fn diagram_scope(node: Node, v: &Workspace) -> Option<dbhero_engine::diagram::Scope> {
    use dbhero_engine::diagram::{Scope as DiagramScope, TableId};
    if v.source.dialect() == dbhero_editor::Dialect::Redis {
        return None;
    }
    match node {
        Root | Database | Sibling(_) => Some(DiagramScope::Database),
        Schema(i) => Some(DiagramScope::Schema(v.catalog.schemas.get(i)?.0.clone())),
        Folder(i, _) if !v.tables.get(i)?.view => {
            Some(DiagramScope::Schema(v.tables[i].schema.clone()))
        }
        Table(i) | Group(i, _) | Member(i, ..) if !v.tables.get(i)?.view => {
            let t = &v.tables[i];
            if let Group(_, g) | Member(_, g, ..) = node
                && !matches!(
                    t.groups.get(g)?.title,
                    dbhero_engine::KEY | dbhero_engine::FK | dbhero_engine::REFS
                )
            {
                return None;
            }
            Some(DiagramScope::Table(TableId::new(&t.schema, &t.name)))
        }
        _ => None,
    }
}

impl Shell {
    pub(super) fn tree_menu(
        &self,
        s: usize,
        node: Node,
        open: Option<bool>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let shell = cx.weak_entity();
        let workspace = self.sessions[s].view.downgrade();
        let revision = self.sessions[s].view.read(cx).catalog.revision;
        let self_active = s == self.active;
        let removable = self.sessions[s].profile.is_some();
        let searching = !self.tree.query.is_empty();
        move |mut menu, _, cx| {
            let Some(view) = workspace.upgrade() else {
                return menu;
            };
            let v = view.read(cx);
            if v.catalog.revision != revision {
                return menu;
            }
            // Resolve table matches lazily, only when opening a context menu.
            let node = if let Hit(i) = node
                && let Some(hit) = v.catalog.hit(i)
                && matches!(
                    hit.kind,
                    dbhero_engine::search::Kind::Table | dbhero_engine::search::Kind::View
                )
                && let Some(table) = hit.table_index(&v.tables)
            {
                Table(table)
            } else {
                node
            };
            let item = |title: &'static str, action: Action| {
                let shell = shell.clone();
                let id = view.entity_id();
                let expected = if let Hit(i) = node {
                    v.catalog.hit(i).cloned()
                } else {
                    None
                };
                PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = shell.update(cx, |s, cx| {
                        let Some(i) = s.sessions.iter().position(|v| v.view.entity_id() == id)
                        else {
                            return;
                        };
                        let catalog = &s.sessions[i].view.read(cx).catalog;
                        if let Hit(index) = node
                            && catalog.hit(index) != expected.as_ref()
                        {
                            return;
                        }
                        if catalog.revision == revision {
                            s.object_action(i, node, action, w, cx);
                        }
                    });
                })
            };
            let copy = |title: &'static str, value: String| {
                PopupMenuItem::new(title).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
                })
            };
            let sql = |title: &'static str, name: String, text: String| {
                let shell = shell.clone();
                let id = view.entity_id();
                PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = shell.update(cx, |s, cx| {
                        let Some(i) = s.sessions.iter().position(|v| v.view.entity_id() == id)
                        else {
                            return;
                        };
                        if s.sessions[i].view.read(cx).catalog.revision != revision {
                            return;
                        }
                        s.select(i, w, cx);
                        s.sessions[i].view.update(cx, |v, cx| {
                            let mut doc = Document::console(
                                v.allocate_id(),
                                name.clone(),
                                text.clone(),
                                v.source.dialect(),
                                w,
                                cx,
                            );
                            if v.source.pg() {
                                doc.sql_mut().unwrap().schema = match node {
                                    Schema(i) => Some(v.catalog.schemas[i].0.clone()),
                                    Table(i) | Group(i, _) | Member(i, ..) => {
                                        Some(v.tables[i].schema.clone())
                                    }
                                    _ => None,
                                };
                            }
                            v.add_doc(doc, w, cx);
                        })
                    });
                })
            };
            use self::Action::*;
            if table_schema(node, v).is_some() {
                menu = menu.item(item(crate::designer::messages::create(), CreateTable));
                menu = menu.item(item(tr::designer_create_table(), NewTableDesigner));
            }
            if !matches!(node, Table(_)) && model_scope(node, v).is_some() {
                menu = menu.item(item(tr::export_models_menu(), Models));
            }
            let dialect = v.source.dialect();
            if dialect == dbhero_editor::Dialect::Redis
                && matches!(node, Root | Database | Extra(_))
            {
                menu = menu.item(sql(
                    tr::redis_create(),
                    tr::redis_key().to_owned(),
                    r#"SET new:key "" NX"#.to_owned(),
                ));
            }
            let redis_key = |mut menu: PopupMenu, name: &str, detail: &str, action| {
                let key = dbhero_editor::redis::Key::new(name, detail);
                let template = |title, text| sql(title, name.to_owned(), text);
                menu = menu
                    .item(item(tr::redis_open(), action))
                    .item(template(tr::redis_read(), key.read()));
                if let Some(command) = key.edit() {
                    menu = menu.item(template(tr::redis_write(), command));
                }
                menu.item(template(tr::redis_expire(), format!("EXPIRE {name} 3600")))
                    .item(template(tr::redis_persist(), format!("PERSIST {name}")))
                    .item(template(tr::redis_remove(), format!("UNLINK {name}")))
                    .item(copy(tr::copy_name(), name.to_owned()))
            };
            if dbhero_engine::access::supports(dialect)
                && matches!(node, Root | Database | DatabaseObjects | ServerObjects)
            {
                let label = if dialect.mysql() {
                    tr::new_database()
                } else {
                    tr::new_schema()
                };
                menu = menu
                    .item(item(label, CreateSchema))
                    .item(item(tr::manage_roles(), ManageRoles));
            }
            if privilege_target(node, v).is_some() && !matches!(node, Table(_)) {
                menu = menu.item(item(tr::manage_privileges(), Privileges));
            }
            if !matches!(node, Table(_) | Group(..) | Member(..))
                && diagram_scope(node, v).is_some()
            {
                menu = menu.item(item(tr::er_diagram(), Diagram));
            }
            match node {
                Root => {
                    menu = menu
                        .item(item(tr::switch_connection(), Activate))
                        .item(item(tr::new_console(), New))
                        .item(item(tr::refresh_objects(), Reload))
                        .item(copy(tr::copy_database(), v.source.label()));
                }
                Database => {
                    menu = menu
                        .item(item(tr::open_database(), Activate))
                        .item(item(tr::database_console(), New))
                        .item(item(tr::refresh_catalog(), Reload))
                        .item(copy(tr::copy_database(), v.source.label()));
                    if v.catalog
                        .monitoring
                        .has(dbhero_engine::stats::Report::Sessions)
                    {
                        menu = menu.item(item(tr::open_sessions(), Definition));
                    }
                }
                Sibling(i) => {
                    let name = &v.catalog.siblings[i];
                    menu = menu
                        .item(item(tr::open_database(), Activate))
                        .item(item(tr::database_console(), New))
                        .item(copy(tr::copy_database(), name.clone()));
                }
                DatabaseObjects | ServerObjects => {
                    menu = menu.item(item(tr::refresh_objects(), Reload))
                }
                Sessions | VirtualViews => {
                    menu = menu.item(item(tr::open_sessions(), Definition)).item(copy(
                        tr::copy_select(),
                        v.catalog
                            .monitoring
                            .sql(dbhero_engine::stats::Report::Sessions, 60, None)
                            .unwrap_or_default(),
                    ));
                }
                Schema(i) => {
                    let name = &v.catalog.schemas[i].0;
                    let query = if matches!(v.source, Source::File(_) | Source::Demo(_)) {
                        format!(
                            "SELECT name, type\nFROM {}.sqlite_schema\nORDER BY name;",
                            v.source.ident(name)
                        )
                    } else {
                        format!(
                            "SELECT table_name, table_type\nFROM information_schema.tables\nWHERE table_schema = {}\nORDER BY table_name;",
                            v.source.dialect().text_literal(name)
                        )
                    };
                    menu = menu
                        .item(sql(tr::schema_sql(), name.clone(), query))
                        .item(item(
                            if v.source.pg() {
                                tr::schema_console()
                            } else {
                                tr::connection_console()
                            },
                            New,
                        ));
                    if v.source.pg() && self_active && v.doc().is_sql() {
                        menu =
                            menu.item(item(tr::use_schema(), UseSchema).disabled(v.doc().busy()));
                    }
                    menu = menu
                        .item(item(tr::refresh_catalog(), Reload))
                        .separator()
                        .item(copy(tr::copy_schema(), name.clone()))
                        .item(copy(tr::copy_identifier(), v.source.ident(name)));
                }
                Table(i) | Group(i, _) | Member(i, ..) => {
                    let t = &v.tables[i];
                    let full = v.source.table_name(&t.schema, &t.name);
                    let mut select = v.source.select(t);
                    let mut target = full.clone();
                    let mut name = t.name.clone();
                    if let Member(_, g, n) = node {
                        let group = &t.groups[g];
                        let (member, detail) = &group.items[n];
                        name = member.clone();
                        target = format!("{full}.{}", v.source.ident(member));
                        if group.title == dbhero_engine::COL {
                            let ident = v.source.ident(member);
                            select = if dialect == dbhero_editor::Dialect::Mongo {
                                format!(
                                    "{full}.find({{}}, {{{ident}: 1}}).limit({});",
                                    dbhero_engine::LIMIT
                                )
                            } else if dialect == dbhero_editor::Dialect::Cassandra {
                                format!(
                                    "SELECT {ident} FROM {full}\nLIMIT {};",
                                    dbhero_engine::LIMIT
                                )
                            } else {
                                format!("SELECT {ident} FROM {full};")
                            };
                            if self_active
                                && matches!(&v.doc().content,crate::Content::Sql(c) if !c.show_history)
                            {
                                menu = menu.item(item(tr::insert_identifier(), Insert));
                            }
                            if dialect == dbhero_editor::Dialect::Mongo {
                                menu = menu.item(sql(
                                    tr::mongo_filter_console(),
                                    t.name.clone(),
                                    format!(
                                        "{full}.find({{{ident}: null}}).limit({});",
                                        dbhero_engine::LIMIT
                                    ),
                                ));
                            } else {
                                menu = menu.item(sql(
                                    tr::where_console(),
                                    t.name.clone(),
                                    format!("SELECT * FROM {full}\nWHERE {ident} = :value;"),
                                ));
                            }
                        }
                        menu = menu.item(copy(tr::copy_description(), detail.clone()));
                    }
                    menu = menu
                        .item(item(tr::open_data(), Data))
                        .item(item(tr::open_structure(), Structure));
                    if alter_target(node, v).is_some() {
                        menu = menu.item(item(tr::modify_table(), ModifyTable));
                        menu = menu.item(item(tr::open_table_designer(), DesignTable));
                    }
                    if privilege_target(node, v).is_some() {
                        menu = menu.item(item(tr::manage_privileges(), Privileges));
                    }
                    if diagram_scope(node, v).is_some() {
                        menu = menu.item(item(tr::er_diagram(), Diagram));
                    }
                    if model_scope(node, v).is_some() {
                        menu = menu.item(item(tr::export_models_menu(), Models));
                    }
                    if !t.view
                        && !matches!(
                            dialect,
                            dbhero_editor::Dialect::Mongo
                                | dbhero_editor::Dialect::Redis
                                | dbhero_editor::Dialect::Cassandra
                        )
                    {
                        menu = menu.item(item(tr::gen_menu(), Generate));
                    }
                    if !t.comment.is_empty() {
                        menu = menu.item(copy(tr::copy_table_comment(), t.comment.clone()));
                    }
                    if dialect == dbhero_editor::Dialect::Ms {
                        menu = menu
                            .item(item(tr::script_console(), Script(false)))
                            .item(item(tr::copy_ddl(), Script(true)));
                    } else if !t.ddl.is_empty() {
                        menu = menu
                            .item(item(tr::open_ddl(), Ddl))
                            .item(copy(tr::copy_ddl(), t.ddl.clone()));
                    }
                    let mongo = dialect == dbhero_editor::Dialect::Mongo;
                    if mongo && !t.view {
                        menu = menu.item(sql(
                            tr::mongo_insert_console(),
                            t.name.clone(),
                            format!("{full}.insertOne({{\n  \n}});"),
                        ));
                    }
                    menu = menu
                        .item(sql(
                            if mongo {
                                tr::mongo_find_console()
                            } else {
                                tr::select_console()
                            },
                            t.name.clone(),
                            select.clone(),
                        ))
                        .item(item(tr::refresh_structure(), RefreshTable))
                        .separator()
                        .item(copy(tr::copy_name(), name))
                        .item(copy(tr::copy_qualified(), target))
                        .item(copy(
                            if mongo {
                                tr::mongo_copy_find()
                            } else {
                                tr::copy_select()
                            },
                            select,
                        ));
                }
                Folder(_, _) => {
                    menu = menu.item(item(tr::refresh_catalog(), Reload));
                }
                Extra(_) => menu = menu.item(item(tr::refresh_list(), ReloadGroup)),
                Entry(k, n) => {
                    if let Some(Ok(page)) = v.catalog.groups.get(&k)
                        && let Some((name, detail)) = page.items.get(n)
                    {
                        if k.1 == dbhero_engine::catalog::Category::RedisKeys {
                            return redis_key(menu, name, detail, Definition)
                                .item(item(tr::refresh_list(), ReloadGroup));
                        }
                        if dialect == dbhero_editor::Dialect::Ms {
                            menu = menu
                                .item(item(tr::script_console(), Script(false)))
                                .item(item(tr::copy_ddl(), Script(true)));
                        }
                        menu = menu
                            .item(item(tr::view_definition(), Definition))
                            .item(copy(tr::copy_signature(), name.clone()))
                            .item(copy(tr::copy_description(), k.1.detail(detail)))
                            .item(item(tr::refresh_list(), ReloadGroup));
                    }
                }
                Status(i) => {
                    menu = menu.item(item(tr::retry_loading(), RefreshTable));
                    if let Some(e) = v.catalog.errors.get(&i) {
                        menu = menu.item(copy(tr::copy_error(), e.clone()));
                    }
                }
                Error => {
                    menu = menu.item(item(tr::refresh_catalog(), Reload));
                    if let Some(e) = &v.catalog.refresh_error {
                        menu = menu.item(copy(tr::copy_error(), e.clone()));
                    }
                }
                Hit(i) => {
                    if let Some(hit) = v.catalog.hit(i) {
                        if matches!(hit.kind, dbhero_engine::search::Kind::RedisKey) {
                            return redis_key(menu, &hit.name, &hit.detail, OpenHit);
                        }
                        menu = menu.item(item(tr::catalog_open_match(), OpenHit));
                        if hit.object().is_some() && dialect == dbhero_editor::Dialect::Ms {
                            menu = menu
                                .item(item(tr::script_console(), Script(false)))
                                .item(item(tr::copy_ddl(), Script(true)));
                        }
                        menu = menu.item(copy(tr::copy_name(), hit.name.clone()));
                        if let Some(table) = hit.table() {
                            let mut target = v.source.table_name(&hit.schema, table);
                            if matches!(hit.kind, dbhero_engine::search::Kind::Column(_)) {
                                target.push('.');
                                target.push_str(&v.source.ident(&hit.name));
                            }
                            menu = menu.item(copy(tr::copy_qualified(), target));
                        }
                    }
                }
                Pager(_) | SearchStatus => {}
            }
            if matches!(node, Root | Database | VirtualViews | Sessions)
                && v.catalog.monitoring.available()
            {
                menu = menu.item(item(tr::statistics(), Monitor));
            }
            if let Some(open) = open
                && (!searching || matches!(node, Extra(_)))
            {
                menu = menu.item(item(
                    if open { tr::collapse() } else { tr::expand() },
                    Toggle,
                ));
            }
            if node == Root {
                menu = menu
                    .separator()
                    .item(item(tr::manage_connections(), Connections))
                    .item(item(tr::disconnect(), Close));
                if removable {
                    menu = menu.item(item(tr::remove_connection(), RemoveConnection));
                }
            }
            menu
        }
    }

    fn object_action(
        &mut self,
        s: usize,
        node: Node,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use self::Action::*;
        if let Sibling(i) = node {
            let intent = match action {
                New => Intent::Console,
                Diagram => Intent::Diagram,
                Toggle => Intent::Expand,
                _ => Intent::Activate,
            };
            return self.open_database(s, i, intent, w, cx);
        }
        match action {
            Toggle => self.toggle(s, node, w, cx),
            OpenHit => {
                if let Hit(index) = node {
                    self.open_hit(s, index, w, cx);
                }
            }
            Activate => self.select(s, w, cx),
            Diagram => {
                if let Some(scope) = diagram_scope(node, self.sessions[s].view.read(cx)) {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.open_diagram(scope, w, cx));
                }
            }
            CreateTable => {
                let view = self.sessions[s].view.read(cx);
                if let Some(schema) = table_schema(node, view) {
                    self.create_table(s, schema.to_owned(), w, cx);
                }
            }
            Generate => {
                if let Table(i) = node {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.open_generator(i, w, cx));
                }
            }
            Models => {
                if let Some((title, tables)) = model_scope(node, self.sessions[s].view.read(cx)) {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.open_model_export(title, tables, cx));
                }
            }
            ModifyTable => {
                if let Some(request) = alter_target(node, self.sessions[s].view.read(cx)) {
                    self.administer(s, request, w, cx);
                }
            }
            DesignTable => {
                let allowed = alter_target(node, self.sessions[s].view.read(cx)).is_some();
                if allowed && let Table(i) | Group(i, _) | Member(i, ..) = node {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.open_table_designer(i, w, cx));
                }
            }
            NewTableDesigner => {
                let schema = {
                    let view = self.sessions[s].view.read(cx);
                    table_schema(node, view).map(str::to_owned)
                };
                if let Some(schema) = schema {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.open_new_table_designer(schema, w, cx));
                }
            }
            CreateSchema => self.administer(s, Request::Schema, w, cx),
            ManageRoles => self.administer(s, Request::Roles, w, cx),
            Privileges => {
                if let Some(target) = privilege_target(node, self.sessions[s].view.read(cx)) {
                    self.administer(s, Request::Privileges(target), w, cx);
                }
            }
            Monitor => {
                self.select(s, w, cx);
                self.sessions[s]
                    .view
                    .update(cx, |v, cx| v.open_monitor(None, w, cx))
            }
            Connections => self.manage(crate::connect::Start::Connections, w, cx),
            Script(copy) => {
                self.select(s, w, cx);
                self.sessions[s].view.update(cx, |v, cx| match node {
                    Table(i) | Group(i, _) | Member(i, ..) => {
                        let t = &v.tables[i];
                        let schema = t.schema.clone();
                        let name = t.name.clone();
                        let trigger = node
                            .member(t)
                            .filter(|(group, _)| *group == dbhero_engine::TRIGGER)
                            .map(|(_, name)| name);
                        let title = format!("{}.{}", schema, trigger.as_ref().unwrap_or(&name));
                        v.object_script(
                            title,
                            copy,
                            move |source| {
                                let table = source.describe(&schema, &name)?;
                                if let Some(trigger) = trigger {
                                    return Ok(table
                                        .groups
                                        .into_iter()
                                        .filter(|g| g.title == dbhero_engine::TRIGGER)
                                        .flat_map(|g| g.items)
                                        .find(|(name, _)| name == &trigger)
                                        .map(|(_, ddl)| ddl)
                                        .unwrap_or_default());
                                }
                                Ok(table.ddl)
                            },
                            w,
                            cx,
                        );
                    }
                    Hit(index) => {
                        if let Some(object) = v.catalog.hit(index).and_then(|hit| hit.object()) {
                            let title = format!("{}.{}", object.schema, object.name);
                            v.object_script(
                                title,
                                copy,
                                move |source| object.definition(source),
                                w,
                                cx,
                            );
                        }
                    }
                    Entry(key, n) => {
                        let Some(schema) = key.0.name(&v.catalog) else {
                            return;
                        };
                        let Some(object) = v
                            .catalog
                            .groups
                            .get(&key)
                            .and_then(|r| r.as_ref().ok())
                            .and_then(|entries| entries.object(n, schema, key.1))
                        else {
                            return;
                        };
                        let title = format!("{}.{}", schema, object.name);
                        v.object_script(
                            title,
                            copy,
                            move |source| object.definition(source),
                            w,
                            cx,
                        );
                    }
                    _ => {}
                })
            }
            Close => self.close(s, w, cx),
            RemoveConnection => {
                if let Some(id) = self.sessions[s].profile {
                    self.remove_connection(id, w, cx);
                }
            }
            Reload => self.sessions[s]
                .view
                .update(cx, |v, cx| v.refresh_catalog(cx)),
            Definition => {
                if matches!(node, Sessions | VirtualViews | Database) {
                    self.show_sessions(s, w, cx);
                } else if let Entry(k, n) = node {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.show_catalog_entry(k, n, w, cx));
                }
            }
            ReloadGroup => {
                if let Extra(k) | Entry(k, _) = node {
                    self.sessions[s].branches.extra.insert(k);
                    self.sessions[s].view.update(cx, |v, cx| {
                        let page = v
                            .catalog
                            .groups
                            .get(&k)
                            .and_then(|r| r.as_ref().ok())
                            .map_or(0, |p| p.page);
                        v.load_group(k, page, cx);
                    });
                    self.reindex(cx);
                }
            }
            RefreshTable => {
                if let Table(i) | Group(i, _) | Member(i, ..) | Status(i) = node {
                    self.sessions[s].branches.tables.insert(i);
                    self.sessions[s].view.update(cx, |v, cx| {
                        v.tables[i].loaded = false;
                        v.load_table(i, cx);
                        cx.notify();
                    });
                }
            }
            Insert => {
                if s != self.active {
                    return;
                }
                if let Member(i, ..) = node {
                    self.sessions[s].view.update(cx, |v, cx| {
                        if let Some((dbhero_engine::COL, name)) = node.member(&v.tables[i])
                            && let crate::Content::Sql(c) = &v.doc().content
                            && !c.show_history
                        {
                            let ident = v.source.ident(&name);
                            c.editor.update(cx, |input, cx| {
                                input.focus(w, cx);
                                input.replace_text_in_range(None, &ident, w, cx);
                            });
                        }
                    });
                }
            }
            New | UseSchema | Data | Structure | Ddl => {
                self.select(s, w, cx);
                self.sessions[s].view.update(cx, |v, cx| {
                    if let Table(i) | Group(i, _) | Member(i, ..) = node {
                        v.open_table(
                            i,
                            Some(match action {
                                Data => Page::Data,
                                Ddl => Page::Ddl,
                                _ => Page::Structure,
                            }),
                            w,
                            cx,
                        );
                        if matches!(action, Structure) {
                            let focus = node.member(&v.tables[i]);
                            v.doc_mut().focus_member(focus);
                        }
                    } else {
                        if matches!(action, New) {
                            v.new_console(w, cx);
                        }
                        if let Schema(i) = node
                            && v.source.pg()
                        {
                            v.set_schema(Some(v.catalog.schemas[i].0.clone()), w, cx);
                        }
                    }
                });
            }
        }
    }
}
