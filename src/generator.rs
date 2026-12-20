//! Dialog that fills a table with generated rows through a console script.
use super::*;
use dbhero_sql::datagen::Rule;
use gpui_component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

const MAX_ROWS: u64 = 10_000;
// SQL Server accepts at most 1000 rows in one VALUES list.
const BATCH: u64 = 500;

#[derive(Clone)]
struct RuleItem {
    title: SharedString,
    value: String,
}
impl SelectItem for RuleItem {
    type Value = String;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &String {
        &self.value
    }
}
type RuleSelect = Entity<SelectState<SearchableVec<RuleItem>>>;

fn rule_label(r: Rule) -> &'static str {
    match r {
        Rule::Default => tr::gen_default(),
        Rule::Null => "NULL",
        Rule::Constant => tr::gen_constant(),
        Rule::Sequence => tr::gen_sequence(),
        Rule::Integer => tr::gen_integer(),
        Rule::Decimal => tr::gen_decimal(),
        Rule::Boolean => tr::gen_boolean(),
        Rule::Text => tr::gen_text(),
        Rule::FirstName => tr::gen_first_name(),
        Rule::LastName => tr::gen_last_name(),
        Rule::FullName => tr::gen_full_name(),
        Rule::Email => "Email",
        Rule::Phone => tr::gen_phone(),
        Rule::City => tr::gen_city(),
        Rule::Country => tr::gen_country(),
        Rule::Url => "URL",
        Rule::Uuid => "UUID",
        Rule::Date => tr::gen_date(),
        Rule::Timestamp => tr::gen_timestamp(),
        Rule::List => tr::gen_list(),
        Rule::Reference => tr::gen_reference(),
    }
}

struct Row {
    name: String,
    ty: String,
    nullable: bool,
    rule: RuleSelect,
    parameter: Entity<InputState>,
    nulls: Entity<InputState>,
}

pub struct Generator {
    table: usize,
    rows: Entity<InputState>,
    columns: Vec<Row>,
    seed: u64,
}

impl Generator {
    fn columns(&self, cx: &App) -> Vec<dbhero_sql::datagen::Column> {
        self.columns
            .iter()
            .map(|r| dbhero_sql::datagen::Column {
                name: r.name.clone(),
                ty: r.ty.clone(),
                nullable: r.nullable,
                rule: r
                    .rule
                    .read(cx)
                    .selected_value()
                    .and_then(|v| Rule::from_key(v))
                    .unwrap_or(Rule::Default),
                parameter: r.parameter.read(cx).value().to_string(),
                nulls: r
                    .nulls
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u8>()
                    .unwrap_or(0)
                    .min(100),
            })
            .collect()
    }

    fn rows(&self, cx: &App) -> u64 {
        self.rows
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            .min(MAX_ROWS)
    }
}

impl Workspace {
    pub fn open_generator(&mut self, table: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.load_table(table, cx);
        let rows = input(tr::gen_rows(), "100", w, cx);
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        self.generator = Some(Generator {
            table,
            rows,
            columns: Vec::new(),
            seed,
        });
        cx.notify();
    }

    // Columns arrive with the table details, possibly after the dialog opened.
    fn fill_generator(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.generator.as_ref() else {
            return;
        };
        let t = &self.tables[g.table];
        if !g.columns.is_empty() || !t.loaded {
            return;
        }
        let specs = dbhero_sql::datagen::plan(t);
        let items: Vec<RuleItem> = Rule::ALL
            .into_iter()
            .map(|r| RuleItem {
                title: rule_label(r).into(),
                value: r.key().into(),
            })
            .collect();
        let rows: Vec<Row> = specs
            .into_iter()
            .map(|c| {
                let dbhero_sql::datagen::Column {
                    name,
                    ty,
                    nullable,
                    rule,
                    parameter,
                    nulls,
                } = c;
                let index = Rule::ALL
                    .iter()
                    .position(|r| *r == rule)
                    .map(IndexPath::new);
                let items = items.clone();
                let select = cx.new(|cx| {
                    SelectState::new(SearchableVec::new(items), index, w, cx).searchable(true)
                });
                cx.subscribe(&select, |_, _, _: &SelectEvent<_>, cx| cx.notify())
                    .detach();
                Row {
                    name,
                    ty,
                    nullable,
                    rule: select,
                    parameter: input(rule.parameter().unwrap_or(""), &parameter, w, cx),
                    nulls: input("0", &nulls.to_string(), w, cx),
                }
            })
            .collect();
        if let Some(g) = self.generator.as_mut() {
            g.columns = rows;
        }
    }

    fn generated_script(&self, cx: &App) -> Option<String> {
        let g = self.generator.as_ref()?;
        let t = &self.tables[g.table];
        let dialect = self.source.dialect();
        let rows = g.rows(cx);
        if rows == 0 || g.columns.is_empty() {
            return None;
        }
        let table = self.source.table_name(&t.schema, &t.name);
        let statements =
            dbhero_sql::datagen::inserts(dialect, &table, &g.columns(cx), rows, BATCH, g.seed);
        Some(dbhero_sql::datagen::script(dialect, &statements))
    }

    fn accept_generator(&mut self, run: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sql) = self.generated_script(cx) else {
            return;
        };
        let schema = self
            .generator
            .as_ref()
            .map(|g| self.tables[g.table].schema.clone());
        self.close_generator(cx);
        self.add_console(sql, schema, w, cx);
        if run {
            self.request_batch(run::Mode::Script, w, cx);
        }
        cx.notify();
    }

    pub fn dismiss_generator(&mut self, cx: &mut Context<Self>) {
        self.close_generator(cx);
        cx.notify();
    }

    fn close_generator(&mut self, cx: &App) {
        if self.generator.take().is_some() {
            let p = self.palette();
            self.dialogs.close(cx, move |cx| {
                Self::generator_frame(p, String::new(), div(), div(), cx)
            });
        }
    }

    pub fn generator_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        self.generator.as_ref()?;
        self.fill_generator(w, cx);
        let p = self.palette();
        let g = self.generator.as_ref()?;
        let t = &self.tables[g.table];
        let title = format!("{}.{}", t.schema, t.name);
        let mut body = col().gap_1().child(
            row()
                .gap_2()
                .pb_2()
                .child(div().w(px(140.)).child(tr::gen_rows()))
                .child(div().w(px(120.)).child(Input::new(&g.rows).small()))
                .child(
                    div()
                        .text_color(p.muted)
                        .text_xs()
                        .child(tr::gen_rows_hint(MAX_ROWS)),
                ),
        );
        if g.columns.is_empty() {
            body = body.child(div().text_color(p.muted).child(tr::qb_loading()));
        } else {
            body = body.child(
                row()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().w(px(200.)).child(tr::gen_column()))
                    .child(div().w(px(190.)).child(tr::gen_rule()))
                    .child(div().flex_1().child(tr::gen_parameter()))
                    .child(div().w(px(70.)).child("% NULL")),
            );
        }
        for r in &g.columns {
            let rule = r
                .rule
                .read(cx)
                .selected_value()
                .and_then(|v| Rule::from_key(v))
                .unwrap_or(Rule::Default);
            body = body.child(
                row()
                    .gap_2()
                    .child(
                        col()
                            .w(px(200.))
                            .child(div().truncate().child(r.name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(r.ty.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(190.))
                            .child(Select::new(&r.rule).small().w_full()),
                    )
                    .child(div().flex_1().when(rule.parameter().is_some(), |d| {
                        d.child(Input::new(&r.parameter).small())
                    }))
                    .child(div().w(px(70.)).when(
                        r.nullable && !matches!(rule, Rule::Default | Rule::Null),
                        |d| d.child(Input::new(&r.nulls).small()),
                    )),
            );
        }
        let preview = self
            .generated_script(cx)
            .map(|s| s.lines().take(8).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        let footer = col()
            .gap_2()
            .child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(dbhero_ui::editor_tint(p.bg, cx))
                    .font_family(dbhero_ui::code_font())
                    .text_xs()
                    .children(
                        preview
                            .lines()
                            .map(|l| div().truncate().child(l.to_owned()))
                            .collect::<Vec<_>>(),
                    ),
            )
            .child(
                row()
                    .gap_1()
                    .child(
                        p.button("gen-reseed", "refresh", tr::gen_reseed())
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(g) = s.generator.as_mut() {
                                    g.seed =
                                        g.seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        p.button("gen-close", "", tr::cancel())
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss_generator(cx))),
                    )
                    .child(
                        p.button("gen-open", "code", tr::qb_open())
                            .on_click(cx.listener(|s, _, w, cx| s.accept_generator(false, w, cx))),
                    )
                    .child(
                        p.primary_button("gen-run", tr::gen_insert())
                            .on_click(cx.listener(|s, _, w, cx| s.accept_generator(true, w, cx))),
                    ),
            );
        Some(Self::generator_frame(p, title, body, footer, cx))
    }

    fn generator_frame(p: Palette, title: String, body: Div, footer: Div, cx: &App) -> Div {
        let panel = dialog_frame(p)
            .w(px(820.))
            .max_w_full()
            .max_h_full()
            .bg(panel_tint(p.panel, cx))
            .child(
                row()
                    .p_4()
                    .child(bold(tr::gen_title()))
                    .child(div().flex_1())
                    .child(div().text_color(p.muted).truncate().child(title)),
            )
            .child(
                div()
                    .id("gen-body")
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
