//! Shared DDL pane for the table designer and the diagram canvas.
use dbhero_ui::{Palette, col, editor_tint, row, toolbar_tint};
use gpui::{prelude::*, *};
use gpui_component::{
    input::{Input, InputState},
    resizable::{resizable_panel, v_resizable},
};

pub(crate) fn header(p: Palette, cx: &App) -> Div {
    row()
        .h(px(38.))
        .px_2()
        .gap_2()
        .flex_none()
        .min_w_0()
        .border_t_1()
        .border_b_1()
        .border_color(p.line)
        .bg(toolbar_tint(p.bar, cx))
        .text_size(px(12.))
}

pub(crate) fn split(
    doc_id: usize,
    body: impl IntoElement,
    header: Div,
    sql: &Entity<InputState>,
    p: Palette,
    cx: &App,
) -> Div {
    let preview = col()
        .size_full()
        .bg(editor_tint(p.bg, cx))
        .child(header)
        .child(
            div().flex_1().min_h_0().pt_1().child(
                Input::new(sql)
                    .disabled(true)
                    .h_full()
                    .w_full()
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false),
            ),
        );
    col().flex_1().child(
        v_resizable(("design-sql-split", doc_id))
            .child(resizable_panel().child(body))
            .child(
                resizable_panel()
                    .size(px(198.))
                    .size_range(px(100.)..px(1400.))
                    .child(preview),
            ),
    )
}
