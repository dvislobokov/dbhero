//! Bound inputs and searchable lists. Values are indices into the loaded
//! snapshot, never reparsed from a translated label or account display name.
use super::*;
use gpui_component::IndexPath;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Field {
    Name,
    DataType,
    DefaultValue,
    TypePicker,
    IndexColumn,
    Parent,
    Owner,
    Grantee,
}

#[derive(Clone)]
pub(super) struct OptionRow(pub usize, pub String);
impl SelectItem for OptionRow {
    type Value = usize;
    fn title(&self) -> SharedString {
        self.1.clone().into()
    }
    fn value(&self) -> &usize {
        &self.0
    }
}

pub(super) enum Spec {
    Text(Field, String, &'static str, bool),
    List(Field, Vec<OptionRow>, Option<usize>),
}

type Choices = SearchableVec<OptionRow>;

#[derive(Default)]
pub(super) struct Controls {
    text: HashMap<Field, (Entity<InputState>, bool)>,
    first: Option<Entity<InputState>>,
    lists: HashMap<Field, Entity<SelectState<Choices>>>,
}

impl Controls {
    pub fn first(&self) -> Option<&Entity<InputState>> {
        self.first.as_ref()
    }

    pub fn new(
        editor: &Editor,
        generation: usize,
        w: &mut Window,
        cx: &mut Context<Dialog>,
    ) -> Self {
        let specs = match editor {
            Editor::Table(table) => table.specs(),
            Editor::Access(access) => access.specs(),
        };
        let mut fields = Self::default();
        for spec in specs {
            match spec {
                Spec::Text(field, value, placeholder, enabled) => {
                    let input = cx.new(|cx| {
                        InputState::new(w, cx)
                            .placeholder(placeholder)
                            .default_value(value)
                    });
                    if enabled {
                        fields.first.get_or_insert_with(|| input.clone());
                        cx.subscribe_in(&input, w, move |v, input, event: &InputEvent, w, cx| {
                            if !v.editing()
                                || v.generation != generation
                                || !matches!(event, InputEvent::Change)
                            {
                                return;
                            }
                            let value = input.read(cx).value().to_string();
                            match v.editor.as_mut() {
                                Some(Editor::Table(t)) => t.set_text(field, value),
                                Some(Editor::Access(a)) if field == Field::Name => a.name = value,
                                _ => return,
                            }
                            v.update_preview(w, cx);
                        })
                        .detach();
                    }
                    fields.text.insert(field, (input, enabled));
                }
                Spec::List(field, rows, selected) => {
                    let index = selected
                        .and_then(|id| rows.iter().position(|row| row.0 == id))
                        .map(IndexPath::new);
                    let searchable = rows.len() > 7;
                    let select = cx.new(|cx| {
                        SelectState::new(SearchableVec::new(rows), index, w, cx)
                            .searchable(searchable)
                    });
                    cx.subscribe_in(
                        &select,
                        w,
                        move |v, _, event: &SelectEvent<Choices>, w, cx| {
                            if !v.editing() || v.generation != generation {
                                return;
                            }
                            let SelectEvent::Confirm(Some(index)) = event else {
                                return;
                            };
                            match v.editor.as_mut() {
                                Some(Editor::Table(t)) => t.choose(field, *index),
                                Some(Editor::Access(a)) => a.choose(field, *index),
                                None => return,
                            }
                            v.rebuild(false, w, cx);
                        },
                    )
                    .detach();
                    fields.lists.insert(field, select);
                }
            }
        }
        fields
    }

    pub fn has(&self, field: Field) -> bool {
        self.lists.contains_key(&field) || self.text.contains_key(&field)
    }

    pub fn input(&self, field: Field) -> Input {
        let (input, enabled) = &self.text[&field];
        Input::new(input)
            .small()
            .disabled(!enabled)
            .flex_1()
            .min_w_0()
    }

    pub fn select(&self, field: Field, placeholder: &'static str) -> Select<Choices> {
        Select::new(&self.lists[&field])
            .small()
            .flex_1()
            .min_w_0()
            .when(field == Field::TypePicker, |s| s.menu_width(px(320.)))
            .placeholder(placeholder)
            .search_placeholder(ddl::search())
    }
}

pub(super) fn line(label: &'static str) -> Div {
    row()
        .w_full()
        .min_h(px(32.))
        .gap_3()
        .flex_none()
        .child(div().w(px(144.)).flex_none().child(label))
}

pub(super) fn note(p: Palette, text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .text_color(p.muted)
        .flex_none()
        .child(text.into())
}

pub(super) fn heading(p: Palette, text: impl Into<SharedString>) -> Div {
    row()
        .mt_2()
        .flex_none()
        .child(bold(text))
        .child(div().flex_1().h(px(1.)).bg(p.line))
}

pub(super) fn properties(scroll: &ScrollHandle) -> Stateful<Div> {
    col()
        .id("admin-fields")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p_4()
        .gap_2()
}
