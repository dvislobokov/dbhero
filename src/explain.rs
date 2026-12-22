//! Plans share the SQL console session and keep the last result grid available.
use super::*;
use anyhow::{Result, ensure};
use dbhero_grid::explain::{Panel, Plan, PlanState, mssql};
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};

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

fn load(
    source: &Source,
    session: &dbhero_engine::console::Session,
    statement: &dbhero_editor::Statement,
    analyze: bool,
    cancel: &dbhero_engine::Cancel,
) -> Result<(Plan, dbhero_engine::Namespace)> {
    dbhero_engine::logging::operation(
        source,
        if analyze {
            "explain_analyze"
        } else {
            "explain"
        },
        || {
            ensure!(!statement.request.text().is_empty(), tr::enter_sql());
            let (data, ns) = session.plan(source, &statement.request, analyze, cancel)?;
            let sql = statement.original_sql();
            let plan = match data {
                dbhero_engine::console::Plan::Postgres(value) => Plan::parse(value, sql)?,
                dbhero_engine::console::Plan::SqlServer(xml) => mssql::parse(xml, sql)?,
            };
            Ok((plan, ns))
        },
        |(plan, _)| plan.nodes.len(),
    )
}

impl Workspace {
    pub(super) fn explain_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let id = self.doc().id;
        let ms = self.source.dialect() == dbhero_editor::Dialect::Ms;
        Button::new("explain")
            .ghost()
            .small()
            .label(tr::plan())
            .icon(IconName::ChevronDown)
            .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, _| {
                let titles = if ms {
                    [tr::ms_estimate(), tr::ms_actual()]
                } else {
                    [tr::estimate(), tr::analyze()]
                };
                for (title, analyze) in [(titles[0], false), (titles[1], true)] {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                        let _ = view.update(cx, |s, cx| {
                            if s.doc().id == id {
                                s.request_batch(run::Mode::Plan(analyze), w, cx);
                            }
                        });
                    }));
                }
                if ms {
                    let view = view.clone();
                    menu = menu
                        .separator()
                        .item(
                            PopupMenuItem::new(tr::ms_plan_open()).on_click(move |_, w, cx| {
                                let _ = view.update(cx, |s, cx| s.open_files(false, w, cx));
                            }),
                        );
                }
                menu
            })
    }

    pub(super) fn start_plan(
        &mut self,
        statement: dbhero_editor::Statement,
        analyze: bool,
        cx: &mut Context<Self>,
    ) {
        let source = self.source.clone();
        let Content::Sql(console) = &self.doc().content else {
            return;
        };
        let session = console.session.clone();
        let cancel = self.start_job(self.active, cx);
        let doc = self.doc_mut();
        let id = doc.id;
        doc.output.plan = Panel {
            visible: true,
            state: PlanState::Loading,
            ..Default::default()
        };
        let task = cx.background_executor().spawn(async move {
            load(&source, &session, &statement, analyze, &cancel)
                .map_err(|e| statement.problem(e, cancel.requested()))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(doc) = v.docs.iter_mut().find(|d| d.id == id) {
                    doc.finish_job(result.as_ref().ok().map(|(_, ns)| ns), result.is_err());
                    doc.output.plan.state = match result {
                        Ok((plan, context)) => {
                            doc.output.plan.context = format!(
                                "{} · {}",
                                context.label(),
                                chrono::Local::now().format("%H:%M:%S")
                            );
                            PlanState::Ready(plan)
                        }
                        Err(e) => {
                            if let Some(c) = doc.sql_mut() {
                                e.mark(&c.editor, cx);
                            }
                            PlanState::Failed(e.message)
                        }
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::prefix;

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
