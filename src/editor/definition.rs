use super::*;
use crate::{Page, ui::*};
use gpui::{prelude::*, *};

pub struct Definition {
    title: String,
    text: Arc<String>,
    lines: Arc<Vec<String>>,
    width: f32,
}
impl Definition {
    fn new(title: String, text: String) -> Self {
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.replace('\t', "    "))
            .collect();
        let width = (lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32 * 8.5 + 32.)
            .min(50000.);
        Self {
            title,
            text: Arc::new(text),
            lines: Arc::new(lines),
            width,
        }
    }
}
enum Destination {
    Table(Relation, Option<String>),
    Routine(Definition),
}
impl Index {
    fn destination(&self, sql: &str, offset: usize, schema: Option<&str>) -> Option<Destination> {
        let q = Query::parse(sql, offset, self.native, true)?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.load(&self.source, schema);
        let matches = |name: &str| {
            if q.quoted {
                name == q.prefix
            } else {
                name.eq_ignore_ascii_case(&q.prefix)
            }
        };
        if q.has_paren {
            let entries = cache
                .symbols
                .as_ref()
                .map(|s| &s.items[..])
                .unwrap_or_default();
            let routines = entries
                .iter()
                .filter(|s| {
                    matches(&s.name)
                        && matches!(
                            s.kind,
                            Kind::Function | Kind::Procedure | Kind::Window | Kind::Aggregate
                        )
                        && q.qualifier
                            .as_ref()
                            .map_or(s.visible, |ns| ns.eq_ignore_ascii_case(&s.schema))
                })
                .take(24)
                .collect::<Vec<_>>();
            if let Some(first) = routines.first() {
                let name = if first.schema.is_empty() {
                    first.name.clone()
                } else {
                    format!("{}.{}", first.schema, first.name)
                };
                let signatures = routines
                    .iter()
                    .map(|s| {
                        format!(
                            "{}({})  {}\n{}",
                            s.name, s.signature, s.result, s.description
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let owner = first.schema.clone();
                let key = first.name.clone();
                drop(cache);
                let body = self
                    .source
                    .routine_definition(&owner, &key)
                    .unwrap_or_default();
                return Some(Destination::Routine(Definition::new(
                    name,
                    format!("{}\n\n{}", signatures.trim_end(), body)
                        .trim_end()
                        .to_owned(),
                )));
            }
            drop(cache);
            let item = self
                .suggest_in(&q, self.native, schema)
                .into_iter()
                .find(|c| matches(&c.name) && c.kind == K::FUNCTION)?;
            let info = if item.docs.is_empty() {
                format!("{}(…) · {}", item.name, self.native.label())
            } else {
                item.docs.join("\n")
            };
            return Some(Destination::Routine(Definition::new(item.name, info)));
        }

        // Prefer a binding from this statement over a table with the same name elsewhere.
        for b in &q.bindings {
            if b.schema.is_none()
                && q.ctes
                    .iter()
                    .any(|cte| cte.table.eq_ignore_ascii_case(&b.table))
            {
                continue;
            }
            if matches(&b.table)
                && q.qualifier
                    .as_ref()
                    .is_none_or(|s| Some(s) == b.schema.as_ref())
                || matches(&b.alias) && q.qualifier.is_none()
            {
                return self.resolve(b, &cache).map(|r| Destination::Table(r, None));
            }
        }
        let mut bindings = q
            .bindings
            .iter()
            .filter(|b| {
                b.fields.is_empty()
                    && q.qualifier
                        .as_ref()
                        .is_none_or(|a| b.alias.eq_ignore_ascii_case(a))
                    && !q
                        .ctes
                        .iter()
                        .any(|cte| cte.table.eq_ignore_ascii_case(&b.table))
            })
            .filter_map(|b| self.resolve(b, &cache))
            .collect::<Vec<_>>();
        bindings.sort();
        bindings.dedup();
        if bindings.len() > 32 {
            return None;
        }
        let missing: Vec<_> = bindings
            .iter()
            .filter(|r| !cache.columns.contains_key(*r))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let columns = self.source.editor_columns(&missing).ok()?;
            if cache.columns.len() + missing.len() > 128 {
                cache.columns.retain(|r, _| bindings.contains(r));
            }
            cache.columns.extend(missing.into_iter().zip(columns));
        }
        let mut found = bindings.iter().filter_map(|r| {
            cache
                .columns
                .get(r)?
                .iter()
                .find(|(n, _)| matches(n))
                .map(|(n, _)| (r.clone(), n.clone()))
        });
        let (relation, name) = found.next()?;
        found
            .next()
            .is_none()
            .then_some(Destination::Table(relation, Some(name)))
    }
}
impl Workspace {
    pub fn go_to_object(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completion(cx);
        let doc = self.doc();
        let Content::Sql(console) = &doc.content else {
            return;
        };
        if console.show_history {
            return;
        }
        let id = doc.id;
        let editor = console.editor.read(cx);
        let text = editor.text().clone();
        let offset = editor.cursor();
        let scope = console.completion_schema(&self.catalog.namespace);
        let index = self.language.clone();
        let sql = text.clone();
        let selected = scope.clone();
        let work = cx
            .background_executor()
            .spawn(async move { index.destination(&sql.to_string(), offset, selected.as_deref()) });
        cx.spawn_in(w,async move |view,cx| {
            let destination=work.await;
            let _=cx.update(|w,cx|view.update(cx,|v,cx| {
                if v.doc().id!=id || !matches!(&v.doc().content,Content::Sql(c) if c.schema==scope && c.editor.read(cx).text()==&text){return;}
                match destination{
                    Some(Destination::Table((schema,table),column))=>{
                        if let Some(i)=v.tables.iter().position(|t|t.name==table&&t.schema==schema){
                            v.open_table(i,Some(Page::Structure),w,cx);
                            v.doc_mut().focus_member(column.map(|name| (db::COL, name)));
                            cx.notify();
                        }
                    }
                    Some(Destination::Routine(info))=>{
                        v.definition=Some(info);
                        w.focus(&v.tree_focus);
                        cx.notify();
                    }
                    None=>{
                        v.doc_mut().output.error=Some(Problem::message(tr::no_definition()));
                        cx.notify();
                    }
                }
            }));
        }).detach();
    }

    pub fn object_script(
        &mut self,
        title: String,
        copy: bool,
        load: impl FnOnce(&Source) -> anyhow::Result<String> + Send + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_completion(cx);
        let source = self.source.clone();
        let pending = Definition::new(title.clone(), tr::load_definition().into());
        let identity = pending.text.clone();
        self.definition = Some(pending);
        w.focus(&self.tree_focus);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            crate::logging::operation(
                &source,
                "object_script",
                || {
                    let sql = load(&source)?;
                    anyhow::ensure!(!sql.trim().is_empty(), tr::ms_no_script());
                    Ok(sql)
                },
                String::len,
            )
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    // Escape or a newer request invalidates pending clipboard writes too.
                    if !v
                        .definition
                        .as_ref()
                        .is_some_and(|open| Arc::ptr_eq(&open.text, &identity))
                    {
                        return;
                    }
                    v.definition = None;
                    match result {
                        Ok(sql) if copy => cx.write_to_clipboard(ClipboardItem::new_string(sql)),
                        Ok(sql) => {
                            let doc = crate::Document::console(
                                v.allocate_id(),
                                format!("DDL · {title}"),
                                sql,
                                v.source.dialect(),
                                w,
                                cx,
                            );
                            v.add_doc(doc, w, cx);
                        }
                        Err(e) => v.definition = Some(Definition::new(title, format!("{e:#}"))),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub fn show_catalog_entry(
        &mut self,
        key: catalog::Branch,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let schema = key.0.name(&self.catalog).unwrap_or_default();
        let Some(object) = self
            .catalog
            .groups
            .get(&key)
            .and_then(|r| r.as_ref().ok())
            .and_then(|entries| entries.object(index, schema, key.1))
        else {
            return;
        };
        if object.kind == db::catalog::Category::RedisKeys {
            self.open_redis_key(&object.name, &object.detail, w, cx);
            return;
        }
        let parent = match key.0 {
            catalog::Scope::Schema(_) => object.schema.clone(),
            catalog::Scope::Database => self.source.label(),
            catalog::Scope::Server => self.source.endpoint(),
        };
        self.show_object_definition(object, parent, w, cx);
    }

    pub(crate) fn show_object_definition(
        &mut self,
        object: db::catalog::Object,
        parent: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_completion(cx);
        let title = format!("{} · {}", parent, object.kind.label());
        let summary = format!("{}\n{}", object.name, object.detail);
        let source = self.source.clone();
        let initial = Definition::new(
            title.clone(),
            format!("{summary}\n\n{}", tr::load_definition()),
        );
        let identity = initial.text.clone();
        self.definition = Some(initial);
        w.focus(&self.tree_focus);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let body = crate::logging::operation(
                &source,
                "definition",
                || object.definition(&source),
                String::len,
            )
            .unwrap_or_else(|_| tr::definition_failed().to_owned());
            Definition::new(
                title,
                if body.is_empty() {
                    summary
                } else {
                    format!("{summary}\n\n{body}")
                },
            )
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.definition
                    .as_ref()
                    .is_some_and(|open| Arc::ptr_eq(&open.text, &identity))
                {
                    v.definition = Some(loaded);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn dismiss_definition(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.definition.take() {
            let p = self.palette();
            self.dialogs
                .close(cx, move |cx| Self::definition_panel(&state, p, cx));
        }
        if let Some(console) = self.doc_mut().sql_mut() {
            console.editor.update(cx, |v, cx| v.focus(w, cx));
        }
        cx.notify();
    }
    pub fn definition_view(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = self.definition.as_ref()?;
        Some(Self::definition_panel(state, self.palette(), cx))
    }
    fn definition_panel(state: &Definition, p: Palette, cx: &mut Context<Self>) -> Div {
        let lines = state.lines.clone();
        let text = state.text.clone();
        let list = uniform_list(
            "definition-lines",
            lines.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
                range
                    .map(|i| {
                        div()
                            .font_family(crate::ui::code_font())
                            .text_size(px(14.))
                            .h(px(23.))
                            .line_height(px(23.))
                            .whitespace_nowrap()
                            .child(lines[i].clone())
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .min_w_full()
        .w(px(state.width))
        .h_full();
        let panel = dialog_frame(p)
            .size_full()
            .child(
                p.strip()
                    .rounded_tl(DIALOG_INNER)
                    .rounded_tr(DIALOG_INNER)
                    .bg(toolbar_tint(p.bar, cx))
                    .child(glyph("function").text_color(p.blue))
                    .child(bold(state.title.clone()).min_w_0().truncate())
                    .child(div().flex_1())
                    .child(p.button("copy-definition", "copy", tr::copy()).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.as_ref().clone()))
                        },
                    ))
                    .child(
                        p.button("close-definition", "close", "")
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss_definition(w, cx))),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .id("definition-body")
                    .rounded_bl(DIALOG_INNER)
                    .rounded_br(DIALOG_INNER)
                    .bg(editor_tint(p.bg, cx))
                    .overflow_x_scroll()
                    .p_3()
                    .child(list),
            );
        motion::dialog(panel).p_8()
    }
}

#[cfg(test)]
mod tests {
    use super::{Destination, Index, Source, Sqlite, catalog};
    #[test]
    fn resolves_real_aliases_and_rejects_ambiguous_columns() {
        let src = Source::demo();
        let data = src.catalog().unwrap();
        let state = catalog::State::new(data.schemas, &data.tables, false);
        let index = Index::new(&src, &data.tables, &state);
        assert_eq!(index.native, Sqlite);
        let sql = "SELECT c.name FROM customers c JOIN orders o ON c.id=o.customer_id";
        assert!(
            matches!(index.destination(sql,10,None),Some(Destination::Table((_,t),Some(n))) if t=="customers" && n=="name")
        );
        assert!(
            matches!(index.destination(sql,sql.find("orders").unwrap(),None),Some(Destination::Table((_,t),None)) if t=="orders")
        );
        let sql = "SELECT id FROM customers c JOIN orders o ON c.id=o.customer_id";
        assert!(index.destination(sql, 8, None).is_none());
    }
}
