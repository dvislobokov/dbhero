use super::*;
use crate::export::{Format, Progress, Rows};
use db::Grid;
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use std::sync::{Arc, atomic::Ordering::Relaxed};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy)]
enum Target {
    Header(usize),
    Cell(usize, usize),
}

// Use the original row index, even when the visible rows are filtered or sorted.
fn row_tsv(row: &[db::Cell]) -> String {
    let mut text = String::new();
    for (i, cell) in row.iter().enumerate() {
        if i > 0 {
            text.push('\t');
        }
        if cell.contains(['\t', '\n', '\r', '"']) {
            text.push('"');
            text.push_str(&cell.replace('"', "\"\""));
            text.push('"');
        } else {
            text.push_str(cell);
        }
    }
    text
}

fn copy_item(title: &'static str, text: impl Fn() -> String + 'static) -> PopupMenuItem {
    PopupMenuItem::new(title)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text())))
}

#[cfg(test)]
mod tests {
    use super::{db, row_tsv};

    #[test]
    fn clipboard_row_keeps_full_values_and_quotes_embedded_separators() {
        let long = "я".repeat(900);
        let row = [long.as_str(), "a\tb", "c\n\"d\"", ""].map(|s| db::Cell {
            text: s.into(),
            kind: db::Kind::Text,
        });
        assert_eq!(
            row_tsv(&row),
            format!("{long}\t\"a\tb\"\t\"c\n\"\"d\"\"\"\t")
        );
    }
}

#[derive(Default)]
pub(super) struct ExportStatus {
    task: Option<Arc<Progress>>,
    message: String,
    failed: bool,
}
impl Drop for ExportStatus {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.cancelled.store(true, Relaxed);
        }
    }
}
struct VisibleRows {
    filter: String,
    sort: Option<(usize, bool)>,
    indices: Rc<Vec<usize>>,
}

pub(super) struct Output {
    pub plan: explain::Panel,
    pub filter: Entity<InputState>,
    grid: Arc<Grid>,
    scroll: ScrollHandle,
    rows_scroll: UniformListScrollHandle,
    widths: Rc<Vec<f32>>,
    visible_rows: RefCell<Option<VisibleRows>>,
    pub sql: String,
    show_export: bool,
    all: bool,
    format: Format,
    error: Option<String>,
    time: String,
    sort: Option<(usize, bool)>,
    selected: Option<(usize, usize)>,
    inspect: bool,
}
impl Output {
    pub fn new(w: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self {
            plan: Default::default(),
            filter: input("Фильтр", "", w, cx),
            grid: Arc::default(),
            scroll: ScrollHandle::new(),
            rows_scroll: UniformListScrollHandle::new(),
            widths: Rc::default(),
            visible_rows: RefCell::default(),
            sql: String::new(),
            show_export: false,
            all: false,
            format: Format::default(),
            error: None,
            time: String::new(),
            sort: None,
            selected: None,
            inspect: false,
        }
    }
    pub fn clear(&mut self) {
        self.plan = Default::default();
        self.grid = Arc::default();
        self.visible_rows.take();
        self.widths = Rc::default();
        self.scroll = ScrollHandle::new();
        self.rows_scroll = UniformListScrollHandle::new();
        self.show_export = false;
        self.all = false;
        self.error = None;
        self.time.clear();
        self.sort = None;
        self.selected = None;
        self.inspect = false
    }
    pub fn complete(&mut self, result: anyhow::Result<Grid>, start: Instant) {
        self.time = format!("{} мс", start.elapsed().as_millis());
        match result {
            Ok(grid) => {
                let mut widths = vec![46.];
                for (j, name) in grid.columns.iter().enumerate() {
                    let len = grid
                        .rows
                        .iter()
                        .take(80)
                        .map(|row| row[j].chars().take(44).count())
                        .max()
                        .unwrap_or(0)
                        .max(name.chars().count() + 4);
                    widths.push((len as f32 * 8. + 28.).clamp(92., 380.))
                }
                self.widths = Rc::new(widths);
                self.visible_rows.take();
                self.grid = Arc::new(grid);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }
    fn indices(&self, cx: &App) -> Rc<Vec<usize>> {
        let filter = self.filter.read(cx).value().to_lowercase();
        // Editing SQL and navigating completions should not rescan or sort the result.
        if let Some(rows) = self.visible_rows.borrow().as_ref()
            && rows.sort == self.sort
            && rows.filter == filter
        {
            return rows.indices.clone();
        }
        let mut ids: Vec<_> = (0..self.grid.rows.len())
            .filter(|&i| {
                filter.is_empty()
                    || self.grid.rows[i]
                        .iter()
                        .any(|v| v.to_lowercase().contains(&filter))
            })
            .collect();
        if let Some((j, reverse)) = self.sort {
            let number = ids
                .iter()
                .all(|i| self.grid.rows[*i][j].parse::<f64>().is_ok());
            ids.sort_by(|&a, &b| {
                let (a, b) = (&self.grid.rows[a][j], &self.grid.rows[b][j]);
                let order = if number {
                    a.parse::<f64>().unwrap().total_cmp(&b.parse().unwrap())
                } else {
                    a.cmp(b)
                };
                if reverse { order.reverse() } else { order }
            })
        }
        let indices = Rc::new(ids);
        self.visible_rows.replace(Some(VisibleRows {
            filter,
            sort: self.sort,
            indices: indices.clone(),
        }));
        indices
    }
}
impl Workspace {
    fn result_menu(
        &self,
        target: Rc<Cell<Option<Target>>>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let view = cx.weak_entity();
        let id = self.doc().id;
        let out = &self.doc().output;
        let grid = out.grid.clone();
        let sort = out.sort;
        move |mut menu, _, _| {
            let Some(target) = target.take() else {
                return menu;
            };
            let j = match target {
                Target::Header(j) => j,
                Target::Cell(i, j) => {
                    let value = grid.clone();
                    let row = grid.clone();
                    menu = menu
                        .item(copy_item(
                            "Копировать значение",
                            move || value.rows[i][j].text.clone(),
                        ))
                        .item(copy_item("Копировать строку", move || {
                            row_tsv(&row.rows[i])
                        }));
                    j
                }
            };
            let name = grid.columns[j].clone();
            let order = |title: &'static str, next: Option<(usize, bool)>| {
                let view = view.clone();
                let grid = grid.clone();
                PopupMenuItem::new(title)
                    .checked(next.is_some() && sort == next)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |s, cx| {
                            let doc = s.doc_mut();
                            if doc.id == id && Arc::ptr_eq(&doc.output.grid, &grid) {
                                doc.output.sort = next;
                                cx.notify();
                            }
                        });
                    })
            };
            menu.item(copy_item("Копировать имя столбца", move || name.clone()))
                .separator()
                .item(order("По возрастанию", Some((j, false))))
                .item(order("По убыванию", Some((j, true))))
                .item(order("Сбросить сортировку", None).disabled(sort.is_none()))
        }
    }

    pub(super) fn results(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let out = &self.doc().output;
        let data = self.doc().table_index().is_some();
        let mut bar = p.strip().gap_1().px_2();
        if out.plan.available() {
            for (show_plan, id, icon, title) in [
                (false, "show-result", "grid", "Результат"),
                (true, "show-plan", "schema", "План"),
            ] {
                bar = bar.child(
                    p.button(id, icon, title)
                        .when(out.plan.visible == show_plan, |tab| {
                            tab.bg(p.selected).text_color(p.blue)
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.doc_mut().output.plan.visible = show_plan;
                            cx.notify();
                        })),
                );
            }
            if out.plan.visible {
                return self.plan_panel(bar, cx);
            }
        } else {
            bar = bar.child(glyph("grid")).child(bold(if data {
                "Данные"
            } else {
                "Результат"
            }));
        }
        let grid = &out.grid;
        let ids = out.indices(cx);
        let mut tools = bar
            .child(div().text_color(p.muted).child(if grid.truncated {
                format!("{} · первые 200", ids.len())
            } else {
                ids.len().to_string()
            }))
            .child(
                div()
                    .text_color(if out.error.is_some() { p.bad } else { p.good })
                    .child(out.time.clone()),
            )
            .child(div().flex_1())
            .child(
                div().min_w(px(70.)).w(px(120.)).child(
                    Input::new(&out.filter)
                        .prefix(glyph("filter"))
                        .small()
                        .cleanable(true),
                ),
            );
        tools = tools
            .child(p.button("copy", "copy", "Копировать").on_click(cx.listener(
                move |s, _, _, cx| {
                    let out = &mut s.doc_mut().output;
                    let mut tsv = out.grid.columns.join("\t");
                    for &i in out.indices(cx).iter() {
                        tsv.push('\n');
                        tsv.push_str(&row_tsv(&out.grid.rows[i]))
                    }
                    cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                    out.time = "Скопировано".into();
                    cx.notify()
                },
            )))
            .child(
                p.button("record", "panel", "Запись")
                    .when(out.inspect, |d| d.bg(p.selected))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let out = &mut s.doc_mut().output;
                        out.inspect = !out.inspect;
                        cx.notify()
                    })),
            );
        if !grid.columns.is_empty() {
            tools = tools.child(
                p.button("export", "export", "Экспорт")
                    .when(out.show_export, |d| d.bg(p.selected).text_color(p.blue))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let out = &mut s.doc_mut().output;
                        out.show_export = !out.show_export;
                        cx.notify()
                    })),
            );
        }
        let mut page = col().size_full().child(tools);
        if out.show_export {
            page = page.child(self.export_panel(data, out, ids.len(), cx));
        }
        if let Some(err) = &out.error {
            return page.child(div().p_4().text_color(p.bad).child(err.clone()));
        }
        if grid.columns.is_empty() {
            return page.child(div().p_4().text_color(p.muted).child(if self.doc().busy {
                "Выполняется запрос…"
            } else {
                "Выполните запрос с помощью Ctrl+Enter"
            }));
        }
        let widths = out.widths.clone();
        let width = px(widths.iter().sum());
        let height = px(if self.compact { 24. } else { 31. });
        let cell = move |j: usize| {
            div()
                .flex_none()
                .w(px(widths[j]))
                .h_full()
                .line_height(height)
                .px_3()
                .border_r_1()
                .border_color(p.line)
                .truncate()
        };
        let line = move || {
            row()
                .flex_none()
                .gap_0()
                .w(width)
                .min_w_full()
                .h(height)
                .border_b_1()
                .border_color(p.line)
        };
        // One deferred context menu per sheet, rather than a menu state per cell.
        let target = Rc::new(Cell::new(None));
        let mut header = line()
            .bg(p.bar)
            .child(cell(0).text_color(p.muted).child("#"));
        for (j, name) in grid.columns.iter().enumerate() {
            let arrow = match out.sort {
                Some((k, rev)) if j == k => {
                    if rev {
                        "  ↓"
                    } else {
                        "  ↑"
                    }
                }
                _ => "",
            };
            let hit = target.clone();
            header = header.child(
                cell(j + 1)
                    .id(("col", j))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{name}{arrow}"))
                    .hover(move |d| d.bg(p.hover))
                    .on_mouse_down(MouseButton::Right, move |_, _, _| {
                        hit.set(Some(Target::Header(j)))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let out = &mut s.doc_mut().output;
                        out.sort = Some((j, out.sort == Some((j, false))));
                        cx.notify()
                    })),
            )
        }
        let rows = ids.clone();
        let data_grid = grid.clone();
        let selected = out.selected;
        let menu = self.result_menu(target.clone(), cx);
        let list = uniform_list(
            "result-rows",
            rows.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                let grid = &data_grid;
                range
                    .map(|n| {
                        let i = rows[n];
                        let mut line = line()
                            .id(("row", i))
                            .hover(move |d| d.bg(p.hover))
                            .when(selected.is_some_and(|(k, _)| i == k), |d| d.bg(p.selected))
                            .child(cell(0).text_color(p.muted).child((n + 1).to_string()));
                        for (j, value) in grid.rows[i].iter().enumerate() {
                            let snippet = if value.len() > 512 {
                                format!("{}…", value.chars().take(160).collect::<String>())
                            } else {
                                value.text.clone()
                            };
                            let hit = target.clone();
                            line = line.child(
                                cell(j + 1)
                                    .id(SharedString::from(format!("cell:{i}:{j}")))
                                    .cursor_pointer()
                                    .when(selected == Some((i, j)), |d| {
                                        d.border_1().border_color(p.blue)
                                    })
                                    .when(value.parse::<f64>().is_ok(), |d| {
                                        d.text_right().font_family("Consolas")
                                    })
                                    .child(snippet)
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |s, _, _, cx| {
                                            hit.set(Some(Target::Cell(i, j)));
                                            s.doc_mut().output.selected = Some((i, j));
                                            cx.notify();
                                        }),
                                    )
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.doc_mut().output.selected = Some((i, j));
                                        cx.notify()
                                    })),
                            )
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(out.rows_scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full();
        let sheet = col()
            .flex_1()
            .id(if data { "data-sheet" } else { "sql-sheet" })
            .track_scroll(&out.scroll)
            .overflow_x_scroll()
            .child(
                col()
                    .h_full()
                    .w(width)
                    .min_w_full()
                    .child(header)
                    .child(list),
            );
        let mut body = div()
            .flex()
            .min_h_0()
            .flex_1()
            .child(sheet.context_menu(menu));
        if out.inspect
            && let Some(i) = out
                .selected
                .map(|x| x.0)
                .filter(|i| ids.contains(i))
                .or_else(|| ids.first().copied())
        {
            let mut inspector = col()
                .id("record-view")
                .overflow_y_scroll()
                .bg(p.panel)
                .w(px(236.))
                .border_l_1()
                .border_color(p.line)
                .p_3()
                .gap_2()
                .child(bold("Запись"));
            for (j, name) in grid.columns.iter().enumerate() {
                inspector = inspector
                    .child(div().text_color(p.muted).child(name.clone()))
                    .child(
                        div()
                            .bg(p.bg)
                            .border_1()
                            .border_color(p.line)
                            .p_2()
                            .child(grid.rows[i][j].text.clone()),
                    )
            }
            body = body.child(inspector)
        }
        page.child(body)
    }
}

impl Workspace {
    fn export_panel(&self, data: bool, out: &Output, count: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let mut bar = p.strip().px_2().gap_1();
        for (all, label) in [
            (false, format!("Видимые · {count}")),
            (
                true,
                if data {
                    "Вся таблица"
                } else {
                    "Весь запрос"
                }
                .into(),
            ),
        ] {
            bar = bar.child(
                p.button(if all { "all-rows" } else { "filtered-rows" }, "", label)
                    .when(out.all == all, |d| d.bg(p.selected).text_color(p.blue))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.doc_mut().output.all = all;
                        cx.notify()
                    })),
            );
        }
        bar = bar.child(div().flex_1());
        for (format, label) in [
            (Format::Json, "JSON"),
            (Format::Csv, "CSV"),
            (Format::Xlsx, "Excel"),
        ] {
            bar = bar.child(
                p.button(format.extension(), "", label)
                    .when(out.format == format, |d| {
                        d.bg(p.selected).text_color(p.blue)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.doc_mut().output.format = format;
                        cx.notify()
                    })),
            );
        }
        bar = bar.child(
            p.button("save-export", "export", "Сохранить…")
                .text_color(if self.export.task.is_some() {
                    p.muted
                } else {
                    p.blue
                })
                .on_click(cx.listener(move |s, _, _, cx| s.start_export(data, cx))),
        );
        let hint = if out.all {
            "Последний запрос выполнится заново без фильтра и сортировки сетки. LIMIT в SQL сохранится."
        } else if out.grid.truncated {
            "Только строки из первых 200 с учётом фильтра и сортировки."
        } else {
            "Строки из результата с учётом фильтра и сортировки."
        };
        col().flex_none().child(bar).child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(p.muted)
                .child(hint),
        )
    }

    pub(super) fn export_status(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let bar = row().flex_1().min_w_0().justify_end();
        if let Some(task) = &self.export.task {
            let count = task.written.load(Relaxed);
            let task = task.clone();
            bar.child(format!("Экспорт · {count} строк")).child(
                p.button(
                    "cancel-export",
                    "close",
                    if task.cancelled.load(Relaxed) {
                        "Отмена…"
                    } else {
                        "Отменить"
                    },
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    task.cancelled.store(true, Relaxed);
                    cx.notify()
                })),
            )
        } else {
            bar.child(
                div()
                    .truncate()
                    .text_color(if self.export.failed { p.bad } else { p.good })
                    .child(self.export.message.clone()),
            )
        }
    }

    fn start_export(&mut self, data: bool, cx: &mut Context<Self>) {
        if self.export.task.is_some() {
            return;
        }
        let out = &self.doc().output;
        let format = out.format;
        let rows = if out.all {
            Rows::All(self.source.clone(), out.sql.clone())
        } else {
            Rows::Visible(out.grid.clone(), out.indices(cx).as_ref().clone())
        };
        let name = if data {
            self.doc()
                .table_index()
                .map(|i| self.tables[i].name.as_str())
                .unwrap_or("table")
        } else {
            "result"
        };
        let name = name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        let file = format!("{name}.{}", format.extension());
        let picker = cx.prompt_for_new_path(std::path::Path::new(""), Some(&file));
        let progress = Arc::new(Progress::default());
        self.export.task = Some(progress.clone());
        self.export.message.clear();
        cx.notify();
        let watch = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(std::time::Duration::from_millis(300)).await;
                let active = this.update(cx, |s, cx| {
                    if s.export
                        .task
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(p, &watch))
                    {
                        cx.notify();
                        true
                    } else {
                        false
                    }
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        let source = self.source.clone();
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => {
                    let task = progress.clone();
                    cx.background_executor()
                        .spawn(async move {
                            crate::logging::operation(
                                &source,
                                "export",
                                || crate::export::save(&path, format, rows, &task),
                                |n| *n,
                            )
                        })
                        .await
                        .map(Some)
                }
                Ok(Err(err)) => Err(err),
                _ => Ok(None),
            };
            let _ = this.update(cx, |s, cx| {
                s.export.task = None;
                s.export.failed = false;
                s.export.message = match result {
                    Ok(Some(count)) => format!(
                        "{} · сохранено строк: {count}",
                        format.extension().to_uppercase()
                    ),
                    Ok(None) => String::new(),
                    Err(_) if progress.cancelled.load(Relaxed) => "Экспорт отменён".into(),
                    Err(err) => {
                        s.export.failed = true;
                        format!("Ошибка экспорта · {err:#}")
                    }
                };
                cx.notify()
            });
        })
        .detach();
    }
}
