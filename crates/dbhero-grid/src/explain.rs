//! Query plan panel shown in the result grid.
mod graph;
pub mod mssql;
use super::*;
use anyhow::{Context as _, Result};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Default)]
pub struct Panel {
    pub visible: bool,
    pub context: String,
    pub state: PlanState,
    pub scroll: UniformListScrollHandle,
    pub selected: Option<usize>,
    pub collapsed: HashSet<usize>,
    pub graph: graph::View,
}
impl Panel {
    pub fn available(&self) -> bool {
        !matches!(self.state, PlanState::Empty)
    }
}

#[derive(Default)]
pub enum PlanState {
    #[default]
    Empty,
    Loading,
    Ready(Plan),
    Failed(String),
}

pub struct Plan {
    pub raw: String,
    graph: Option<graph::Layout>,
    pub sql: String,
    pub nodes: Vec<Node>,
    pub planning: Option<f64>,
    pub execution: Option<f64>,
    pub peak: f64,
}

pub struct Node {
    depth: usize,
    end: usize,
    name: String,
    object: String,
    estimate: Option<f64>,
    rows: Option<f64>,
    loops: Option<u64>,
    cost: f64,
    time: Option<f64>,
    fields: Value,
}

impl Node {
    fn metric(&self, timed: bool) -> Option<f64> {
        if timed { self.time } else { Some(self.cost) }
    }

    fn peak(nodes: &[Self]) -> f64 {
        // A missing runtime in a partially instrumented plan isn't a cost in ms.
        let timed = nodes.iter().any(|n| n.time.is_some());
        nodes
            .iter()
            .filter_map(|n| n.metric(timed))
            .fold(0., f64::max)
    }

    fn estimate_text(&self) -> String {
        self.fields["EstimateRows"].as_str().map_or_else(
            || self.estimate.map_or_else(|| "—".into(), |v| v.to_string()),
            str::to_owned,
        )
    }

    fn warned(&self) -> bool {
        !self.fields["Warnings"].is_null() || !self.fields["QueryWarnings"].is_null()
    }

    fn icon(&self) -> &'static str {
        if self.name.contains("Seek") || self.name.contains("Index") {
            "index"
        } else if self.name.contains("Scan") {
            "grid"
        } else if self.name.contains("Join") || self.name.starts_with("Nested Loop") {
            "refs"
        } else if self.name.contains("Filter") {
            "filter"
        } else if self.name.contains("Compute") || self.name.contains("Aggregate") {
            "function"
        } else {
            "schema"
        }
    }

    fn flatten(mut value: Value, depth: usize, nodes: &mut Vec<Node>) -> Result<()> {
        let name = value["Node Type"]
            .as_str()
            .context(tr::node_type())?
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
            estimate: value["Plan Rows"].as_f64(),
            rows: value["Actual Rows"].as_f64(),
            loops: value["Actual Loops"].as_u64(),
            cost: value["Total Cost"].as_f64().unwrap_or_default(),
            // PostgreSQL reports inclusive time averaged across loops.
            time: value["Actual Total Time"]
                .as_f64()
                .map(|ms| ms * value["Actual Loops"].as_f64().unwrap_or(1.)),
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
    pub fn parse(mut value: Value, sql: String) -> Result<Self> {
        let json = serde_json::to_string_pretty(&value)?;
        let root = value.get_mut(0).context(tr::no_plan())?;
        let mut nodes = Vec::new();
        Node::flatten(
            root.get_mut("Plan").context(tr::no_plan_tree())?.take(),
            0,
            &mut nodes,
        )?;
        let peak = Node::peak(&nodes);
        Ok(Self {
            raw: json,
            graph: None,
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

pub trait PlanHost: GridHost {
    fn plan_panel(&self, mut bar: Div, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let panel = &self.doc().output().plan;
        let plan = match &panel.state {
            PlanState::Ready(plan) => plan,
            state => {
                let message = match state {
                    PlanState::Failed(error) => div().text_color(p.bad).child(error.clone()),
                    _ => div().text_color(p.muted).child(tr::building_plan()),
                };
                return col().size_full().child(bar).child(message.p_4());
            }
        };
        let analyzed = plan.execution.is_some() || plan.nodes.iter().any(|n| n.rows.is_some());
        let timed = plan.nodes.iter().any(|n| n.time.is_some());
        let summary = |name: &str, ms: f64| {
            row()
                .gap_1()
                .child(div().text_color(p.muted).child(name.to_owned()))
                .child(bold(tr::plan_ms(ms)))
        };
        bar = bar
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_xs()
                    .text_color(p.muted)
                    .child(panel.context.clone()),
            )
            .when_some(plan.planning, |bar, ms| {
                bar.child(summary(tr::planning(), ms))
            })
            .when_some(plan.execution, |bar, ms| {
                bar.child(summary(tr::execution(), ms))
            })
            .when(!analyzed, |bar| {
                bar.child(div().text_color(p.muted).child(tr::estimate_only()))
            })
            .child(
                p.button(
                    "copy-plan",
                    "copy",
                    if plan.graph.is_some() { "XML" } else { "JSON" },
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    if let PlanState::Ready(plan) = &s.doc().output().plan.state {
                        cx.write_to_clipboard(ClipboardItem::new_string(plan.raw.clone()));
                    }
                })),
            );
        let mut body = col().size_full().child(bar);
        if let Some(layout) = &plan.graph {
            body = body.child(graph::controls(panel, layout, p, cx));
            if !panel.graph.tree {
                return body.child(graph::diagram(panel, plan, layout, p, cx));
            }
        }
        let head = row()
            .h(px(30.))
            .flex_none()
            .px_3()
            .bg(p.panel)
            .text_color(p.muted)
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_1().child(tr::operation()))
            .child(num(tr::estimated_rows(), 106.))
            .when(analyzed, |r| {
                r.child(num(tr::actual(), 79.)).child(num(tr::loops(), 65.))
            })
            .child(num(if timed { tr::time_ms() } else { tr::cost() }, 165.));
        let visible = plan.visible(&panel.collapsed);
        let list = uniform_list(
            ("plan-nodes", self.doc().id()),
            visible.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let panel = &s.doc().output().plan;
                let PlanState::Ready(plan) = &panel.state else {
                    return Vec::new();
                };
                range
                    .map(|pos| {
                        let i = visible[pos];
                        let node = &plan.nodes[i];
                        let metric = node.metric(timed);
                        let percentage = if plan.peak > 0. {
                            metric.unwrap_or_default() / plan.peak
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
                        let symbol = node.icon();
                        let mut line = row()
                            .id(("plan-row", i))
                            .debug_selector(move || format!("plan-row-{i}"))
                            .h(px(34.))
                            .w_full()
                            .px_3()
                            .border_b_1()
                            .border_color(p.line)
                            .cursor_pointer()
                            .when(selected, |r| r.bg(p.selected))
                            .when(!selected, |r| r.hover(move |r| r.bg(p.hover)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let panel = &mut s.doc_mut().output_mut().plan;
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
                                                    let panel = &mut s.doc_mut().output_mut().plan;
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
                                    .when(node.warned(), |row| {
                                        row.child(bold("!").text_color(graph::warning_color(p)))
                                    })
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
                            .child(num(node.estimate_text(), 106.).text_color(p.muted));
                        if analyzed {
                            let actual = node.rows.unwrap_or_default();
                            let skew = node.rows.is_some()
                                && node.estimate.is_some_and(|estimate| {
                                    actual.max(estimate) >= 10. * actual.min(estimate).max(1.)
                                });
                            line = line
                                .child(
                                    num(
                                        node.rows.map_or_else(|| "—".into(), |n| n.to_string()),
                                        79.,
                                    )
                                    .when(skew, |d| d.text_color(p.bad)),
                                )
                                .child(num(
                                    node.loops.map_or_else(|| "—".into(), |n| n.to_string()),
                                    65.,
                                ));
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
                                    num(
                                        metric.map_or_else(|| "—".into(), |n| format!("{n:.3}")),
                                        86.,
                                    )
                                    .font_family(dbhero_ui::code_font()),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(panel.scroll.clone())
        .flex_1()
        .min_h_0();
        body = body.child(head).child(list);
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
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(dbhero_ui::code_font())
                                .child(text),
                        ),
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
                .child(div().flex_1().truncate().child(if plan.graph.is_some() {
                    tr::plan_operators(plan.nodes.len())
                } else {
                    plan.sql.replace('\n', " ")
                }))
                .child(if analyzed && plan.graph.is_none() {
                    tr::plan_hint()
                } else {
                    tr::node_hint()
                }),
        )
    }
}
impl<V: GridHost> PlanHost for V {}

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
    use super::Plan;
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
        assert_eq!(plan.nodes[3].metric(true), Some(4.));
        assert_eq!(plan.peak, 6.);
        assert!(Plan::parse(json!([]), String::new()).is_err());
    }
}
