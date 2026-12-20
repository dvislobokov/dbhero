//! The workspace owns the connection. A PostgreSQL console can narrow its search path.
use super::*;
use gpui_component::{
    Disableable, IconName,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};

impl documents::Console {
    // SQL can change the session's search path, including inside a transaction.
    // A choice made in the picker wins until this session applies it.
    pub(super) fn live_namespace(&self) -> Option<dbhero_engine::Namespace> {
        self.session
            .status()
            .filter(|s| s.schema_revision == self.schema_revision)
            .map(|s| s.namespace)
    }

    pub(super) fn completion_schema(&self, catalog: &dbhero_engine::Namespace) -> Option<String> {
        match self.live_namespace() {
            Some(ns) if ns.path != catalog.path || self.schema.is_some() => ns.current,
            _ => self.schema.clone(),
        }
    }
}

impl Workspace {
    pub fn set_schema(&mut self, schema: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.source.pg() || self.doc().busy() {
            return;
        }
        self.dismiss_completion(cx);
        if let Some(console) = self.doc_mut().sql_mut() {
            console.schema = schema;
            console.schema_revision += 1;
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
        let live = console.live_namespace();
        let ns = live.as_ref().unwrap_or(&self.catalog.namespace);
        let selected = console.schema.clone();
        let pending = selected.as_deref().filter(|_| live.is_none());
        let schema = pending.or(ns.current.as_deref()).unwrap_or("—");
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
            .map(|name| dbhero_engine::quote(name))
            .collect::<Vec<_>>()
            .join(" → ");
        if self.source.pg() {
            let path = pending
                .map(dbhero_engine::quote)
                .unwrap_or_else(|| ns.configured.clone());
            detail.push_str(&format!("\nsearch_path = {path}"));
            if pending.is_none() {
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
