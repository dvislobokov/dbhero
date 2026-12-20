use super::*;
use gpui::*;
use gpui_component::input::{HoverProvider, InputState};
use lsp_types::{Hover, HoverContents, MarkedString};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Auto,
    Manual,
    Arguments,
    Hover,
}

#[derive(Default)]
pub(super) struct Lookup {
    pub items: Vec<CompletionItem>,
    pub hint: Option<super::signature::Hint>,
}

struct Provider<V: EditorHost> {
    view: WeakEntity<V>,
    id: usize,
}
impl<V: EditorHost> Clone for Provider<V> {
    fn clone(&self) -> Self {
        Self {
            view: self.view.clone(),
            id: self.id,
        }
    }
}
pub fn attach<V: EditorHost>(input: &mut InputState, view: WeakEntity<V>, id: usize) {
    let provider = Rc::new(Provider { view, id });
    input.lsp.hover_provider = Some(provider);
}

impl<V: EditorHost> Provider<V> {
    fn index(&self, cx: &AsyncApp) -> Option<(Arc<Index>, Option<String>)> {
        self.view
            .read_with(cx, |v, _| {
                let doc = v.docs().iter().find(|doc| doc.id() == self.id)?;
                let c = doc.sql_console()?;
                Some((v.language().clone(), c.completion_schema(v.namespace())))
            })
            .ok()
            .flatten()
    }
    fn lookup(&self, text: &Rope, offset: usize, trigger: Trigger, cx: &App) -> Task<Lookup> {
        let hover = trigger == Trigger::Hover;
        let this = self.clone();
        let text = text.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if hover { 210 } else { 45 }))
                .await;
            let Some((index, scope)) = this.index(cx) else {
                return Lookup::default();
            };
            cx.background_executor()
                .spawn(async move {
                    let d = index.native;
                    let Some(q) = Query::parse(&text.to_string(), offset, d, hover) else {
                        return Lookup::default();
                    };
                    let hint = if hover {
                        None
                    } else {
                        index.signature(&q, scope.as_deref())
                    };
                    if trigger == Trigger::Arguments
                        || (trigger == Trigger::Auto
                            && hint.is_some()
                            && q.prefix.is_empty()
                            && !matches!(q.key(0), "." | "::"))
                    {
                        return Lookup {
                            items: Vec::new(),
                            hint,
                        };
                    }
                    let range = lsp_types::Range::new(
                        text.offset_to_position(q.range.start),
                        text.offset_to_position(q.range.end),
                    );
                    let items = index
                        .suggest_in(&q, d, scope.as_deref())
                        .into_iter()
                        .filter(|c| !hover || c.name.eq_ignore_ascii_case(&q.prefix))
                        .map(|c| c.item(range, &q.prefix))
                        .collect();
                    Lookup { items, hint }
                })
                .await
        })
    }
}
// Use the same LSP items for the custom menu and the built-in hover provider.
pub(super) fn candidates<V: EditorHost>(
    view: WeakEntity<V>,
    id: usize,
    text: &Rope,
    offset: usize,
    trigger: Trigger,
    cx: &App,
) -> Task<Lookup> {
    Provider { view, id }.lookup(text, offset, trigger, cx)
}
impl<V: EditorHost> HoverProvider for Provider<V> {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        if self
            .view
            .read_with(cx, |s, _| s.completion().visible())
            .unwrap_or(false)
        {
            return Task::ready(Ok(None));
        }
        let task = self.lookup(text, offset, Trigger::Hover, cx);
        cx.spawn(async move |_| {
            let Some(item) = task.await.items.into_iter().next() else {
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
