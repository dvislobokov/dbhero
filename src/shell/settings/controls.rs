use super::sections::Field;
use super::*;
use dbhero_grid::presentation::{
    BooleanStyle, DateStyle, EnterAction, Grouping, NullStyle, TimeZone,
};
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
};

impl Field {
    fn choice<T: Copy + Eq + 'static, L: Into<SharedString>, const N: usize>(
        self,
        current: T,
        choices: [(T, L); N],
        set: fn(&mut Preferences, T),
        cx: &Context<Shell>,
    ) -> AnyElement {
        let choices = choices.map(|(key, label)| (key, label.into()));
        let title = choices
            .iter()
            .find(|(key, _)| *key == current)
            .map(|(_, label)| label.clone())
            .unwrap_or_default();
        let shell = cx.weak_entity();
        Button::new(("settings-option", self as usize))
            .small()
            .w(px(220.))
            .justify_between()
            .label(title)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Corner::BottomRight, move |mut menu, _, _| {
                for (value, label) in &choices {
                    let owner = shell.clone();
                    let value = *value;
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |s, cx| {
                                    if let Some(dialog) = &mut s.settings {
                                        set(&mut dialog.draft, value);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn toggle(
        self,
        current: bool,
        set: fn(&mut Preferences, bool),
        cx: &Context<Shell>,
    ) -> AnyElement {
        Switch::new(("settings-toggle", self as usize))
            .checked(current)
            .tooltip(if current {
                tr::on_setting()
            } else {
                tr::off_setting()
            })
            .on_click(cx.listener(move |s, value: &bool, _, cx| {
                if let Some(dialog) = &mut s.settings {
                    set(&mut dialog.draft, *value);
                    if self == Self::Motion {
                        motion::set_enabled(dialog.draft.motion, cx);
                    }
                    if self == Self::ReadOnly
                        && !*value
                        && dialog.error.as_deref() == Some(tr::grid_unsaved())
                    {
                        dialog.error = None;
                    }
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn font_size(self, size: u8, max: u8, p: Palette, cx: &Context<Shell>) -> AnyElement {
        let button = |id, icon, delta: i8| {
            let next = size.saturating_add_signed(delta).clamp(11, max);
            p.button(id, icon, "")
                .when(next == size, |d| d.opacity(0.35))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(dialog) = &mut s.settings {
                        if self == Self::GridSize {
                            dialog.draft.grid.font_size = next;
                        } else {
                            dialog.draft.font_size = next;
                        }
                        cx.notify();
                    }
                }))
        };
        row()
            .gap_1()
            .rounded(px(5.))
            .border_1()
            .border_color(p.line)
            .bg(p.panel)
            .child(button("font-decrease", "min", -1))
            .child(div().w(px(62.)).text_center().child(format!("{size} px")))
            .child(button("font-increase", "plus", 1))
            .into_any_element()
    }

    pub fn control(self, dialog: &Dialog, p: Palette, cx: &Context<Shell>) -> AnyElement {
        let d = dialog.draft;
        let g = d.grid;
        match self {
            Self::Locale => self.choice(
                d.language,
                Language::ALL.map(|l| (l, l.name())),
                |d, v| d.language = v,
                cx,
            ),
            Self::Theme => self.choice(
                d.light,
                [(false, tr::dark()), (true, tr::light())],
                |d, v| d.light = v,
                cx,
            ),
            Self::SavedConnections => self.toggle(
                d.show_saved_connections,
                |d, v| d.show_saved_connections = v,
                cx,
            ),
            Self::Motion => self.toggle(d.motion, |d, v| d.motion = v, cx),
            Self::Panels => self.toggle(d.translucent, |d, v| d.translucent = v, cx),
            Self::SqlBackground => {
                self.toggle(d.editor_translucent, |d, v| d.editor_translucent = v, cx)
            }
            Self::Blur => self.toggle(d.blur, |d, v| d.blur = v, cx),
            Self::Translucency => self.choice(
                d.translucency,
                [
                    (1, tr::style_low()),
                    (2, tr::style_medium()),
                    (3, tr::style_high()),
                ],
                |d, v| d.translucency = v,
                cx,
            ),
            Self::History => self.choice(
                d.history_size,
                [0, 10, 30, 100].map(|n| {
                    (
                        n,
                        if n == 0 {
                            tr::off_setting().into()
                        } else {
                            n.to_string()
                        },
                    )
                }),
                |d, v| d.history_size = v,
                cx,
            ),
            Self::EditorFont => self.font_size(d.font_size, 28, p, cx),
            Self::Suggest => self.toggle(d.auto_suggest, |d, v| d.auto_suggest = v, cx),
            Self::Diagnostics => self.toggle(d.syntax_check, |d, v| d.syntax_check = v, cx),
            Self::Keywords => self.toggle(d.uppercase, |d, v| d.uppercase = v, cx),
            Self::Indent => self.choice(
                d.indent,
                [2, 4].map(|n| (n, tr::spaces_count(n))),
                |d, v| d.indent = v,
                cx,
            ),
            Self::PageSize => {
                let field = dialog.page_size.clone();
                let shell = cx.weak_entity();
                row()
                    .gap_1()
                    .w(px(146.))
                    .child(div().flex_1().min_w_0().child(Input::new(&field).small()))
                    .child(
                        Button::new("settings-page-presets")
                            .small()
                            .ghost()
                            .icon(IconName::ChevronDown)
                            .tooltip(tr::page_size())
                            .dropdown_menu_with_anchor(
                                Corner::BottomRight,
                                move |mut menu, _, _| {
                                    for n in dbhero_engine::PAGE_SIZES {
                                        let owner = shell.clone();
                                        let field = field.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(tr::page_rows(n))
                                                .checked(d.page_size == n)
                                                .on_click(move |_, w, cx| {
                                                    let _ = owner.update(cx, |s, cx| {
                                                        if let Some(dialog) = &mut s.settings
                                                            && dialog.page_size == field
                                                        {
                                                            dialog.draft.page_size = n;
                                                            field.update(cx, |v, cx| {
                                                                v.set_value(n.to_string(), w, cx)
                                                            });
                                                            cx.notify();
                                                        }
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                },
                            ),
                    )
                    .into_any_element()
            }
            Self::Position => self.choice(
                g.pager_bottom,
                [
                    (false, tr::grid_pager_top()),
                    (true, tr::grid_pager_bottom()),
                ],
                |d, v| d.grid.pager_bottom = v,
                cx,
            ),
            Self::Density => self.choice(
                d.compact,
                [(false, tr::normal()), (true, tr::compact())],
                |d, v| d.compact = v,
                cx,
            ),
            Self::Striped => self.toggle(g.striped, |d, v| d.grid.striped = v, cx),
            Self::RowLines => self.toggle(g.row_lines, |d, v| d.grid.row_lines = v, cx),
            Self::ColumnLines => self.toggle(g.column_lines, |d, v| d.grid.column_lines = v, cx),
            Self::GridFont => self.choice(
                g.monospace,
                [(false, tr::grid_font_ui()), (true, tr::grid_font_code())],
                |d, v| d.grid.monospace = v,
                cx,
            ),
            Self::GridSize => self.font_size(g.font_size, 24, p, cx),
            Self::Nulls => self.choice(
                g.nulls,
                [
                    NullStyle::Sql,
                    NullStyle::Angles,
                    NullStyle::EmptySet,
                    NullStyle::Dash,
                ]
                .map(|v| (v, v.label())),
                |d, v| d.grid.nulls = v,
                cx,
            ),
            Self::Booleans => self.choice(
                g.booleans,
                [
                    BooleanStyle::Native,
                    BooleanStyle::Literal,
                    BooleanStyle::YesNo,
                    BooleanStyle::Binary,
                ]
                .map(|v| {
                    let (yes, no) = v.labels();
                    (v, format!("{yes} / {no}"))
                }),
                |d, v| d.grid.booleans = v,
                cx,
            ),
            Self::Preview => self.choice(
                g.preview_chars,
                GridOptions::PREVIEW_SIZES.map(|n| (n, n.to_string())),
                |d, v| d.grid.preview_chars = v,
                cx,
            ),
            Self::Decimal => self.choice(
                g.decimal_comma,
                [
                    (false, format!("{}  ( . )", tr::grid_dot())),
                    (true, format!("{}  ( , )", tr::grid_comma())),
                ],
                |d, v| d.grid.decimal_comma = v,
                cx,
            ),
            Self::Thousands => self.choice(
                g.grouping,
                [
                    (Grouping::None, tr::grid_none()),
                    (Grouping::Space, tr::grid_space()),
                    (
                        Grouping::Punctuation,
                        if g.decimal_comma {
                            tr::grid_dot()
                        } else {
                            tr::grid_comma()
                        },
                    ),
                ],
                |d, v| d.grid.grouping = v,
                cx,
            ),
            Self::Dates => self.choice(
                g.date,
                [
                    (DateStyle::Iso, "2026-12-17"),
                    (DateStyle::DayFirst, "17.12.2026"),
                    (DateStyle::MonthFirst, "12/17/2026"),
                    (DateStyle::YearFirst, "2026/12/17"),
                ],
                |d, v| d.grid.date = v,
                cx,
            ),
            Self::Times => self.choice(
                g.twelve_hour,
                [(false, "19:25:30"), (true, "07:25:30 PM")],
                |d, v| d.grid.twelve_hour = v,
                cx,
            ),
            Self::Zone => self.choice(
                g.zone,
                [
                    (TimeZone::Source, tr::grid_zone_source()),
                    (TimeZone::Utc, "UTC"),
                    (TimeZone::Local, tr::grid_zone_local()),
                ],
                |d, v| d.grid.zone = v,
                cx,
            ),
            Self::Order => self.choice(
                g.primary_desc,
                [(false, tr::ascending()), (true, tr::descending())],
                |d, v| d.grid.primary_desc = v,
                cx,
            ),
            Self::ReadOnly => self.toggle(g.read_only, |d, v| d.grid.read_only = v, cx),
            Self::Enter => self.choice(
                g.enter,
                [
                    (EnterAction::Stay, tr::grid_enter_stay()),
                    (EnterAction::NextColumn, tr::grid_enter_next()),
                    (EnterAction::NextRow, tr::grid_enter_down()),
                ],
                |d, v| d.grid.enter = v,
                cx,
            ),
            Self::Wrap => self.toggle(g.tab_wrap, |d, v| d.grid.tab_wrap = v, cx),
        }
    }
}
