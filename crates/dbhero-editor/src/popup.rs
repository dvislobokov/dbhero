//! Presentation and interaction for the SQL editor's LSP completion items.
use super::{
    CompletionItem, CompletionTextEdit, DefinitionHost, Documentation, EditorConsole, EditorDoc,
    EditorHost, K, RopeExt, provider,
};
use dbhero_ui::*;
use gpui::{prelude::*, *};
use gpui_component::{
    input::{self, Input, InputEvent, InputState},
    scroll::ScrollableElement,
};
use provider::Trigger;
use std::{cell::Cell, ops::Range, rc::Rc};

const ROW: f32 = 34.;
const MAX_ROWS: usize = 8;
const PAD: f32 = 6.;

#[derive(Default)]
pub struct Completion {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pending: Option<Task<()>>,
    menu: Option<Menu>,
    inserted: Option<EntityId>,
}
impl Completion {
    pub(super) fn ignore_edit(&mut self, editor: EntityId) {
        self.inserted = Some(editor);
    }
    pub fn visible(&self) -> bool {
        self.menu.is_some()
    }
}

struct Menu {
    editor: Entity<InputState>,
    cursor: usize,
    items: Rc<Vec<CompletionItem>>,
    hint: Option<super::signature::Hint>,
    selected: usize,
    scroll: UniformListScrollHandle,
    signatures: ScrollHandle,
    mouse: Point<Pixels>,
    anchor: Bounds<Pixels>,
}

fn edit(item: &CompletionItem) -> Option<&lsp_types::TextEdit> {
    match item.text_edit.as_ref()? {
        CompletionTextEdit::Edit(edit) => Some(edit),
        _ => None,
    }
}

fn edit_range(item: &CompletionItem, input: &InputState) -> Option<Range<usize>> {
    let range = edit(item)?.range;
    let text = input.text();
    let start = text.offset_to_offset_utf16(text.position_to_offset(&range.start));
    let end = text.offset_to_offset_utf16(text.position_to_offset(&range.end));
    Some(start..end)
}

pub trait CompletionHost: EditorHost {
    fn dismiss_completion(&mut self, cx: &mut Context<Self>) {
        self.completion_mut().pending = None;
        if self.completion_mut().menu.take().is_some() {
            cx.notify();
        }
    }

    fn completion_event(
        &mut self,
        event: &InputEvent,
        editor: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Blur => self.dismiss_completion(cx),
            InputEvent::Change => {
                let inserted = self.completion_mut().inserted.take() == Some(editor.entity_id());
                let input = editor.read(cx);
                if !self.options(cx).auto_suggest || input.cursor_position().character == 0 {
                    self.dismiss_completion(cx);
                } else if input.focus_handle(cx).is_focused(w) {
                    self.lookup_completion(
                        if inserted {
                            Trigger::Arguments
                        } else {
                            Trigger::Auto
                        },
                        w,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    fn request_completion(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.lookup_completion(Trigger::Manual, w, cx);
    }
    fn request_signature(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.completion_mut().menu
            && menu.editor.read(cx).cursor() == menu.cursor
            && let Some(hint) = &mut menu.hint
            && hint.count() > 1
        {
            hint.cycle();
            cx.notify();
            return;
        }
        self.lookup_completion(Trigger::Arguments, w, cx);
    }
    fn lookup_completion(&mut self, trigger: Trigger, w: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc();
        let Some(c) = doc.sql_console() else {
            return self.dismiss_completion(cx);
        };
        if c.show_history() {
            return self.dismiss_completion(cx);
        }
        let editor = c.editor().clone();
        let id = doc.id();
        let selection_ok = editor.update(cx, |v, cx| {
            if v.marked_text_range(w, cx).is_some() {
                return false;
            }
            v.focus(w, cx);
            v.selected_text_range(false, w, cx)
                .is_some_and(|s| s.range.is_empty())
        });
        if !selection_ok {
            return self.dismiss_completion(cx);
        }
        let input = editor.read(cx);
        let cursor = input.cursor();
        let task = provider::candidates(cx.weak_entity(), id, input.text(), cursor, trigger, cx);
        // Keep the list painted while the same token is being completed.
        // An older text edit must never be applied to a newer document.
        if let Some(menu) = &self.completion().menu {
            let pos = input.cursor_position();
            if menu.editor != editor
                || menu.hint.is_none()
                    && !menu.items.first().and_then(edit).is_some_and(|e| {
                        e.range.start.line == pos.line && e.range.start.character <= pos.character
                    })
            {
                self.dismiss_completion(cx);
            }
        }
        self.completion_mut().pending = Some(cx.spawn_in(w, async move |view, cx| {
            let provider::Lookup { items, mut hint } = task.await;
            let _ = cx.update(|w, cx| {
                view.update(cx, |s, cx| {
                    s.completion_mut().pending = None;
                    if let Some(old) = s.completion_mut().menu.take() {
                        if let (Some(next), Some(previous)) = (&mut hint, &old.hint) {
                            next.carry_selection(previous);
                        }
                        cx.notify();
                    }
                    if items.is_empty() && hint.is_none()
                        || s.doc().id() != id
                        || !editor.read(cx).focus_handle(cx).is_focused(w)
                        || editor.read(cx).cursor() != cursor
                    {
                        return;
                    }
                    let bounds = s.completion().bounds.get();
                    let anchor = editor.update(cx, |v, cx| {
                        if v.marked_text_range(w, cx).is_some() {
                            return None;
                        }
                        let start = items
                            .first()
                            .and_then(|item| edit_range(item, v))
                            .map(|r| r.start)
                            .unwrap_or_else(|| v.text().offset_to_offset_utf16(cursor));
                        // Align the first letter with the start of the token, even as the prefix grows.
                        v.bounds_for_range(start..start, bounds, w, cx)
                    });
                    let Some(mut anchor) = anchor else {
                        return;
                    };
                    anchor.origin.y = anchor
                        .origin
                        .y
                        .min(bounds.bottom() - anchor.size.height)
                        .max(bounds.top());
                    anchor.origin.x = anchor.origin.x.min(bounds.right()).max(bounds.left());
                    s.completion_mut().menu = Some(Menu {
                        editor,
                        items: Rc::new(items),
                        hint,
                        cursor,
                        selected: 0,
                        scroll: UniformListScrollHandle::new(),
                        signatures: ScrollHandle::new(),
                        mouse: w.mouse_position(),
                        anchor,
                    });
                    cx.notify();
                })
            });
        }));
    }

    fn accept_completion(&mut self, ix: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.completion().pending.is_some() {
            return;
        }
        let Some(menu) = self.completion_mut().menu.take() else {
            return;
        };
        cx.notify();
        let Some(item) = menu.items.get(ix) else {
            return;
        };
        let Some(edit) = edit(item) else { return };
        let id = menu.editor.entity_id();
        menu.editor.update(cx, |input, cx| {
            if input.cursor() != menu.cursor || input.marked_text_range(w, cx).is_some() {
                return;
            }
            let Some(range) = edit_range(item, input) else {
                return;
            };
            self.completion_mut().inserted = Some(id);
            input.replace_text_in_range(Some(range), &edit.new_text, w, cx);
            input.focus(w, cx);
        });
    }

    fn navigate(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.completion_mut().menu.as_mut() else {
            return;
        };
        if menu.items.is_empty() {
            self.dismiss_completion(cx);
            return;
        }
        menu.selected =
            (menu.selected as isize + delta).rem_euclid(menu.items.len() as isize) as usize;
        menu.signatures.set_offset(Point::default());
        menu.mouse = w.mouse_position();
        menu.scroll.scroll_to_item(
            menu.selected,
            if delta > 0 {
                ScrollStrategy::Bottom
            } else {
                ScrollStrategy::Top
            },
        );
        cx.stop_propagation();
        cx.notify();
    }

    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.completion().menu
            && !menu.items.is_empty()
            && self.completion().pending.is_none()
            && menu.editor.read(cx).cursor() == menu.cursor
        {
            cx.stop_propagation();
            w.prevent_default();
            self.accept_completion(menu.selected, w, cx);
        }
    }

    fn editor_input(&self, editor: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let target = self.completion().bounds.clone();
        let area = col()
            .flex_1()
            .relative()
            .child(
                canvas(move |bounds, _, _| target.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                Input::new(editor)
                    .appearance(false)
                    .h_full()
                    .p_0()
                    .font_family(dbhero_ui::code_font())
                    .text_size(gpui_component::Theme::global(cx).mono_font_size),
            );
        col()
            .flex_1()
            .px(px(12.))
            .py(px(16.))
            .bg(editor_tint(self.palette().bg, cx))
            .child(area)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    if e.modifiers.secondary() && e.click_count == 1 {
                        s.go_to_object(w, cx);
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|s, _, _, cx| s.dismiss_completion(cx)))
            .capture_action(cx.listener(|s, _: &input::MoveUp, w, cx| s.navigate(-1, w, cx)))
            .capture_action(cx.listener(|s, _: &input::MoveDown, w, cx| s.navigate(1, w, cx)))
            .capture_action(cx.listener(|s, e: &input::Enter, w, cx| {
                s.dismiss_completion(cx);
                // GPUI dispatches the bound action before the parent key-down handler.
                if e.secondary {
                    cx.stop_propagation();
                    w.prevent_default();
                    if w.modifiers().shift {
                        s.run_script(w, cx);
                    } else {
                        s.run_current(w, cx);
                    }
                }
            }))
            .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| s.confirm(w, cx)))
            .capture_action(cx.listener(|s, _: &input::Escape, _, cx| {
                if s.completion().visible() {
                    cx.stop_propagation();
                } else if s.doc().busy() {
                    s.stop_current(cx);
                    cx.stop_propagation();
                }
                s.dismiss_completion(cx);
            }))
            .capture_action(cx.listener(|s, _: &input::MoveLeft, _, cx| s.dismiss_completion(cx)))
            .capture_action(cx.listener(|s, _: &input::MoveRight, _, cx| s.dismiss_completion(cx)))
            .capture_action(cx.listener(|s, _: &input::MoveHome, _, cx| s.dismiss_completion(cx)))
            .capture_action(cx.listener(|s, _: &input::MoveEnd, _, cx| s.dismiss_completion(cx)))
            .capture_action(cx.listener(|s, _: &input::MovePageUp, _, cx| s.dismiss_completion(cx)))
            .capture_action(
                cx.listener(|s, _: &input::MovePageDown, _, cx| s.dismiss_completion(cx)),
            )
            .capture_action(cx.listener(|s, _: &input::SelectAll, _, cx| s.dismiss_completion(cx)))
    }

    fn completion_menu(&self, w: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.completion().menu.as_ref()?;
        if !menu.editor.read(cx).focus_handle(cx).is_focused(w)
            || (self.completion().pending.is_none() && menu.editor.read(cx).cursor() != menu.cursor)
        {
            return None;
        }
        let p = self.palette();
        let screen = w.viewport_size();
        let mut width = menu_width(&menu.items, screen.width);
        if let Some(h) = &menu.hint {
            width = width.max(
                px((h.label().chars().count() as f32 * 8.6 + 120.).min(760.))
                    .min(screen.width - px(24.)),
            );
        }
        let details = menu
            .items
            .get(menu.selected)
            .and_then(|item| description(item, width, p, &menu.signatures));
        let foot_h = px(if details.is_some() { 120. } else { 0. })
            + px(if menu.hint.is_some() { 42. } else { 0. });
        let above = menu.anchor.top() - px(12.);
        let below = screen.height - menu.anchor.bottom() - px(12.);
        let desired_rows = menu.items.len().min(MAX_ROWS);
        let flip = below < px(ROW * desired_rows as f32 + 2. * PAD + 2.) + foot_h && above > below;
        let space = if flip { above } else { below };
        let rows_h =
            px(ROW * desired_rows as f32).min((space - foot_h - px(2. * PAD + 2.)).max(px(ROW)));
        let items = menu.items.clone();
        let selected = menu.selected;
        let list = uniform_list(
            "choices",
            items.len(),
            cx.processor(move |_, visible: Range<usize>, _, cx| {
                visible
                    .map(|ix| choice_row(&items[ix], ix, selected == ix, p, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(menu.scroll.clone())
        .size_full();
        let panel = col()
            .id("sql-completion")
            .w(width)
            .bg(popup_tint(p.panel, cx))
            .text_color(p.text)
            .border_1()
            .border_color(if self.light() {
                rgb(0xc3cbd6)
            } else {
                rgb(0x454954)
            })
            .rounded(px(8.))
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .children(
                menu.hint
                    .as_ref()
                    .map(|hint| argument_row(hint, width, p, !menu.items.is_empty(), cx)),
            )
            .when(!menu.items.is_empty(), |panel| {
                panel.child(
                    div()
                        .relative()
                        .h(rows_h)
                        .my(px(PAD))
                        .px(px(PAD))
                        .child(list)
                        .vertical_scrollbar(&menu.scroll),
                )
            })
            .children(details)
            .on_mouse_down_out(cx.listener(|s, _, _, cx| s.dismiss_completion(cx)));
        let origin = point(
            menu.anchor.left() - px(42.),
            if flip {
                menu.anchor.top() - px(5.)
            } else {
                menu.anchor.bottom() + px(5.)
            },
        );
        Some(
            deferred(
                anchored()
                    .position(origin)
                    .anchor(if flip {
                        Corner::BottomLeft
                    } else {
                        Corner::TopLeft
                    })
                    .snap_to_window_with_margin(px(8.))
                    .child(gpui_component::animation::appear(panel, cx)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}
impl<V: EditorHost> CompletionHost for V {}

fn argument_row<V: EditorHost>(
    hint: &super::signature::Hint,
    width: Pixels,
    p: Palette,
    list: bool,
    cx: &mut Context<V>,
) -> Div {
    use gpui_component::tooltip::Tooltip;
    let other = hint.count() > 1;
    let margin = if other { 136. } else { 58. };
    let (label, range) = hint.display(((f32::from(width) - margin) / 8.6) as usize);
    let highlighted = StyledText::new(label).with_highlights([(
        range,
        HighlightStyle {
            color: Some(p.blue.into()),
            font_weight: Some(FontWeight::BOLD),
            background_color: Some(p.selected.into()),
            ..Default::default()
        },
    )]);
    let full = hint.label().to_owned();
    row()
        .flex_none()
        .h(px(42.))
        .px_3()
        .gap_2()
        .when(list, |r| r.border_b_1().border_color(p.line))
        .child(glyph("function").text_color(p.blue))
        .child(
            div()
                .id("current-argument")
                .min_w_0()
                .flex_1()
                .truncate()
                .font_family(dbhero_ui::code_font())
                .text_size(px(14.))
                .child(highlighted)
                .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx)),
        )
        .when(other, |r| {
            r.child(
                p.button(
                    "next-signature",
                    "right",
                    format!("{}/{}", hint.number(), hint.count()),
                )
                .tooltip(|w, cx| Tooltip::new(dbhero_core::i18n::next_signature()).build(w, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        s.request_signature(w, cx);
                    }),
                ),
            )
        })
}

fn documentation(item: &CompletionItem) -> Option<&str> {
    match item.documentation.as_ref()? {
        Documentation::String(s) => Some(s),
        Documentation::MarkupContent(markup) => Some(&markup.value),
    }
}

fn menu_width(items: &[CompletionItem], screen: Pixels) -> Pixels {
    let chars = items
        .iter()
        .map(|item| {
            let row = item.label.chars().count()
                + item.detail.as_deref().unwrap_or_default().chars().count();
            let signature = documentation(item)
                .unwrap_or_default()
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0);
            row.max(signature)
        })
        .max()
        .unwrap_or(0);
    px((chars as f32 * 8.6 + 82.).clamp(440., 690.)).min(screen - px(24.))
}

fn symbol(kind: Option<K>, p: Palette) -> (&'static str, Rgba) {
    match kind {
        Some(K::FUNCTION | K::METHOD) => (
            "function",
            if p.light {
                rgb(0x7244bd)
            } else {
                rgb(0xc4a2ff)
            },
        ),
        Some(K::CLASS) => ("grid", p.good),
        Some(K::MODULE) => ("schema", p.blue),
        Some(K::TYPE_PARAMETER) => ("types", p.good),
        Some(K::FIELD) => ("columns", p.blue),
        Some(K::KEYWORD) => (
            "code",
            if p.light {
                rgb(0x955604)
            } else {
                rgb(0xf3be73)
            },
        ),
        _ => ("doc", p.blue),
    }
}
fn choice_row<V: EditorHost>(
    item: &CompletionItem,
    ix: usize,
    selected: bool,
    p: Palette,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let (icon, tint) = symbol(item.kind, p);
    let len = item.filter_text.as_ref().map_or(0, String::len);
    let highlights = (len > 0).then(|| {
        (
            0..len,
            HighlightStyle {
                color: Some(p.blue.into()),
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            },
        )
    });
    let label = StyledText::new(item.label.clone()).with_highlights(highlights);
    let detail = item.detail.as_deref().unwrap_or_default();
    row()
        .id(("choice", ix))
        .h(px(ROW))
        .w_full()
        .rounded(px(4.))
        .px(px(10.))
        .gap(px(10.))
        .cursor_pointer()
        .when(selected, |d| d.bg(p.selected))
        .child(glyph(icon).size(px(17.)).text_color(tint))
        .child(
            div()
                .font_family(dbhero_ui::code_font())
                .text_size(px(15.))
                .min_w_0()
                .flex_1()
                .truncate()
                .child(label),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(if selected { p.text } else { p.muted })
                .max_w(relative(0.40))
                .truncate()
                .child(detail.to_owned()),
        )
        .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
            if let Some(menu) = &mut s.completion_mut().menu
                && e.position != menu.mouse
            {
                menu.mouse = e.position;
                if ix != menu.selected && ix < menu.items.len() {
                    menu.selected = ix;
                    menu.signatures.set_offset(Point::default());
                    cx.notify();
                }
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                s.accept_completion(ix, w, cx);
            }),
        )
}

// Prefer argument boundaries. Very long identifiers still need a UTF-8 safe fallback.
fn wrap(text: &str, limit: usize) -> String {
    let mut result = String::new();
    for (index, mut line) in text.split('\n').enumerate() {
        if index != 0 {
            result.push('\n');
        }
        while let Some((end, _)) = line.char_indices().nth(limit) {
            let chunk = &line[..end];
            let at = chunk
                .rfind(", ")
                .map(|i| i + 2)
                .or_else(|| chunk.rfind(' ').map(|i| i + 1))
                .unwrap_or(end);
            result.push_str(&line[..at]);
            result.push('\n');
            line = &line[at..];
        }
        result.push_str(line);
    }
    result
}

fn format_signature(line: &str) -> String {
    if let Some((call, result)) = line.trim_end().rsplit_once(") ")
        && !result.starts_with('/')
    {
        return format!("{call}) → {result}");
    }
    line.to_owned()
}

fn description(
    item: &CompletionItem,
    width: Pixels,
    p: Palette,
    scroll: &ScrollHandle,
) -> Option<AnyElement> {
    let detail = item.detail.as_deref().unwrap_or_default();
    let width = f32::from(width);
    let long_detail = detail.chars().count() as f32 * 7.5 > width * 0.36;
    let long_row =
        item.label.chars().count() as f32 * 8.6 + detail.chars().count() as f32 * 7.5 + 70. > width;
    let mut lines = match documentation(item) {
        Some(text) => text
            .lines()
            .map(format_signature)
            .collect::<Vec<_>>()
            .join("\n"),
        None if long_row || long_detail => item.label.clone(),
        None => return None,
    };
    if (long_detail || long_row && item.documentation.is_none()) && !detail.is_empty() {
        lines.push('\n');
        lines.push_str(detail);
    }
    let limit = ((width - 42.) / 8.4).max(10.) as usize;
    let lines = wrap(&lines, limit);
    let mut highlights = vec![];
    for (i, _) in lines.match_indices(&item.label) {
        highlights.push((
            i..i + item.label.len(),
            HighlightStyle {
                color: Some(p.blue.into()),
                ..Default::default()
            },
        ));
    }

    let signature = StyledText::new(lines).with_highlights(highlights);
    Some(
        div()
            .border_t_1()
            .border_color(p.line)
            .bg(p.bar)
            .rounded_bl(px(7.))
            .rounded_br(px(7.))
            .relative()
            .child(
                div()
                    .id("signatures")
                    .max_h(px(116.))
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .px(px(16.))
                    .py(px(10.))
                    .font_family(dbhero_ui::code_font())
                    .line_height(px(21.))
                    .text_size(px(14.))
                    .child(signature),
            )
            .vertical_scrollbar(scroll)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{CompletionItem, Documentation, format_signature, menu_width, px, wrap};

    #[test]
    fn width_fits_the_example_and_grows_with_signatures_within_window() {
        let mut item = CompletionItem {
            label: "pg_type_is_visible".into(),
            detail: Some("pg_catalog · boolean".into()),
            ..Default::default()
        };
        let width =
            |item: &CompletionItem, screen| menu_width(std::slice::from_ref(item), px(screen));
        assert!(width(&item, 900.) >= px(440.));
        item.documentation = Some(Documentation::String("x".repeat(200)));
        assert_eq!(width(&item, 900.), px(690.));
        assert_eq!(width(&item, 400.), px(376.));
    }

    #[test]
    fn signature_wrap_preserves_arguments_and_unicode_identifiers() {
        let line = "f(integer, text, boolean)";
        assert_eq!(wrap(line, 14), "f(integer, \ntext, boolean)");
        let long = "тест_длинное_имя(число) → тип";
        let result = wrap(long, 8);
        assert!(result.lines().all(|l| l.chars().count() <= 8));
        assert_eq!(result.replace('\n', ""), long);
        assert_eq!(wrap("foo()\nfoo(i)", 8), "foo()\nfoo(i)");
    }

    #[test]
    fn signatures_show_each_return_type_and_preserve_examples() {
        assert_eq!(
            format_signature("pg_typeof(\"any\") regtype"),
            "pg_typeof(\"any\") → regtype"
        );
        assert_eq!(format_signature("f(int) SETOF text"), "f(int) → SETOF text");
        assert_eq!(
            format_signature("COUNT(*) / COUNT(expression)"),
            "COUNT(*) / COUNT(expression)"
        );
    }
}
