//! The workspace owns the connection. A PostgreSQL console can narrow its search path.
use super::*;
use gpui_component::{
    Disableable, IconName,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};

impl Workspace {
    pub fn set_schema(&mut self, schema: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.source.pg() || self.doc().busy() {
            return;
        }
        self.dismiss_completion(cx);
        if let Some(console) = self.doc_mut().sql_mut() {
            console.schema = schema;
            console.editor.update(cx, |input, cx| input.focus(w, cx));
            self.save_tabs_later(cx);
            cx.notify();
        }
    }

    pub fn scope_control(
        &self,
        console: &documents::Console,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette();
        let ns = &self.catalog.namespace;
        let selected = console.schema.clone();
        let schema = selected.as_deref().or(ns.current.as_deref()).unwrap_or("—");
        let mut detail = format!(
            "{} · {} · {}",
            self.source.dialect().label(),
            self.source.endpoint(),
            ns.database
        );
        let endpoint = format!("{} · {}", ns.database, self.source.endpoint());
        let resolved = ns
            .path
            .iter()
            .map(|name| db::quote(name))
            .collect::<Vec<_>>()
            .join(" → ");
        if self.source.pg() {
            let path = selected
                .as_deref()
                .map(db::quote)
                .unwrap_or_else(|| ns.configured.clone());
            detail.push_str(&format!("\nsearch_path = {path}"));
            if selected.is_none() {
                detail.push_str(&format!("\n{resolved}"));
            }
        }
        let fixed = row()
            .id("current-database")
            .gap_1()
            .px_1()
            .min_w_0()
            .child(logo(self.source.driver(), 16.))
            .child(div().max_w(px(144.)).truncate().child(ns.database.clone()))
            .tooltip(move |w, cx| Tooltip::new(detail.clone()).build(w, cx));
        let mut scope = row().gap_1().flex_shrink().min_w_0().child(fixed);
        if self.source.pg() {
            let id = self.doc().id;
            let view = cx.weak_entity();
            let name = if schema.chars().count() > 18 {
                format!("{}…", schema.chars().take(17).collect::<String>())
            } else {
                schema.to_owned()
            };
            let name = if selected.is_none() {
                tr::auto_schema(&name)
            } else {
                name
            };
            let picker = Button::new(("pg-schema", id))
                .ghost()
                .small()
                .label(name)
                .icon(IconName::ChevronDown)
                .disabled(self.doc().busy())
                .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, cx| {
                    let Some(owner) = view.upgrade() else {
                        return menu;
                    };
                    let state = &owner.read(cx).catalog;
                    let pick = |label: String, value: Option<String>| {
                        let view = view.clone();
                        PopupMenuItem::new(label)
                            .checked(selected == value)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if v.doc().id == id {
                                        v.set_schema(value.clone(), w, cx);
                                    }
                                });
                            })
                    };
                    menu = menu
                        .scrollable(true)
                        .max_h(px(360.))
                        .min_w(px(230.))
                        .item(PopupMenuItem::label(endpoint.clone()))
                        .item(pick(tr::default_schema(&state.namespace.configured), None))
                        .item(PopupMenuItem::label(resolved.clone()))
                        .separator();
                    for (name, _) in &state.schemas {
                        menu = menu.item(pick(name.clone(), Some(name.clone())));
                    }
                    menu
                });
            scope = scope
                .child(glyph("schema").text_color(p.muted))
                .child(picker);
        } else if ns.database != schema {
            scope = scope.child(
                div()
                    .max_w(px(92.))
                    .truncate()
                    .text_color(p.muted)
                    .child(schema.to_owned()),
            );
        }
        scope
    }
}
