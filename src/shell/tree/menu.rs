use super::*;
use crate::{Document, db::quote};

#[derive(Clone, Copy)]
enum Action {
    Activate,
    Toggle,
    New,
    Connections,
    Close,
    Reload,
    Data,
    Structure,
    Ddl,
    RefreshTable,
    ReloadGroup,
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
        let searching = !self.tree.query.is_empty();
        move |mut menu, _, cx| {
            let Some(view) = workspace.upgrade() else {
                return menu;
            };
            let v = view.read(cx);
            if v.catalog.revision != revision {
                return menu;
            }
            let item = |title: &'static str, action: Action| {
                let shell = shell.clone();
                let id = view.entity_id();
                PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = shell.update(cx, |s, cx| {
                        let Some(i) = s.sessions.iter().position(|v| v.view.entity_id() == id)
                        else {
                            return;
                        };
                        if s.sessions[i].view.read(cx).catalog.revision == revision {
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
                        s.select(i, w, cx);
                        s.sessions[i].view.update(cx, |v, cx| {
                            let doc = Document::console(
                                v.allocate_id(),
                                name.clone(),
                                text.clone(),
                                w,
                                cx,
                            );
                            v.add_doc(doc, w, cx);
                        })
                    });
                })
            };
            use self::Action::*;
            match node {
                Root => {
                    menu = menu
                        .item(item("Перейти к подключению", Activate))
                        .item(item("Новая SQL-консоль", New))
                        .item(item("Обновить объекты", Reload))
                        .item(copy("Копировать имя базы", v.source.label()));
                }
                Schema(i) => {
                    let name = &v.catalog.schemas[i].0;
                    let query = if v.source.pg() {
                        format!(
                            "SELECT table_name, table_type\nFROM information_schema.tables\nWHERE table_schema = E'{}'\nORDER BY table_name;",
                            name.replace('\\', "\\\\").replace('\'', "''")
                        )
                    } else {
                        format!(
                            "SELECT name, type\nFROM {}.sqlite_schema\nORDER BY name;",
                            quote(name)
                        )
                    };
                    menu = menu
                        .item(sql("Объекты схемы в SQL", name.clone(), query))
                        .item(item("Новая SQL-консоль подключения", New))
                        .item(item("Обновить каталог", Reload))
                        .separator()
                        .item(copy("Копировать имя схемы", name.clone()))
                        .item(copy("Копировать SQL-идентификатор", quote(name)));
                }
                Table(i) | Group(i, _) | Member(i, ..) => {
                    let t = &v.tables[i];
                    let full = format!("{}.{}", quote(&t.schema), quote(&t.name));
                    let mut select = t.sql();
                    let mut target = full.clone();
                    let mut name = t.name.clone();
                    if let Member(_, g, n) = node {
                        let group = &t.groups[g];
                        let (member, detail) = &group.items[n];
                        name = member.clone();
                        target = format!("{full}.{}", quote(member));
                        if group.title == db::COL {
                            select = format!("SELECT {} FROM {full};", quote(member));
                        }
                        menu = menu.item(copy("Копировать описание", detail.clone()));
                    }
                    menu = menu
                        .item(item("Открыть данные", Data))
                        .item(item("Открыть структуру", Structure));
                    if !t.ddl.is_empty() {
                        menu = menu
                            .item(item("Открыть DDL", Ddl))
                            .item(copy("Копировать DDL", t.ddl.clone()));
                    }
                    menu = menu
                        .item(sql(
                            "SELECT в новой консоли",
                            t.name.clone(),
                            select.clone(),
                        ))
                        .item(item("Обновить структуру", RefreshTable))
                        .separator()
                        .item(copy("Копировать имя", name))
                        .item(copy("Копировать полное имя", target))
                        .item(copy("Копировать SELECT", select));
                }
                Folder(..) => menu = menu.item(item("Обновить каталог", Reload)),
                Extra(_) => menu = menu.item(item("Обновить список", ReloadGroup)),
                Entry(k, n) => {
                    if let Some(Ok(page)) = v.catalog.groups.get(&k)
                        && let Some((name, detail)) = page.items.get(n)
                    {
                        menu = menu
                            .item(copy("Копировать имя или сигнатуру", name.clone()))
                            .item(copy("Копировать описание", detail.clone()))
                            .item(item("Обновить список", ReloadGroup));
                    }
                }
                Status(i) => {
                    menu = menu.item(item("Повторить загрузку", RefreshTable));
                    if let Some(e) = v.catalog.errors.get(&i) {
                        menu = menu.item(copy("Копировать ошибку", e.clone()));
                    }
                }
                Error => {
                    menu = menu.item(item("Обновить каталог", Reload));
                    if let Some(e) = &v.catalog.refresh_error {
                        menu = menu.item(copy("Копировать ошибку", e.clone()));
                    }
                }
                Pager(_) => {}
            }
            if let Some(open) = open
                && (!searching || matches!(node, Extra(_)))
            {
                menu = menu.item(item(
                    if open {
                        "Свернуть"
                    } else {
                        "Развернуть"
                    },
                    Toggle,
                ));
            }
            if node == Root {
                menu = menu
                    .separator()
                    .item(item("Подключения…", Connections))
                    .item(item("Отключиться…", Close));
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
        match action {
            Toggle => self.toggle(s, node, cx),
            Activate => self.select(s, w, cx),
            Connections => self.manage(w, cx),
            Close => self.close(s, w, cx),
            Reload => self.sessions[s]
                .view
                .update(cx, |v, cx| v.refresh_catalog(cx)),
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
            New | Data | Structure | Ddl => {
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
                    } else {
                        v.new_console(w, cx);
                    }
                });
            }
        }
    }
}
