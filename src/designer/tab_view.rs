use super::tab::{
    ColumnRow, DesignerAction, DesignerToggle, IndexRow, Model, Section, TableDesigner,
};
use crate::Workspace;
use dbhero_core::i18n as tr;
use dbhero_ui::*;
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    tooltip::Tooltip,
};

struct ColumnInfo {
    not_null: bool,
    primary: bool,
    identity: bool,
    can_rename: bool,
    can_type: bool,
    can_default: bool,
    can_not_null: bool,
    can_drop: bool,
}

fn column_info(d: &TableDesigner, i: usize) -> ColumnInfo {
    match &d.model {
        Some(Model::Alter(m)) => {
            let c = &m.columns[i];
            ColumnInfo {
                not_null: c.not_null,
                primary: c.primary,
                identity: false,
                can_rename: c.original.is_none() || c.can_rename,
                can_type: c.original.is_none() || c.can_modify,
                can_default: c.original.is_none() || c.can_default,
                can_not_null: c.original.is_none() || c.can_modify,
                can_drop: c.original.is_none() || c.can_drop,
            }
        }
        Some(Model::New(m)) => {
            let c = &m.columns[i];
            ColumnInfo {
                not_null: c.not_null,
                primary: d.primary.get(i).copied().unwrap_or(false),
                identity: !c.identity.is_empty(),
                can_rename: true,
                can_type: true,
                can_default: true,
                can_not_null: true,
                can_drop: true,
            }
        }
        None => ColumnInfo {
            not_null: false,
            primary: false,
            identity: false,
            can_rename: false,
            can_type: false,
            can_default: false,
            can_not_null: false,
            can_drop: false,
        },
    }
}

fn column_names(d: &TableDesigner) -> Vec<(usize, String)> {
    match &d.model {
        Some(Model::Alter(m)) => m
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.name.clone()))
            .collect(),
        Some(Model::New(m)) => m
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.name.clone()))
            .collect(),
        None => Vec::new(),
    }
}

fn index_columns(d: &TableDesigner, i: usize) -> Vec<String> {
    let names = column_names(d);
    if let Some(Model::Alter(m)) = &d.model
        && let Some(idx) = m.indexes.get(i)
        && idx.original.is_some()
    {
        return idx.columns.clone();
    }
    d.index_fields
        .get(i)
        .map(|fields| {
            fields
                .iter()
                .filter_map(|&c| names.get(c).map(|(_, name)| name.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn index_available(d: &TableDesigner, i: usize) -> Vec<(usize, String)> {
    let used = d.index_fields.get(i).cloned().unwrap_or_default();
    column_names(d)
        .into_iter()
        .filter(|(c, name)| !name.trim().is_empty() && !used.contains(c))
        .collect()
}

fn separator(p: Palette) -> Div {
    div().w_px().h(px(18.)).bg(p.line).flex_none().mx_1()
}

// The header and the body share the same tracks and one horizontal scroller.
const NUMBER: f32 = 40.;
const DATA_TYPE: f32 = 178.;
const PK: f32 = 48.;
const NOT_NULL: f32 = 86.;
const AUTO: f32 = 66.;
const REMOVE: f32 = 38.;
const UNIQUE: f32 = 110.;

fn grid_header(p: Palette, cx: &App) -> Div {
    row()
        .h(px(32.))
        .gap_0()
        .flex_none()
        .bg(panel_tint(p.bar, cx))
        .border_b_1()
        .border_color(p.line)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.muted)
}

fn grid_cell(p: Palette) -> Div {
    row().gap_0().h_full().border_r_1().border_color(p.line)
}

fn fixed_cell(p: Palette, width: f32) -> Div {
    grid_cell(p).w(px(width)).flex_none().justify_center()
}

fn text_cell(p: Palette) -> Div {
    grid_cell(p).flex_1().min_w_0()
}

fn field_cell(p: Palette, slot: Div, field: &super::tab::Bound, editable: bool, cx: &App) -> Div {
    let input = &field.input;
    if !editable {
        let value = input.read(cx).value();
        return slot.child(
            div()
                .flex_1()
                .mx_2()
                .min_w_0()
                .truncate()
                .text_color(p.muted)
                .child(if value.is_empty() {
                    "—".into()
                } else {
                    value
                }),
        );
    }
    slot.child(
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .border_1()
            .border_color(rgba(0x00000000))
            .track_focus(&input.focus_handle(cx))
            .focus(|s| s.bg(p.selected).border_color(p.blue))
            .child(Input::new(input).small().appearance(false).px_2()),
    )
}

impl Workspace {
    pub(crate) fn designer_page(&self, d: &TableDesigner, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let doc_id = self.doc().id;
        let page = col().flex_1().size_full().min_h_0().bg(p.bg);
        let bar = self.designer_bar(d, doc_id, cx);
        if d.model.is_none() {
            let body = if let Some(error) = &d.loading_error {
                col()
                    .p_6()
                    .gap_3()
                    .child(div().text_color(p.bad).child(error.clone()))
                    .child(
                        p.button("designer-retry", "refresh", tr::designer_retry())
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.designer_action(doc_id, DesignerAction::Retry, w, cx)
                            })),
                    )
            } else {
                row()
                    .p_6()
                    .gap_2()
                    .child(glyph("time").text_color(p.muted))
                    .child(div().text_color(p.muted).child(tr::designer_loading()))
            };
            return page.child(bar).child(body);
        }
        let body = match d.section {
            Section::Columns => self.designer_columns(d, doc_id, cx).into_any_element(),
            Section::Indexes => self.designer_indexes(d, doc_id, cx).into_any_element(),
        };
        let header = self.designer_sql(d, doc_id, cx);
        let body = col()
            .flex_1()
            .child(body)
            .child(self.designer_notices(d, cx));
        let editor = if d.preview_collapsed || d.preview_sql.is_empty() {
            col().flex_1().child(body).child(header)
        } else {
            super::preview::split(doc_id, body, header, &d.preview, p, cx)
        };
        page.child(bar)
            .child(self.designer_sections(d, doc_id, cx))
            .child(editor)
    }

    fn designer_bar(
        &self,
        d: &TableDesigner,
        doc_id: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let mut bar = p
            .strip()
            .id("designer-bar")
            .h(px(46.))
            .px_3()
            .gap_2()
            .bg(toolbar_tint(p.bar, cx))
            .overflow_x_scroll()
            .child(glyph("grid").text_color(p.blue))
            .when(!d.schema.is_empty(), |bar| {
                bar.child(
                    div()
                        .max_w(px(170.))
                        .truncate()
                        .text_color(p.muted)
                        .child(d.schema.clone()),
                )
                .child(glyph("right").size(px(13.)).text_color(p.muted))
            });
        if let Some(bound) = &d.table_name {
            bar = bar.child(
                div().w(px(250.)).min_w(px(128.)).child(
                    Input::new(&bound.input)
                        .small()
                        .disabled(!d.can_rename_table() || d.applying),
                ),
            );
        } else {
            return bar.child(bold(d.display_name()));
        }
        if d.locked() && !d.read_only() {
            bar = bar.child(
                div()
                    .id("designer-locked")
                    .flex_none()
                    .child(glyph("shield").text_color(p.muted))
                    .tooltip(|w, cx| Tooltip::new(tr::designer_locked()).build(w, cx)),
            );
        }
        bar = bar.child(div().flex_1());
        if d.dirty() && !d.applying {
            bar = bar.child(
                p.button("designer-revert", "undo", tr::designer_clear())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.designer_action(doc_id, DesignerAction::Revert, w, cx)
                    })),
            );
        }
        let apply_label = match (d.is_new(), d.applying) {
            (true, false) => tr::designer_create(),
            (true, true) => tr::designer_creating(),
            (false, false) => tr::designer_apply(),
            (false, true) => tr::designer_applying(),
        };
        bar.child(
            p.primary_button("designer-apply", apply_label)
                .h(px(30.))
                .px_3()
                .when_else(
                    d.can_apply(),
                    |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.designer_action(doc_id, DesignerAction::Apply, w, cx)
                        }))
                    },
                    |b| b.opacity(0.5).cursor_default(),
                ),
        )
    }

    fn designer_sections(
        &self,
        d: &TableDesigner,
        doc_id: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let section = |id: &'static str, icon, label: &'static str, kind, count: usize| {
            let active = d.section == kind;
            let ink = if active { p.blue } else { p.muted };
            row()
                .id(id)
                .debug_selector(move || id.to_string())
                .h_full()
                .gap_1p5()
                .px_3()
                .flex_none()
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { p.blue } else { rgba(0x00000000) })
                .hover(|style| style.bg(p.hover))
                .child(glyph(icon).text_color(ink))
                .child(bold(label).text_color(if active { p.text } else { p.muted }))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(ink)
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.designer_action(doc_id, DesignerAction::Section(kind), w, cx)
                }))
        };
        let mut bar = p
            .strip()
            .id("designer-sections")
            .h(px(38.))
            .gap_0()
            .px_2()
            .bg(panel_tint(p.panel, cx))
            .overflow_x_scroll()
            .child(section(
                "designer-tab-columns",
                "columns",
                tr::designer_columns(),
                Section::Columns,
                d.rows.len(),
            ))
            .child(section(
                "designer-tab-indexes",
                "index",
                tr::designer_indexes(),
                Section::Indexes,
                d.index_rows.len(),
            ))
            .child(div().flex_1().min_w(px(8.)));
        let add =
            |id: &'static str, label: &'static str, action| {
                p.button(id, "plus", label)
                    .debug_selector(move || id.to_string())
                    .text_color(p.blue)
                    .when_else(
                        !d.applying,
                        |b| {
                            b.on_click(cx.listener(move |s, _, w, cx| {
                                s.designer_action(doc_id, action, w, cx)
                            }))
                        },
                        |b| b.opacity(0.45).cursor_default(),
                    )
            };
        match d.section {
            Section::Columns if d.can_alter() => {
                bar = bar
                    .child(add(
                        "designer-add-column",
                        tr::designer_add_column(),
                        DesignerAction::AddColumn,
                    ))
                    .child(separator(p))
                    .child(
                        p.button("designer-add-id", "key", tr::designer_short_id())
                            .tooltip(|w, cx| Tooltip::new(tr::designer_add_id()).build(w, cx))
                            .when_else(
                                !d.applying,
                                |b| {
                                    b.on_click(cx.listener(move |s, _, w, cx| {
                                        s.designer_action(doc_id, DesignerAction::AddId, w, cx)
                                    }))
                                },
                                |b| b.opacity(0.45).cursor_default(),
                            ),
                    );
            }
            Section::Indexes if d.can_index() => {
                bar = bar.child(add(
                    "designer-add-index",
                    tr::designer_add_index(),
                    DesignerAction::AddIndex,
                ));
            }
            _ => {}
        }
        bar
    }

    fn designer_notice(&self, text: impl Into<SharedString>, color: Rgba) -> Div {
        let p = self.palette();
        row()
            .px_3()
            .py_1()
            .gap_2()
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .child(glyph("shield").text_color(color))
            .child(div().text_xs().text_color(color).child(text.into()))
    }

    fn designer_notices(&self, d: &TableDesigner, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let mut notices = col().flex_none().gap_0().bg(panel_tint(p.panel, cx));
        if d.read_only() {
            notices = notices.child(self.designer_notice(tr::designer_readonly(), p.muted));
        }
        if d.destructive {
            notices = notices.child(self.designer_notice(tr::designer_destructive(), p.bad));
        }
        if let Some((first, rest)) = d.warnings.split_first() {
            let doc_id = d.doc_id;
            let expanded = d.warnings_expanded;
            let summary = row()
                .px_3()
                .gap_2()
                .min_h(px(32.))
                .flex_none()
                .text_size(px(12.))
                .text_color(p.muted)
                .border_t_1()
                .border_color(p.line)
                .child(glyph("shield").text_color(p.muted))
                .child(div().flex_1().min_w_0().child(first.clone()))
                .when(!rest.is_empty(), |bar| {
                    bar.child(
                        p.button(
                            "designer-warnings",
                            if expanded { "down" } else { "right" },
                            tr::designer_warnings(d.warnings.len()),
                        )
                        .text_color(p.blue)
                        .px_1()
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.designer_action(doc_id, DesignerAction::ToggleWarnings, w, cx)
                        })),
                    )
                });
            notices = notices.child(summary);
            if expanded && !rest.is_empty() {
                notices = notices.child(
                    col()
                        .id("designer-warning-list")
                        .max_h(px(95.))
                        .overflow_y_scroll()
                        .pl_9()
                        .pr_3()
                        .pb_2()
                        .gap_1()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .children(
                            rest.iter()
                                .map(|message| div().flex_none().child(message.clone())),
                        ),
                );
            }
        }
        if let Some(error) = &d.error {
            notices = notices.child(self.designer_notice(error.clone(), p.bad));
        }
        notices
    }

    fn designer_columns(&self, d: &TableDesigner, doc_id: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let is_new = d.is_new();
        let flag_header = |id: &'static str, w, text: &'static str, tip: &'static str| {
            fixed_cell(p, w)
                .id(id)
                .child(text)
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        };
        let header = grid_header(p, cx)
            .child(fixed_cell(p, NUMBER).child("#"))
            .child(text_cell(p).px_2().child(tr::designer_name()))
            .child(
                grid_cell(p)
                    .w(px(DATA_TYPE))
                    .flex_none()
                    .px_2()
                    .child(tr::designer_type()),
            )
            .child(flag_header(
                "designer-pk-label",
                PK,
                "PK",
                tr::designer_primary(),
            ))
            .child(flag_header(
                "designer-nn-label",
                NOT_NULL,
                "NOT NULL",
                tr::designer_not_null(),
            ))
            .when(is_new, |r| {
                r.child(flag_header(
                    "designer-ai-label",
                    AUTO,
                    tr::designer_auto_short(),
                    tr::designer_auto_increment(),
                ))
            })
            .child(text_cell(p).px_2().child(tr::designer_default()))
            .when(is_new, |r| {
                r.child(text_cell(p).px_2().child(tr::designer_comment()))
            })
            .child(div().w(px(REMOVE)).flex_none());
        let mut rows = col()
            .flex_1()
            .id("designer-columns")
            .overflow_y_scroll()
            .track_scroll(&d.row_scroll);
        if d.rows.is_empty() {
            rows = rows.child(
                row()
                    .p_4()
                    .text_color(p.muted)
                    .child(glyph("columns").text_color(p.muted))
                    .child(tr::designer_no_columns()),
            );
        }
        for (i, column) in d.rows.iter().enumerate() {
            rows = rows.child(self.designer_column_row(d, i, column, doc_id, cx));
        }
        let minimum = NUMBER
            + DATA_TYPE
            + PK
            + NOT_NULL
            + REMOVE
            + if is_new { AUTO + 3. * 112. } else { 2. * 124. };
        col().flex_1().child(
            div()
                .id("designer-columns-x")
                .size_full()
                .overflow_x_scroll()
                .track_scroll(&d.column_scroll)
                .child(
                    col()
                        .size_full()
                        .min_w(px(minimum))
                        .child(header)
                        .child(rows.vertical_scrollbar(&d.row_scroll)),
                )
                .horizontal_scrollbar(&d.column_scroll),
        )
    }

    fn designer_column_row(
        &self,
        d: &TableDesigner,
        i: usize,
        item: &ColumnRow,
        doc_id: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let info = column_info(d, i);
        let used = d.index_fields.iter().any(|cols| cols.contains(&i));
        let busy = d.applying;
        let can_remove = info.can_drop && !used && !busy;
        let flag = |name: &'static str, width, value, enabled: bool, action| {
            fixed_cell(p, width).child(
                Checkbox::new((name, item.id))
                    .checked(value)
                    .disabled(!enabled || busy)
                    .on_click(cx.listener(move |s, on: &bool, w, cx| {
                        s.designer_toggle(doc_id, action, *on, w, cx)
                    })),
            )
        };
        let new_column = match &d.model {
            Some(Model::Alter(m)) => m.columns[i].original.is_none(),
            _ => false,
        };
        row()
            .id(("designer-column", item.id))
            .h(px(36.))
            .gap_0()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .hover(|style| style.bg(p.panel))
            .child(
                fixed_cell(p, NUMBER)
                    .bg(panel_tint(p.panel, cx))
                    .when(new_column, |r| r.border_l_2().border_color(p.blue))
                    .text_size(px(12.))
                    .text_color(if new_column { p.blue } else { p.muted })
                    .child((i + 1).to_string()),
            )
            .child(field_cell(
                p,
                text_cell(p),
                &item.name,
                info.can_rename && !busy,
                cx,
            ))
            .child(
                field_cell(
                    p,
                    grid_cell(p).w(px(DATA_TYPE)).flex_none(),
                    &item.data_type,
                    info.can_type && !busy,
                    cx,
                )
                .when(info.can_type && !busy, |r| {
                    r.child(self.type_menu(d, i, doc_id, cx))
                }),
            )
            .child(flag(
                "designer-pk",
                PK,
                info.primary,
                d.can_primary(),
                DesignerToggle::Primary(i),
            ))
            .child(flag(
                "designer-nn",
                NOT_NULL,
                info.not_null,
                info.can_not_null,
                DesignerToggle::NotNull(i),
            ))
            .when(d.is_new(), |r| {
                r.child(flag(
                    "designer-ai",
                    AUTO,
                    info.identity,
                    true,
                    DesignerToggle::Identity(i),
                ))
            })
            .child(field_cell(
                p,
                text_cell(p),
                &item.default,
                info.can_default && !busy,
                cx,
            ))
            .when_some(item.comment.as_ref(), |r, comment| {
                r.child(field_cell(p, text_cell(p), comment, !busy, cx))
            })
            .child(
                row().w(px(REMOVE)).flex_none().justify_center().child(
                    p.button(("designer-remove-column", item.id), "trash", "")
                        .debug_selector(move || format!("designer-remove-column-{i}"))
                        .px_1()
                        .tooltip(move |w, cx| {
                            Tooltip::new(if used {
                                tr::designer_column_used()
                            } else if !info.can_drop {
                                tr::designer_locked()
                            } else {
                                tr::designer_remove()
                            })
                            .build(w, cx)
                        })
                        .when_else(
                            can_remove,
                            |b| {
                                b.on_click(cx.listener(move |s, _, w, cx| {
                                    s.designer_action(
                                        doc_id,
                                        DesignerAction::RemoveColumn(i),
                                        w,
                                        cx,
                                    )
                                }))
                            },
                            |b| b.opacity(0.30).cursor_default(),
                        ),
                ),
            )
    }

    fn type_menu(
        &self,
        d: &TableDesigner,
        i: usize,
        doc_id: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let types = d.types();
        let view = cx.weak_entity();
        Button::new(SharedString::from(format!("designer-type-{i}")))
            .small()
            .ghost()
            .px_1()
            .icon(IconName::ChevronDown)
            .disabled(types.is_empty())
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(340.));
                for name in &types {
                    let name = name.clone();
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, w, cx| {
                        let _ = view.update(cx, |s, cx| {
                            s.designer_set_type(doc_id, i, name.clone(), w, cx)
                        });
                    }));
                }
                menu
            })
    }

    fn designer_indexes(&self, d: &TableDesigner, doc_id: usize, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let header = grid_header(p, cx)
            .child(fixed_cell(p, NUMBER).child("#"))
            .child(
                grid_cell(p)
                    .w(relative(0.30))
                    .flex_none()
                    .px_2()
                    .child(tr::designer_name()),
            )
            .child(fixed_cell(p, UNIQUE).child(tr::designer_unique()))
            .child(text_cell(p).px_2().child(tr::designer_index_columns()))
            .child(div().w(px(REMOVE)).flex_none());
        let mut list = col()
            .flex_1()
            .id("designer-indexes")
            .overflow_y_scroll()
            .track_scroll(&d.index_scroll);
        if d.index_rows.is_empty() {
            list = list.child(
                row()
                    .p_4()
                    .text_color(p.muted)
                    .child(glyph("index").text_color(p.muted))
                    .child(tr::designer_no_indexes()),
            );
        }
        for (i, index) in d.index_rows.iter().enumerate() {
            list = list.child(self.designer_index_row(d, i, index, doc_id, cx));
        }
        col().flex_1().child(
            div()
                .id("designer-indexes-x")
                .size_full()
                .overflow_x_scroll()
                .child(
                    col()
                        .size_full()
                        .min_w(px(624.))
                        .child(header)
                        .child(list.vertical_scrollbar(&d.index_scroll)),
                ),
        )
    }

    fn designer_index_row(
        &self,
        d: &TableDesigner,
        i: usize,
        idx_row: &IndexRow,
        doc_id: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette();
        let editable = d.index_editable(i) && !d.applying;
        let can_drop = d.index_can_drop(i) && !d.applying;
        let unique = match &d.model {
            Some(Model::Alter(m)) => m.indexes.get(i).is_some_and(|idx| idx.unique),
            Some(Model::New(m)) => m.indexes.get(i).is_some_and(|idx| idx.unique),
            None => false,
        };
        let mut fields = row()
            .flex_1()
            .min_w_0()
            .gap_1()
            .flex_wrap()
            .px_2()
            .py_1()
            .border_r_1()
            .border_color(p.line);
        for (position, name) in index_columns(d, i).into_iter().enumerate() {
            fields = fields.child(
                row()
                    .h(px(24.))
                    .max_w_full()
                    .px_2()
                    .gap_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.panel)
                    .child(div().text_size(px(12.)).truncate().child(name))
                    .when(editable, |r| {
                        r.child(
                            p.button(
                                SharedString::from(format!(
                                    "designer-index-col-{}-{position}",
                                    idx_row.id
                                )),
                                "close",
                                "",
                            )
                            .px_0()
                            .h(px(20.))
                            .tooltip(|w, cx| Tooltip::new(tr::designer_remove()).build(w, cx))
                            .on_click(cx.listener(
                                move |s, _, w, cx| {
                                    s.designer_action(
                                        doc_id,
                                        DesignerAction::RemoveIndexColumn(i, position),
                                        w,
                                        cx,
                                    )
                                },
                            )),
                        )
                    }),
            );
        }
        if editable {
            let available = index_available(d, i);
            let view = cx.weak_entity();
            fields = fields.child(
                Button::new(SharedString::from(format!(
                    "designer-index-add-col-{}",
                    idx_row.id
                )))
                .small()
                .ghost()
                .label(tr::designer_add_index_column())
                .dropdown_caret(true)
                .disabled(available.is_empty())
                .dropdown_menu_with_anchor(
                    Corner::TopLeft,
                    move |mut menu, _, _| {
                        menu = menu.scrollable(true).max_h(px(320.));
                        for (column, name) in &available {
                            let column = *column;
                            let view = view.clone();
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, w, cx| {
                                    let _ = view.update(cx, |s, cx| {
                                        s.designer_action(
                                            doc_id,
                                            DesignerAction::AddIndexColumn(i, column),
                                            w,
                                            cx,
                                        )
                                    });
                                },
                            ));
                        }
                        menu
                    },
                ),
            );
        }
        // Stretch each cell to the height of the longest set of index columns.
        let cell = || row().gap_0().border_r_1().border_color(p.line);
        div()
            .flex()
            .flex_row()
            .id(("designer-index", idx_row.id))
            .min_h(px(40.))
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .hover(|style| style.bg(p.panel))
            .child(
                cell()
                    .w(px(NUMBER))
                    .flex_none()
                    .justify_center()
                    .bg(panel_tint(p.panel, cx))
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .when(editable && !d.is_new(), |r| {
                        r.border_l_2().border_color(p.blue).text_color(p.blue)
                    })
                    .child((i + 1).to_string()),
            )
            .child(field_cell(
                p,
                cell().w(relative(0.30)).flex_none(),
                &idx_row.name,
                editable,
                cx,
            ))
            .child(
                cell().w(px(UNIQUE)).flex_none().justify_center().child(
                    Checkbox::new(("designer-unique", idx_row.id))
                        .checked(unique)
                        .disabled(!editable)
                        .on_click(cx.listener(move |s, on: &bool, w, cx| {
                            s.designer_toggle(doc_id, DesignerToggle::IndexUnique(i), *on, w, cx)
                        })),
                ),
            )
            .child(fields)
            .child(
                row().w(px(REMOVE)).flex_none().justify_center().child(
                    p.button(("designer-remove-index", idx_row.id), "trash", "")
                        .px_1()
                        .tooltip(move |w, cx| {
                            Tooltip::new(if can_drop {
                                tr::designer_remove()
                            } else {
                                tr::designer_locked()
                            })
                            .build(w, cx)
                        })
                        .when_else(
                            can_drop,
                            |b| {
                                b.on_click(cx.listener(move |s, _, w, cx| {
                                    s.designer_action(doc_id, DesignerAction::RemoveIndex(i), w, cx)
                                }))
                            },
                            |b| b.opacity(0.3).cursor_default(),
                        ),
                ),
            )
    }

    fn designer_sql(&self, d: &TableDesigner, doc_id: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let has_sql = !d.preview_sql.is_empty();
        let dirty = d.dirty();
        let (message, ink) = match &d.preview_error {
            Some(error) if dirty => (error.clone(), p.bad),
            _ if has_sql && !d.is_new() => {
                (format!("{} · {}", tr::designer_ready(), d.changes), p.good)
            }
            _ if has_sql => (tr::designer_ready().to_owned(), p.good),
            _ => (tr::designer_no_changes().to_owned(), p.muted),
        };
        let mut bar = super::preview::header(p, cx);
        if has_sql {
            bar = bar.child(
                p.button(
                    "designer-toggle-preview",
                    if d.preview_collapsed { "right" } else { "down" },
                    tr::designer_preview(),
                )
                .debug_selector(|| "designer-toggle-preview".to_string())
                .px_1()
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.designer_action(doc_id, DesignerAction::TogglePreview, w, cx)
                })),
            );
        } else {
            bar = bar
                .child(glyph("code").ml_1().text_color(p.muted))
                .child(bold(tr::designer_preview()));
        }
        bar.child(
            div()
                .id("designer-preview-status")
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(message.clone())
                .tooltip(move |w, cx| Tooltip::new(message.clone()).build(w, cx)),
        )
        .when(has_sql, |bar| {
            bar.child(
                p.button(
                    "designer-copy",
                    if d.copied { "check" } else { "copy" },
                    if d.copied {
                        tr::designer_copied()
                    } else {
                        tr::designer_copy()
                    },
                )
                .when(d.copied, |b| b.text_color(p.good))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.designer_action(doc_id, DesignerAction::Copy, w, cx)
                })),
            )
        })
    }
}
