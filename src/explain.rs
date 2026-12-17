//! PostgreSQL plans are independent of the last result grid and its export SQL.
use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use serde_json::Value;
use std::collections::HashSet;

pub(super) fn prefix(sql: &str) -> Option<(bool, &str)> {
    let (word, rest) = sql.trim_start().split_once(char::is_whitespace)?;
    if !word.eq_ignore_ascii_case("explain") {
        return None;
    }
    let rest = rest.trim_start();
    if let Some((option, query)) = rest.split_once(char::is_whitespace)
        && (option.eq_ignore_ascii_case("analyze") || option.eq_ignore_ascii_case("analyse"))
    {
        return Some((true, query.trim_start()));
    }
    Some((false, rest))
}

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    state: PlanState,
    scroll: UniformListScrollHandle,
    selected: Option<usize>,
    collapsed: HashSet<usize>,
}
impl Panel {
    pub fn available(&self) -> bool {
        !matches!(self.state, PlanState::Empty)
    }
}

#[derive(Default)]
enum PlanState {
    #[default]
    Empty,
    Loading,
    Ready(Plan),
    Failed(String),
}

struct Plan {
    json: String,
    sql: String,
    nodes: Vec<Node>,
    planning: Option<f64>,
    execution: Option<f64>,
    peak: f64,
}

struct Node {
    depth: usize,
    end: usize,
    name: String,
    object: String,
    estimate: u64,
    rows: Option<f64>,
    loops: Option<u64>,
    cost: f64,
    time: Option<f64>,
    fields: Value,
}

impl Node {
    fn metric(&self) -> f64 {
        // EXPLAIN reports inclusive time averaged across loops.
        self.time
            .map(|ms| ms * self.loops.unwrap_or(1) as f64)
            .unwrap_or(self.cost)
    }

    fn flatten(mut value: Value, depth: usize, nodes: &mut Vec<Node>) -> Result<()> {
        let name = value["Node Type"]
            .as_str()
            .context("У узла нет типа")?
            .to_owned();
        let children = value.as_object_mut().and_then(|v| v.remove("Plans"));
        let index = nodes.len();
        let object = ["Relation Name", "Index Name", "CTE Name", "Function Name"]
            .iter()
            .filter_map(|key| value[*key].as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        nodes.push(Node {
            depth,
            end: 0,
            name,
            object,
            estimate: value["Plan Rows"].as_u64().unwrap_or_default(),
            rows: value["Actual Rows"].as_f64(),
            loops: value["Actual Loops"].as_u64(),
            cost: value["Total Cost"].as_f64().unwrap_or_default(),
            time: value["Actual Total Time"].as_f64(),
            fields: value,
        });
        if let Some(Value::Array(children)) = children {
            for child in children {
                Self::flatten(child, depth + 1, nodes)?;
            }
        }
        nodes[index].end = nodes.len();
        Ok(())
    }
}

impl Plan {
    fn parse(mut value: Value, sql: String) -> Result<Self> {
        let json = serde_json::to_string_pretty(&value)?;
        let root = value.get_mut(0).context("PostgreSQL не вернул план")?;
        let mut nodes = Vec::new();
        Node::flatten(
            root.get_mut("Plan")
                .context("В ответе нет дерева плана")?
                .take(),
            0,
            &mut nodes,
        )?;
        let peak = nodes.iter().map(Node::metric).fold(0., f64::max);
        Ok(Self {
            json,
            sql,
            nodes,
            peak,
            planning: root["Planning Time"].as_f64(),
            execution: root["Execution Time"].as_f64(),
        })
    }

    fn visible(&self, collapsed: &HashSet<usize>) -> Vec<usize> {
        let mut indices = Vec::new();
        let mut i = 0;
        while i < self.nodes.len() {
            indices.push(i);
            i = if collapsed.contains(&i) {
                self.nodes[i].end
            } else {
                i + 1
            };
        }
        indices
    }
}

fn load(source: &Source, sql: String, analyze: bool) -> Result<Plan> {
    logging::operation(
        source,
        if analyze {
            "explain_analyze"
        } else {
            "explain"
        },
        || {
            ensure!(!sql.is_empty(), "Введите SELECT для построения плана");
            let value = db::pg::explain(source, &sql, analyze)?;
            Plan::parse(value, sql)
        },
        |plan| plan.nodes.len(),
    )
}

impl Workspace {
    pub(super) fn explain_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let id = self.doc().id;
        Button::new("explain")
            .ghost()
            .small()
            .label("План")
            .icon(IconName::ChevronDown)
            .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, _| {
                for (title, analyze) in [
                    ("EXPLAIN · оценка", false),
                    ("EXPLAIN ANALYZE · выполнить", true),
                ] {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                        let _ = view.update(cx, |s, cx| {
                            if s.doc().id == id {
                                s.request_plan(analyze, w, cx);
                            }
                        });
                    }));
                }
                menu
            })
    }

    pub(super) fn request_plan(&mut self, analyze: bool, w: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc();
        let Content::Sql(c) = &doc.content else {
            return;
        };
        if doc.busy || !self.source.pg() || c.dialect.is_some_and(|d| d != self.language.native) {
            return;
        }
        let id = doc.id;
        let text = c.execution_sql(self.language.native, w, cx);
        let sql = prefix(&text)
            .map_or(text.as_str(), |(_, sql)| sql)
            .trim()
            .trim_end_matches(';')
            .trim_end()
            .to_owned();
        self.dismiss_completion(cx);
        if !analyze {
            return self.start_plan(sql, false, cx);
        }
        let answer = w.prompt(PromptLevel::Warning, "Выполнить EXPLAIN ANALYZE?",
            Some("PostgreSQL выполнит весь запрос в режиме чтения без ограничения предпросмотра. Это может создать нагрузку на сервер."),
            &["Выполнить", "Отмена"], cx);
        cx.spawn_in(w, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| {
                        if s.doc().id == id
                            && !s.doc().busy
                            && let Content::Sql(c) = &s.doc().content
                            && c.execution_sql(s.language.native, w, cx) == text
                        {
                            s.start_plan(sql, true, cx);
                        }
                    })
                });
            }
        })
        .detach();
    }

    fn start_plan(&mut self, sql: String, analyze: bool, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let doc = self.doc_mut();
        let id = doc.id;
        doc.busy = true;
        doc.output.plan = Panel {
            visible: true,
            state: PlanState::Loading,
            ..Default::default()
        };
        if let Some(c) = doc.sql_mut() {
            c.show_history = false;
        }
        let job = cx
            .background_executor()
            .spawn(async move { load(&source, sql, analyze) });
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| format!("{e:#}"));
            let _ = this.update(cx, |s, cx| {
                if let Some(doc) = s.docs.iter_mut().find(|d| d.id == id) {
                    doc.busy = false;
                    doc.output.plan.state = match result {
                        Ok(plan) => PlanState::Ready(plan),
                        Err(error) => PlanState::Failed(error),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn plan_panel(&self, mut bar: Div, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let panel = &self.doc().output.plan;
        let plan = match &panel.state {
            PlanState::Ready(plan) => plan,
            state => {
                let message = match state {
                    PlanState::Failed(error) => div().text_color(p.bad).child(error.clone()),
                    _ => div().text_color(p.muted).child("Построение плана…"),
                };
                return col().size_full().child(bar).child(message.p_4());
            }
        };
        let analyzed = plan.nodes[0].time.is_some();
        let summary = |name: &str, ms: f64| {
            row()
                .gap_1()
                .child(div().text_color(p.muted).child(name.to_owned()))
                .child(bold(format!("{ms:.3} мс")))
        };
        bar =
            bar.child(div().flex_1())
                .when_some(plan.planning, |bar, ms| {
                    bar.child(summary("Планирование", ms))
                })
                .when_some(plan.execution, |bar, ms| {
                    bar.child(summary("Выполнение", ms))
                })
                .when(!analyzed, |bar| {
                    bar.child(div().text_color(p.muted).child("Оценка без выполнения"))
                })
                .child(p.button("copy-plan", "copy", "JSON").on_click(cx.listener(
                    |s, _, _, cx| {
                        if let PlanState::Ready(plan) = &s.doc().output.plan.state {
                            cx.write_to_clipboard(ClipboardItem::new_string(plan.json.clone()));
                        }
                    },
                )));
        let head = row()
            .h(px(30.))
            .flex_none()
            .px_3()
            .bg(p.panel)
            .text_color(p.muted)
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_1().child("Операция"))
            .child(num("Оценка строк", 106.))
            .when(analyzed, |r| {
                r.child(num("Факт", 79.)).child(num("Циклы", 65.))
            })
            .child(num(
                if analyzed {
                    "Время, мс"
                } else {
                    "Стоимость"
                },
                165.,
            ));
        let visible = plan.visible(&panel.collapsed);
        let list = uniform_list(
            ("plan-nodes", self.doc().id),
            visible.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let panel = &s.doc().output.plan;
                let PlanState::Ready(plan) = &panel.state else {
                    return Vec::new();
                };
                range
                    .map(|pos| {
                        let i = visible[pos];
                        let node = &plan.nodes[i];
                        let percentage = if plan.peak > 0. {
                            node.metric() / plan.peak
                        } else {
                            0.
                        };
                        let selected = panel.selected == Some(i);
                        let end = node.end;
                        let tint = if node.name.contains("Index") {
                            p.good
                        } else {
                            p.blue
                        };
                        let symbol = if node.name.contains("Scan") {
                            "grid"
                        } else if node.name.contains("Join") || node.name == "Nested Loop" {
                            "refs"
                        } else {
                            "schema"
                        };
                        let mut line = row()
                            .id(("plan-row", i))
                            .h(px(34.))
                            .w_full()
                            .px_3()
                            .border_b_1()
                            .border_color(p.line)
                            .cursor_pointer()
                            .when(selected, |r| r.bg(p.selected))
                            .when(!selected, |r| r.hover(move |r| r.bg(p.hover)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let panel = &mut s.doc_mut().output.plan;
                                panel.selected = (panel.selected != Some(i)).then_some(i);
                                cx.notify();
                            }))
                            .child(
                                row()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_1()
                                    .overflow_hidden()
                                    .pl(px((node.depth.min(14) * 17) as f32))
                                    .child(div().w(px(20.)).flex_none().when(
                                        node.end > i + 1,
                                        |r| {
                                            r.child(
                                                p.button(
                                                    ("branch", i),
                                                    if panel.collapsed.contains(&i) {
                                                        "right"
                                                    } else {
                                                        "down"
                                                    },
                                                    "",
                                                )
                                                .px_0()
                                                .w(px(19.))
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let panel = &mut s.doc_mut().output.plan;
                                                    if !panel.collapsed.remove(&i) {
                                                        panel.collapsed.insert(i);
                                                        if panel
                                                            .selected
                                                            .is_some_and(|j| j > i && j < end)
                                                        {
                                                            panel.selected = None;
                                                        }
                                                    }
                                                    cx.notify();
                                                })),
                                            )
                                        },
                                    ))
                                    .child(glyph(symbol).text_color(tint).flex_none())
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(node.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(p.muted)
                                            .child(node.object.clone()),
                                    ),
                            )
                            .child(num(node.estimate.to_string(), 106.).text_color(p.muted));
                        if analyzed {
                            let actual = node.rows.unwrap_or_default();
                            let estimate = node.estimate as f64;
                            let skew = actual.max(estimate) >= 10. * actual.min(estimate).max(1.);
                            line = line
                                .child(
                                    num(actual.to_string(), 79.)
                                        .when(skew, |d| d.text_color(p.bad)),
                                )
                                .child(num(node.loops.unwrap_or_default().to_string(), 65.));
                        }
                        line.child(
                            row()
                                .w(px(165.))
                                .flex_none()
                                .child(
                                    div().flex_1().h(px(6.)).bg(p.line).rounded_full().child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(p.blue)
                                            .w(relative(percentage as f32)),
                                    ),
                                )
                                .child(
                                    num(format!("{:.3}", node.metric()), 86.)
                                        .font_family("Consolas"),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(panel.scroll.clone())
        .flex_1()
        .min_h_0();
        let mut body = col().size_full().child(bar).child(head).child(list);
        if let Some(i) = panel.selected {
            let node = &plan.nodes[i];
            let mut details = col()
                .id(("node-details", i))
                .overflow_y_scroll()
                .max_h(px(138.))
                .border_t_1()
                .border_color(p.line)
                .bg(p.panel)
                .px_3()
                .py_2()
                .gap_1()
                .child(bold(format!("{}  {}", node.name, node.object)));
            for (key, value) in node.fields.as_object().unwrap() {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                details = details.child(
                    row()
                        .items_start()
                        .child(
                            div()
                                .w(px(195.))
                                .flex_none()
                                .text_color(p.muted)
                                .child(key.clone()),
                        )
                        .child(div().flex_1().min_w_0().font_family("Consolas").child(text)),
                );
            }
            body = body.child(details);
        }
        body.child(
            row()
                .flex_none()
                .px_3()
                .h(px(29.))
                .border_t_1()
                .border_color(p.line)
                .text_color(p.muted)
                .text_size(px(12.))
                .child(div().flex_1().truncate().child(plan.sql.replace('\n', " ")))
                .child(if analyzed {
                    "Строки за цикл · время за все циклы с дочерними узлами"
                } else {
                    "Нажмите на узел для просмотра деталей"
                }),
        )
    }
}

fn num(text: impl Into<SharedString>, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .text_right()
        .truncate()
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::{Plan, prefix};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn plan_keeps_siblings_and_accounts_for_loops() {
        let plan = Plan::parse(
            json!([{"Plan": {
                "Node Type":"Nested Loop", "Actual Total Time": 6, "Actual Loops": 1,
                "Plans":[
                    {"Node Type":"Sort", "Plans":[{"Node Type":"Index Scan"}]},
                    {"Node Type":"Seq Scan", "Actual Total Time":0.5, "Actual Loops":8}
                ]
            }}]),
            "SELECT 1".into(),
        )
        .unwrap();
        assert_eq!(plan.visible(&HashSet::from([1])), [0, 1, 3]);
        assert_eq!(plan.visible(&HashSet::from([0])), [0]);
        assert_eq!(plan.nodes[3].metric(), 4.);
        assert_eq!(plan.peak, 6.);
        assert!(Plan::parse(json!([]), String::new()).is_err());
    }

    #[test]
    fn explicit_analysis_is_distinct_from_estimation() {
        assert_eq!(
            prefix("  explain\nAnALYZe SELECT 1"),
            Some((true, "SELECT 1"))
        );
        assert_eq!(prefix("EXPLAIN SELECT 2"), Some((false, "SELECT 2")));
        assert_eq!(prefix("SELECT 'EXPLAIN ANALYZE'"), None);
    }
}
