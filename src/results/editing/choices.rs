//! Use catalog indices as the value, so SQL NULL, DEFAULT, an empty label
//! and a literal named "NULL" can never be confused.
use super::*;
use gpui_component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pick {
    Label(usize),
    Null,
    Default,
}

#[derive(Clone)]
pub(super) struct Choice(SharedString, Pick);

impl SelectItem for Choice {
    type Value = Pick;
    fn title(&self) -> SharedString {
        self.0.clone()
    }
    fn value(&self) -> &Pick {
        &self.1
    }
}

type List = SearchableVec<Choice>;
pub(super) type Selector = Entity<SelectState<List>>;
pub(super) struct Active {
    cell: (usize, usize),
    pub(super) state: Selector,
}

fn options(field: &edit::Field, insert: bool) -> Vec<Choice> {
    let edit::Editor::Enum(labels) = &field.editor else {
        return vec![];
    };
    let mut list = Vec::with_capacity(labels.len() + 2);
    if insert && field.defaulted {
        list.push(Choice("DEFAULT".into(), Pick::Default));
    }
    list.push(Choice("SQL NULL".into(), Pick::Null));
    for (i, s) in labels.iter().enumerate() {
        let title = if s.is_empty()
            || s.trim() != s
            || s.chars().any(char::is_control)
            || s.contains('"')
            || matches!(s.as_str(), "NULL" | "SQL NULL" | "DEFAULT")
        {
            serde_json::to_string(s).expect("string serialization")
        } else {
            s.clone()
        };
        list.push(Choice(title.into(), Pick::Label(i)));
    }
    list
}

fn selected(field: &edit::Field, cell: Option<&db::Cell>, insert: bool) -> Option<Pick> {
    let edit::Editor::Enum(labels) = &field.editor else {
        return None;
    };
    match cell {
        None if insert && field.defaulted => Some(Pick::Default),
        None if field.nullable => Some(Pick::Null),
        None => None,
        Some(c) if c.kind == db::Kind::Null => Some(Pick::Null),
        Some(c) => labels.iter().position(|v| v == &c.text).map(Pick::Label),
    }
}

pub(super) fn selector(
    field: &edit::Field,
    cell: Option<&db::Cell>,
    insert: bool,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) -> Selector {
    let list = options(field, insert);
    let initial = selected(field, cell, insert);
    let index = list
        .iter()
        .position(|c| Some(c.1) == initial)
        .map(IndexPath::new);
    let search = list.len() > 8;
    cx.new(|cx| SelectState::new(SearchableVec::new(list), index, w, cx).searchable(search))
}

fn resolve(field: &edit::Field, pick: Pick) -> anyhow::Result<Option<db::Cell>> {
    let edit::Editor::Enum(values) = &field.editor else {
        anyhow::bail!(tr::edit_refresh())
    };
    Ok(match pick {
        Pick::Null => Some(db::Cell::null()),
        Pick::Default if field.defaulted => None,
        Pick::Label(n) => Some(db::Cell::new(
            values
                .get(n)
                .ok_or_else(|| anyhow::anyhow!(tr::edit_refresh()))?
                .clone(),
            db::Kind::Text,
        )),
        _ => anyhow::bail!(tr::edit_enum_value(&field.name)),
    })
}

pub(super) fn value(
    state: &Selector,
    field: &edit::Field,
    cx: &App,
) -> anyhow::Result<Option<db::Cell>> {
    let Some(pick) = state.read(cx).selected_value().copied() else {
        return Ok(None);
    };
    resolve(field, pick)
}

impl Entry {
    pub(super) fn focus(&self, w: &mut Window, cx: &mut Context<Workspace>) {
        if let Some(input) = &self.input {
            input.update(cx, |v, cx| v.focus(w, cx));
        } else if let Some(choice) = &self.choice {
            choice.update(cx, |v, cx| v.focus(w, cx));
        }
    }
}

pub(super) fn control(state: &Selector) -> Select<List> {
    Select::new(state)
        .small()
        .w_full()
        .placeholder(tr::enum_choose())
        .search_placeholder(tr::enum_search())
        .empty(div().p_2().child(tr::catalog_no_matches()))
        .cleanable(false)
}

impl Output {
    pub(in crate::results) fn cell_choice(&self, i: usize, j: usize) -> Option<AnyElement> {
        let active = self.edits.choice.as_ref().filter(|v| v.cell == (i, j))?;
        Some(
            control(&active.state)
                .menu_width(px(280.))
                .into_any_element(),
        )
    }
}

impl Workspace {
    pub(super) fn reset_choice(&mut self, column: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Form(form)) = &mut self.doc_mut().output.edits.modal else {
            return;
        };
        let original = form
            .row
            .and_then(|i| form.original.rows.get(i))
            .map(|r| &r[column]);
        let input = selector(
            &form.target.fields[column],
            original,
            original.is_none(),
            w,
            cx,
        );
        form.fields[column].choice = Some(input);
        form.error = None;
        cx.notify();
    }

    pub(super) fn begin_choice(
        &mut self,
        cell: (usize, usize),
        state: Selector,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let out = &mut self.doc_mut().output;
        out.edits.choice = Some(Active {
            cell,
            state: state.clone(),
        });
        out.edits.notice = None;
        cx.subscribe_in(
            &state,
            w,
            move |s, input, event: &SelectEvent<List>, w, cx| {
                let out = &mut s.doc_mut().output;
                if out
                    .edits
                    .choice
                    .as_ref()
                    .is_none_or(|active| &active.state != input)
                {
                    return;
                }
                out.edits.choice = None;
                let (i, j) = cell;
                let (Some(b), SelectEvent::Confirm(Some(pick))) = (&mut out.edits.buffer, event)
                else {
                    w.focus(&out.grid_focus);
                    cx.notify();
                    return;
                };
                let staged = resolve(&b.target.fields[j], *pick).and_then(|value| {
                    if let Some(cell) = value {
                        b.put_cell(i, j, cell)
                    } else {
                        anyhow::ensure!(b.is_insert(i), tr::edit_refresh());
                        let mut values = b.change(i).map(|c| c.values.clone()).unwrap_or_default();
                        values.remove(&j);
                        b.put(Some(i), values).map(|_| ())
                    }
                });
                match staged {
                    Ok(()) => out.refresh_draft(Some(i), w, cx),
                    Err(err) => {
                        out.error = Some(editor::Problem::message(err.to_string()));
                        w.focus(&out.grid_focus);
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        cx.subscribe_in(&state, w, |s, input, _: &DismissEvent, w, cx| {
            let out = &mut s.doc_mut().output;
            if out
                .edits
                .choice
                .as_ref()
                .is_some_and(|active| &active.state == input)
            {
                out.edits.choice = None;
                if input.read(cx).is_focused(w, cx) {
                    w.focus(&out.grid_focus);
                }
                cx.notify();
            }
        })
        .detach();
        state.update(cx, |v, cx| v.open_menu(w, cx));
        cx.notify();
    }

    pub(super) fn choice_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if e.keystroke.key == "escape" {
            let out = &mut self.doc_mut().output;
            out.edits.choice = None;
            w.focus(&out.grid_focus);
            cx.notify();
            return true;
        }
        false
    }
}
