use super::*;
use crate::i18n as tr;
pub fn symbol(title: &str) -> &'static str {
    match title {
        db::COL => "columns",
        db::KEY => "key",
        db::IDX => "index",
        db::FK => "fk",
        db::REFS => "refs",
        db::TRIGGER => "bolt",
        _ => "shield",
    }
}
impl Workspace {
    pub(super) fn table_page(&self, i: usize, active: Page, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let table = &self.tables[i];
        // A restored tab can request DDL before its metadata has arrived.
        let active = if active == Page::Ddl && table.loaded && table.ddl.is_empty() {
            Page::Structure
        } else {
            active
        };
        let mut tools = p.strip();
        for (page, key, icon, name) in [
            (Page::Data, "data", "grid", tr::data()),
            (Page::Structure, "structure", "panel", tr::structure()),
            (Page::Ddl, "ddl", "code", "DDL"),
        ] {
            if page == Page::Ddl && table.ddl.is_empty() && active != Page::Ddl {
                continue;
            }
            tools = tools.child(
                p.button(key, icon, name)
                    .when(active == page, |d| d.bg(p.selected).text_color(p.blue))
                    .on_click(cx.listener(move |s, _, w, cx| s.open_table(i, Some(page), w, cx))),
            )
        }
        if active == Page::Data {
            tools = tools.child(div().flex_1()).child(
                p.button(
                    "refresh-table",
                    "refresh",
                    if self.doc().busy {
                        tr::loading()
                    } else {
                        tr::refresh()
                    },
                )
                .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
            );
        }
        if active != Page::Data && table.loaded {
            tools = tools.child(div().flex_1()).child(
                p.button("refresh-structure", "refresh", tr::refresh())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.tables[i].loaded = false;
                        s.load_table(i, cx);
                        cx.notify()
                    })),
            );
        }
        let page = col().flex_1().child(tools);
        if active == Page::Data {
            if self.doc().output.sql.is_empty() {
                return page.child(
                    p.button("load-data", "run", tr::load_data())
                        .m_4()
                        .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
                );
            }
            return page.child(self.results(cx));
        }
        if !table.loaded {
            return page.child(self.metadata_status(i, cx));
        }
        let mut content = col().flex_1().id(("structure", i)).overflow_scroll();
        if active == Page::Ddl {
            return page.child(
                content
                    .p_4()
                    .font_family("Consolas")
                    .child(table.ddl.clone()),
            );
        }
        for g in &table.groups {
            content = content.child(
                p.strip()
                    .h(px(36.))
                    .child(glyph(symbol(g.title)))
                    .child(bold(db::label(g.title)))
                    .child(div().text_color(p.muted).child(g.items.len().to_string())),
            );
            for (name, detail) in &g.items {
                let item = row()
                    .min_h(px(30.))
                    .flex_none()
                    .px_4()
                    .py_1()
                    .border_b_1()
                    .border_color(p.line)
                    .font_family("Consolas")
                    .child(div().w(px(232.)).child(name.clone()))
                    .child(div().flex_1().text_color(p.muted).child(detail.clone()));
                let link = match g.title {
                    db::FK if !self.source.pg() => detail.rsplit_once('.').map(|s| s.0),
                    db::REFS if !self.source.pg() => name.rsplit_once('.').map(|s| s.0),
                    _ => None,
                };
                content = content.child(item.when_some(
                    link.and_then(|link| self.tables.iter().position(|t| t.name == link)),
                    |d, k| {
                        d.child(
                            p.button(("link", k), "right", tr::open())
                                .text_color(p.blue)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.open_table(k, Some(Page::Structure), w, cx)
                                })),
                        )
                    },
                ))
            }
        }
        page.child(content)
    }
}
