use super::*;
use dbhero_core::i18n as tr;
use gpui_component::tooltip::Tooltip;
pub fn symbol(title: &str) -> &'static str {
    match title {
        dbhero_engine::COL => "columns",
        dbhero_engine::KEY => "key",
        dbhero_engine::IDX => "index",
        dbhero_engine::FK => "fk",
        dbhero_engine::REFS => "refs",
        dbhero_engine::TRIGGER => "bolt",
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
        if !table.view {
            tools = tools.child(
                p.button("table-diagram", "diagram", tr::er_diagram())
                    .on_click(cx.listener(move |s, _, w, cx| s.table_diagram(i, w, cx))),
            );
        }
        if active == Page::Data {
            let refresh = !self.doc().busy() && !self.doc().output.editing();
            tools = tools
                .child(div().flex_1())
                .children(self.stop_control(cx))
                .child(
                    p.button("refresh-table", "refresh", "")
                        .tooltip(|w, cx| Tooltip::new(tr::refresh()).build(w, cx))
                        .when(!refresh, |d| d.opacity(0.35))
                        .when(refresh, |d| {
                            d.on_click(cx.listener(|s, _, w, cx| s.run(w, cx)))
                        }),
                )
                .when_some(self.edit_tools(cx), |bar, edits| {
                    bar.child(div().w(px(1.)).h(px(20.)).mx_1().bg(p.line))
                        .child(edits)
                });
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
            if !self.doc().output.started {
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
        let mut content = col()
            .flex_1()
            .id(("structure", i))
            .track_scroll(&self.doc().structure_scroll)
            .overflow_scroll();
        if active == Page::Ddl {
            return page.child(
                content
                    .p_4()
                    .font_family(dbhero_ui::code_font())
                    .child(table.ddl.clone()),
            );
        }
        let mut row_number = 0;
        if !table.comment.is_empty() {
            row_number += 1;
            content = content.child(
                row()
                    .px_4()
                    .py_2()
                    .flex_none()
                    .border_b_1()
                    .border_color(p.line)
                    .child(bold(tr::table_comment()))
                    .child(
                        div()
                            .flex_1()
                            .text_color(p.muted)
                            .child(table.comment.clone()),
                    ),
            );
        }
        for g in &table.groups {
            row_number += 1;
            content = content.child(
                p.strip()
                    .h(px(36.))
                    .child(glyph(symbol(g.title)))
                    .child(bold(dbhero_engine::label(g.title)))
                    .child(div().text_color(p.muted).child(g.items.len().to_string())),
            );
            for (position, (name, detail)) in g.items.iter().enumerate() {
                let focused = self
                    .doc()
                    .member_focus
                    .as_ref()
                    .is_some_and(|(title, n)| *title == g.title && n == name);
                if focused && self.doc().scroll_to_member.replace(false) {
                    self.doc().structure_scroll.scroll_to_item(row_number);
                }
                row_number += 1;
                let item = row()
                    .when(focused, |d| d.bg(p.selected).text_color(p.blue))
                    .min_h(px(30.))
                    .flex_none()
                    .px_4()
                    .py_1()
                    .border_b_1()
                    .border_color(p.line)
                    .font_family(dbhero_ui::code_font())
                    .child(div().w(px(232.)).child(name.clone()))
                    .child(div().flex_1().text_color(p.muted).child(detail.clone()));
                let link = match g.title {
                    dbhero_engine::FK | dbhero_engine::REFS => table
                        .links
                        .iter()
                        .filter(|l| l.incoming == (g.title == dbhero_engine::REFS))
                        .nth(position),
                    _ => None,
                };
                content = content.child(item.when_some(
                    link.and_then(|link| {
                        self.tables
                            .iter()
                            .position(|t| t.name == link.table && t.schema == link.schema)
                    }),
                    |d, k| {
                        d.child(
                            p.button((g.title, position), "right", tr::open())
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
