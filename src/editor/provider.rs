use super::*;
use crate::i18n as tr;
use gpui::{prelude::*, *};
use gpui_component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{HoverProvider, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use lsp_types::{Hover, HoverContents, MarkedString};
use std::rc::Rc;

#[derive(Clone)]
struct Provider {
    view: WeakEntity<Workspace>,
    id: usize,
}
pub fn attach(input: &mut InputState, view: WeakEntity<Workspace>, id: usize) {
    let provider = Rc::new(Provider { view, id });
    input.lsp.hover_provider = Some(provider);
}

impl Provider {
    fn index(&self, cx: &AsyncApp) -> Option<(Arc<Index>, Dialect)> {
        self.view
            .read_with(cx, |v, _| {
                let doc = v.docs.iter().find(|doc| doc.id == self.id)?;
                let Content::Sql(c) = &doc.content else {
                    return None;
                };
                Some((v.language.clone(), c.dialect.unwrap_or(v.language.native)))
            })
            .ok()
            .flatten()
    }
    fn lookup(
        &self,
        text: &Rope,
        offset: usize,
        hover: bool,
        cx: &App,
    ) -> Task<Vec<CompletionItem>> {
        let this = self.clone();
        let text = text.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if hover { 210 } else { 45 }))
                .await;
            let Some((index, d)) = this.index(cx) else {
                return vec![];
            };
            cx.background_executor()
                .spawn(async move {
                    let Some(q) = Query::parse(&text.to_string(), offset, d, hover) else {
                        return vec![];
                    };
                    let range = lsp_types::Range::new(
                        text.offset_to_position(q.range.start),
                        text.offset_to_position(q.range.end),
                    );
                    index
                        .suggest(&q, d)
                        .into_iter()
                        .filter(|c| !hover || c.name.eq_ignore_ascii_case(&q.prefix))
                        .map(|c| c.item(range, &q.prefix))
                        .collect()
                })
                .await
        })
    }
}
// Use the same LSP items for the custom menu and the built-in hover provider.
pub(super) fn candidates(
    view: WeakEntity<Workspace>,
    id: usize,
    text: &Rope,
    offset: usize,
    cx: &App,
) -> Task<Vec<CompletionItem>> {
    Provider { view, id }.lookup(text, offset, false, cx)
}
impl HoverProvider for Provider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        if self
            .view
            .read_with(cx, |s, _| s.completion.visible())
            .unwrap_or(false)
        {
            return Task::ready(Ok(None));
        }
        let task = self.lookup(text, offset, true, cx);
        cx.spawn(async move |_| {
            let Some(item) = task.await.into_iter().next() else {
                return Ok(None);
            };
            let range = match item.text_edit {
                Some(CompletionTextEdit::Edit(edit)) => Some(edit.range),
                _ => None,
            };
            let text = match item.documentation {
                Some(Documentation::String(s)) => s,
                _ => format!("{} · {}", item.label, item.detail.unwrap_or_default()),
            };
            Ok(Some(Hover {
                contents: HoverContents::Scalar(MarkedString::String(text)),
                range,
            }))
        })
    }
}

impl Workspace {
    pub fn dialect_menu(&self, d: Dialect, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let id = self.doc().id;
        let native = self.language.native;
        Button::new("editor-dialect")
            .ghost()
            .small()
            .label(d.label())
            .icon(IconName::ChevronDown)
            .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, _| {
                for dialect in [Pg, Sqlite, Ms, Mysql, Maria, Mongo] {
                    let view = view.clone();
                    let suffix = if dialect == native {
                        tr::dialect_connected()
                    } else {
                        tr::dialect_editor()
                    };
                    menu = menu.item(
                        PopupMenuItem::new(format!("{}{suffix}", dialect.label())).on_click(
                            move |_, w, cx| {
                                let _ = view.update(cx, |s, cx| {
                                    s.dismiss_completion(cx);
                                    if let Some(c) = s
                                        .docs
                                        .iter_mut()
                                        .find(|doc| doc.id == id)
                                        .and_then(|d| d.sql_mut())
                                    {
                                        c.set_dialect((dialect != native).then_some(dialect), cx);
                                        c.editor.update(cx, |v, cx| {
                                            v.focus(w, cx);
                                        });
                                        s.save_tabs_later(cx);
                                        cx.notify();
                                    }
                                });
                            },
                        ),
                    );
                }
                menu
            })
    }
}
