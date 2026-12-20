//! Visual SELECT builder. Widgets hold the state; the SQL preview is rebuilt on every render.
use super::*;
use dbhero_sql::query::{Filter, Join, JoinKind, Op, Query, Sort, TableRef};
use gpui_component::{
    IndexPath,
    checkbox::Checkbox,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

#[derive(Clone)]
struct Choice {
    title: SharedString,
    value: String,
}
impl Choice {
    fn new(title: impl Into<SharedString>, value: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            value: value.into(),
        }
    }
}
impl SelectItem for Choice {
    type Value = String;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &String {
        &self.value
    }
}
type Selector = Entity<SelectState<SearchableVec<Choice>>>;

struct JoinRow {
    kind: JoinKind,
    table: Selector,
    index: Option<usize>,
    left: Selector,
    right: Selector,
}
struct FilterRow {
    or: bool,
    column: Selector,
    op: Selector,
    value: Entity<InputState>,
    value2: Entity<InputState>,
}
struct SortRow {
    desc: bool,
    column: Selector,
}

pub struct Builder {
    base: Selector,
    table: Option<usize>,
    columns: Vec<String>,
    joins: Vec<JoinRow>,
    filters: Vec<FilterRow>,
    order: Vec<SortRow>,
    distinct: bool,
    limit: Entity<InputState>,
    // Tables and load state the column lists were built from.
    seen: Vec<(usize, bool)>,
}

fn selector(
    choices: Vec<Choice>,
    selected: Option<&str>,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) -> Selector {
    let index = selected
        .and_then(|v| choices.iter().position(|c| c.value == v))
        .map(IndexPath::new);
    let searchable = choices.len() > 7;
    cx.new(|cx| SelectState::new(SearchableVec::new(choices), index, w, cx).searchable(searchable))
}

fn selected(s: &Selector, cx: &App) -> String {
    s.read(cx).selected_value().cloned().unwrap_or_default()
}

impl Builder {
    fn tables(&self) -> Vec<(String, Option<usize>)> {
        std::iter::once((String::new(), self.table))
            .chain(
                self.joins
                    .iter()
                    .enumerate()
                    .map(|(i, j)| (format!("t{}.", i + 1), j.index)),
            )
            .collect()
    }

    fn query(&self, tables: &[Table], cx: &App) -> Query {
        let reference = |i: usize| TableRef {
            schema: tables[i].schema.clone(),
            name: tables[i].name.clone(),
        };
        let joins = self
            .joins
            .iter()
            .filter_map(|j| {
                Some(Join {
                    kind: j.kind,
                    table: reference(j.index?),
                    left: selected(&j.left, cx),
                    right: selected(&j.right, cx),
                })
            })
            .collect();
        Query {
            table: self.table.map(reference),
            columns: self.columns.clone(),
            joins,
            filters: self
                .filters
                .iter()
                .map(|f| Filter {
                    column: selected(&f.column, cx),
                    op: Op::ALL
                        .into_iter()
                        .find(|op| op.label() == selected(&f.op, cx))
                        .unwrap_or_default(),
                    value: f.value.read(cx).value().to_string(),
                    value2: f.value2.read(cx).value().to_string(),
                    or: f.or,
                })
                .collect(),
            order: self
                .order
                .iter()
                .map(|s| Sort {
                    column: selected(&s.column, cx),
                    desc: s.desc,
                })
                .collect(),
            distinct: self.distinct,
            limit: self.limit.read(cx).value().trim().parse().ok(),
        }
    }
}

// Table position a column value refers to: 0 for bare names, N for "tN.col".
fn alias_of(column: &str) -> usize {
    column
        .split_once('.')
        .and_then(|(a, _)| a.strip_prefix('t')?.parse().ok())
        .unwrap_or(0)
}

fn columns_of(tables: &[Table], prefix: &str, index: Option<usize>) -> Vec<Choice> {
    let Some(t) = index.map(|i| &tables[i]) else {
        return Vec::new();
    };
    t.fields
        .iter()
        .map(|f| {
            let value = format!("{prefix}{}", f.name);
            let title = format!("{value} · {}", f.ty);
            Choice::new(title, value)
        })
        .collect()
}

impl Workspace {
    fn table_choices(&self) -> Vec<Choice> {
        let flat = self.source.dialect().flat_schema();
        self.tables
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let title = if flat || t.schema.is_empty() {
                    t.name.clone()
                } else {
                    format!("{}.{}", t.schema, t.name)
                };
                Choice::new(title, i.to_string())
            })
            .collect()
    }

    pub fn open_query_builder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let preferred = self.current.filter(|&i| i < self.tables.len());
        let base = selector(
            self.table_choices(),
            preferred.map(|i| i.to_string()).as_deref(),
            w,
            cx,
        );
        cx.subscribe_in(&base, w, |s, _, e: &SelectEvent<_>, w, cx| {
            if let SelectEvent::Confirm(Some(v)) = e {
                s.choose_base(v.parse().ok(), w, cx);
            }
        })
        .detach();
        let limit = input(tr::qb_limit(), "100", w, cx);
        self.query_builder = Some(Builder {
            base,
            table: None,
            columns: Vec::new(),
            joins: Vec::new(),
            filters: Vec::new(),
            order: Vec::new(),
            distinct: false,
            limit,
            seen: Vec::new(),
        });
        self.choose_base(preferred, w, cx);
    }

    fn choose_base(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.query_builder.as_mut() else {
            return;
        };
        if b.table == index {
            return;
        }
        b.table = index;
        b.columns.clear();
        b.joins.clear();
        b.filters.clear();
        b.order.clear();
        if let Some(i) = index {
            self.load_table(i, cx);
        }
        self.sync_builder(w, cx);
        cx.notify();
    }

    fn choose_join(
        &mut self,
        row: usize,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(b) = self.query_builder.as_mut() else {
            return;
        };
        let Some(j) = b.joins.get_mut(row) else {
            return;
        };
        j.index = index;
        if let Some(i) = index {
            self.load_table(i, cx);
        }
        self.sync_builder(w, cx);
        self.guess_join(row, w, cx);
        cx.notify();
    }

    // Prefill join columns from a foreign key between the new table and an earlier one.
    fn guess_join(&mut self, row: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.query_builder.as_ref() else {
            return;
        };
        let Some(target) = b.joins[row].index else {
            return;
        };
        let earlier: Vec<(String, usize)> = b.tables()[..=row]
            .iter()
            .filter_map(|(p, i)| Some((p.clone(), (*i)?)))
            .collect();
        let points = |from: usize, to: usize| {
            let t = &self.tables[to];
            self.tables[from]
                .links
                .iter()
                .find(|l| !l.incoming && l.table == t.name && l.schema == t.schema)
                .and_then(|l| l.columns.first().cloned())
        };
        let mut found = None;
        for (prefix, i) in &earlier {
            if let Some((local, remote)) = points(*i, target) {
                found = Some((format!("{prefix}{local}"), remote));
            } else if let Some((local, remote)) = points(target, *i) {
                found = Some((format!("{prefix}{remote}"), local));
            }
            if found.is_some() {
                break;
            }
        }
        let Some((left, right)) = found else {
            return;
        };
        let j = &b.joins[row];
        let (l, r) = (j.left.clone(), j.right.clone());
        l.update(cx, |s, cx| s.set_selected_value(&left, w, cx));
        r.update(cx, |s, cx| s.set_selected_value(&right, w, cx));
    }

    // Rebuild column lists after the chosen tables change or their columns arrive.
    fn sync_builder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.query_builder.as_mut() else {
            return;
        };
        let tables = b.tables();
        let seen: Vec<(usize, bool)> = tables
            .iter()
            .filter_map(|(_, i)| i.map(|i| (i, self.tables[i].loaded)))
            .collect();
        if seen == b.seen {
            return;
        }
        b.seen = seen;
        let all: Vec<Choice> = tables
            .iter()
            .flat_map(|(p, i)| columns_of(&self.tables, p, *i))
            .collect();
        let reset = |s: &Selector, items: Vec<Choice>, w: &mut Window, cx: &mut App| {
            s.update(cx, |s, cx| {
                let keep = s.selected_value().cloned();
                s.set_items(SearchableVec::new(items), w, cx);
                if let Some(v) = keep {
                    s.set_selected_value(&v, w, cx);
                }
            });
        };
        for (row, j) in b.joins.iter().enumerate() {
            let left: Vec<Choice> = tables[..=row]
                .iter()
                .flat_map(|(p, i)| columns_of(&self.tables, p, *i))
                .collect();
            reset(&j.left, left, w, cx);
            reset(&j.right, columns_of(&self.tables, "", j.index), w, cx);
        }
        for f in &b.filters {
            reset(&f.column, all.clone(), w, cx);
        }
        for s in &b.order {
            reset(&s.column, all.clone(), w, cx);
        }
    }

    fn all_columns(&self) -> Vec<Choice> {
        let Some(b) = self.query_builder.as_ref() else {
            return Vec::new();
        };
        b.tables()
            .iter()
            .flat_map(|(p, i)| columns_of(&self.tables, p, *i))
            .collect()
    }

    fn add_builder_join(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let row = match self.query_builder.as_ref() {
            Some(b) if b.table.is_some() => b.joins.len(),
            _ => return,
        };
        let table = selector(self.table_choices(), None, w, cx);
        cx.subscribe_in(&table, w, move |s, _, e: &SelectEvent<_>, w, cx| {
            if let SelectEvent::Confirm(Some(v)) = e {
                s.choose_join(row, v.parse().ok(), w, cx);
            }
        })
        .detach();
        let left = selector(Vec::new(), None, w, cx);
        let right = selector(Vec::new(), None, w, cx);
        for s in [&left, &right] {
            cx.subscribe(s, |_, _, _: &SelectEvent<_>, cx| cx.notify())
                .detach();
        }
        if let Some(b) = self.query_builder.as_mut() {
            b.joins.push(JoinRow {
                kind: JoinKind::Inner,
                table,
                index: None,
                left,
                right,
            });
            b.seen.clear();
        }
        self.sync_builder(w, cx);
        cx.notify();
    }

    fn add_builder_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let column = selector(self.all_columns(), None, w, cx);
        let ops = Op::ALL
            .iter()
            .map(|o| Choice::new(o.label(), o.label()))
            .collect();
        let op = selector(ops, Some(Op::Eq.label()), w, cx);
        for s in [&column, &op] {
            cx.subscribe(s, |_, _, _: &SelectEvent<_>, cx| cx.notify())
                .detach();
        }
        let value = input(tr::param_value(), "", w, cx);
        let value2 = input(tr::param_value(), "", w, cx);
        if let Some(b) = self.query_builder.as_mut() {
            b.filters.push(FilterRow {
                or: false,
                column,
                op,
                value,
                value2,
            });
        }
        cx.notify();
    }

    fn add_builder_sort(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let column = selector(self.all_columns(), None, w, cx);
        cx.subscribe(&column, |_, _, _: &SelectEvent<_>, cx| cx.notify())
            .detach();
        if let Some(b) = self.query_builder.as_mut() {
            b.order.push(SortRow {
                desc: false,
                column,
            });
        }
        cx.notify();
    }

    fn builder_sql(&self, cx: &App) -> String {
        self.query_builder
            .as_ref()
            .map(|b| b.query(&self.tables, cx).build(self.source.dialect()))
            .unwrap_or_default()
    }

    fn accept_query_builder(&mut self, run: bool, w: &mut Window, cx: &mut Context<Self>) {
        let sql = self.builder_sql(cx);
        if sql.is_empty() {
            return;
        }
        self.close_query_builder(cx);
        self.add_console(sql, None, w, cx);
        if run {
            self.run(w, cx);
        }
        cx.notify();
    }

    pub fn dismiss_query_builder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_query_builder(cx);
        if let Some(c) = self.doc_mut().sql_mut() {
            c.editor.update(cx, |v, cx| v.focus(w, cx));
        }
        cx.notify();
    }

    fn close_query_builder(&mut self, cx: &App) {
        if self.query_builder.take().is_some() {
            let p = self.palette();
            let label = self.source.label();
            self.dialogs.close(cx, move |cx| {
                Self::builder_frame(
                    p,
                    label.clone(),
                    div(),
                    div(),
                    dbhero_ui::panel_tint(p.panel, cx),
                )
            });
        }
    }

    pub fn query_builder_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        self.query_builder.as_ref()?;
        self.sync_builder(w, cx);
        let p = self.palette();
        let b = self.query_builder.as_ref()?;
        let sql = b.query(&self.tables, cx).build(self.source.dialect());
        let loading = b
            .tables()
            .iter()
            .any(|(_, i)| i.is_some_and(|i| !self.tables[i].loaded));
        let section = |title: &'static str| {
            div()
                .pt_2()
                .text_xs()
                .text_color(p.muted)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        };
        let mut body = col().gap_2().child(
            row()
                .gap_2()
                .child(div().w(px(90.)).child(tr::qb_table()))
                .child(
                    div().flex_1().child(
                        Select::new(&b.base)
                            .small()
                            .w_full()
                            .placeholder(tr::qb_choose())
                            .search_placeholder(tr::qb_search()),
                    ),
                )
                .child(
                    Checkbox::new("qb-distinct")
                        .checked(b.distinct)
                        .label("DISTINCT")
                        .on_click(cx.listener(|s, on: &bool, _, cx| {
                            if let Some(b) = s.query_builder.as_mut() {
                                b.distinct = *on;
                                cx.notify();
                            }
                        })),
                )
                .child(div().w(px(80.)).child(Input::new(&b.limit).small())),
        );

        // Columns
        let mut columns = div().flex().flex_wrap().gap_x_3().gap_y_1();
        let mut n = 0usize;
        for (prefix, index) in b.tables() {
            for c in columns_of(&self.tables, &prefix, index) {
                let value = c.value.clone();
                let on = b.columns.contains(&value);
                columns = columns.child(
                    Checkbox::new(("qb-col", n))
                        .checked(on)
                        .label(value.clone())
                        .on_click(cx.listener(move |s, on: &bool, _, cx| {
                            if let Some(b) = s.query_builder.as_mut() {
                                b.columns.retain(|c| c != &value);
                                if *on {
                                    b.columns.push(value.clone());
                                }
                                cx.notify();
                            }
                        })),
                );
                n += 1;
            }
        }
        body = body.child(section(tr::qb_columns())).child(if loading {
            div().text_color(p.muted).child(tr::qb_loading())
        } else {
            columns
        });

        // Joins
        body = body.child(section(tr::qb_joins()));
        for (i, j) in b.joins.iter().enumerate() {
            let kind = j.kind;
            body = body.child(
                row()
                    .gap_1()
                    .child(
                        div()
                            .w(px(24.))
                            .text_color(p.muted)
                            .child(format!("t{}", i + 1)),
                    )
                    .child(
                        p.button(("qb-join-kind", i), "", kind.label())
                            .w(px(100.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(j) =
                                    s.query_builder.as_mut().and_then(|b| b.joins.get_mut(i))
                                {
                                    let at =
                                        JoinKind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
                                    j.kind = JoinKind::ALL[(at + 1) % JoinKind::ALL.len()];
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div().flex_1().child(
                            Select::new(&j.table)
                                .small()
                                .w_full()
                                .placeholder(tr::qb_table())
                                .search_placeholder(tr::qb_search()),
                        ),
                    )
                    .child("ON")
                    .child(
                        div().flex_1().child(
                            Select::new(&j.left)
                                .small()
                                .w_full()
                                .placeholder(tr::qb_choose()),
                        ),
                    )
                    .child("=")
                    .child(
                        div().flex_1().child(
                            Select::new(&j.right)
                                .small()
                                .w_full()
                                .placeholder(tr::qb_choose()),
                        ),
                    )
                    .child(
                        p.button(("qb-join-remove", i), "close", "")
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if let Some(b) = s.query_builder.as_mut() {
                                    // Later aliases shift, so drop the rows that may reference them.
                                    b.joins.truncate(i);
                                    b.columns.retain(|c| alias_of(c) <= i);
                                    b.seen.clear();
                                }
                                s.sync_builder(w, cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        body = body.child(
            row().child(
                p.button("qb-add-join", "plus", tr::qb_add_join())
                    .on_click(cx.listener(|s, _, w, cx| s.add_builder_join(w, cx))),
            ),
        );

        // Filters
        body = body.child(section(tr::qb_filters()));
        for (i, f) in b.filters.iter().enumerate() {
            let op = Op::ALL
                .into_iter()
                .find(|o| o.label() == selected(&f.op, cx))
                .unwrap_or_default();
            body = body.child(
                row()
                    .gap_1()
                    .child(
                        p.button(
                            ("qb-filter-or", i),
                            "",
                            if i == 0 {
                                "WHERE"
                            } else if f.or {
                                "OR"
                            } else {
                                "AND"
                            },
                        )
                        .w(px(64.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(f) =
                                s.query_builder.as_mut().and_then(|b| b.filters.get_mut(i))
                                && i > 0
                            {
                                f.or = !f.or;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        div().flex_1().child(
                            Select::new(&f.column)
                                .small()
                                .w_full()
                                .placeholder(tr::qb_choose())
                                .search_placeholder(tr::qb_search()),
                        ),
                    )
                    .child(div().w(px(120.)).child(Select::new(&f.op).small().w_full()))
                    .when(!op.unary(), |r| {
                        r.child(div().flex_1().child(Input::new(&f.value).small()))
                    })
                    .when(op == Op::Between, |r| {
                        r.child("AND")
                            .child(div().flex_1().child(Input::new(&f.value2).small()))
                    })
                    .child(
                        p.button(("qb-filter-remove", i), "close", "")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(b) = s.query_builder.as_mut() {
                                    b.filters.remove(i);
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        body = body.child(
            row().child(
                p.button("qb-add-filter", "plus", tr::qb_add_filter())
                    .on_click(cx.listener(|s, _, w, cx| s.add_builder_filter(w, cx))),
            ),
        );

        // Sorting
        body = body.child(section(tr::qb_order()));
        for (i, s) in b.order.iter().enumerate() {
            body = body.child(
                row()
                    .gap_1()
                    .child(
                        div().flex_1().child(
                            Select::new(&s.column)
                                .small()
                                .w_full()
                                .placeholder(tr::qb_choose())
                                .search_placeholder(tr::qb_search()),
                        ),
                    )
                    .child(
                        p.button(("qb-sort-dir", i), "", if s.desc { "DESC" } else { "ASC" })
                            .w(px(64.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(o) =
                                    s.query_builder.as_mut().and_then(|b| b.order.get_mut(i))
                                {
                                    o.desc = !o.desc;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        p.button(("qb-sort-remove", i), "close", "")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(b) = s.query_builder.as_mut() {
                                    b.order.remove(i);
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        body = body.child(
            row().child(
                p.button("qb-add-sort", "plus", tr::qb_add_sort())
                    .on_click(cx.listener(|s, _, w, cx| s.add_builder_sort(w, cx))),
            ),
        );

        let preview = div()
            .p_2()
            .rounded_md()
            .bg(dbhero_ui::editor_tint(p.bg, cx))
            .font_family(dbhero_ui::code_font())
            .text_sm()
            .whitespace_normal()
            .children(
                sql.lines()
                    .map(|l| div().child(l.to_owned()))
                    .collect::<Vec<_>>(),
            );
        let actions = row()
            .gap_1()
            .child(div().flex_1())
            .child(
                p.button("qb-close", "", tr::cancel())
                    .on_click(cx.listener(|s, _, w, cx| s.dismiss_query_builder(w, cx))),
            )
            .child(
                p.button("qb-open", "code", tr::qb_open())
                    .on_click(cx.listener(|s, _, w, cx| s.accept_query_builder(false, w, cx))),
            )
            .child(
                p.primary_button("qb-run", tr::run())
                    .on_click(cx.listener(|s, _, w, cx| s.accept_query_builder(true, w, cx))),
            );
        Some(Self::builder_frame(
            p,
            self.source.label(),
            body,
            col().gap_2().child(preview).child(actions),
            dbhero_ui::panel_tint(p.panel, cx),
        ))
    }

    fn builder_frame(p: Palette, label: String, body: Div, footer: Div, tint: Background) -> Div {
        let panel = dialog_frame(p)
            .w(px(860.))
            .max_w_full()
            .max_h_full()
            .bg(tint)
            .child(
                row()
                    .p_4()
                    .child(bold(tr::query_builder()))
                    .child(div().flex_1())
                    .child(div().text_color(p.muted).child(label)),
            )
            .child(
                div()
                    .id("qb-body")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .px_4()
                    .child(body),
            )
            .child(div().p_4().child(footer));
        motion::dialog(panel).p_4()
    }
}
