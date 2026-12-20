use super::*;
use quick_xml::{Reader, Writer, events::Event};

pub(super) struct Preview {
    cell: (usize, usize),
    pretty: bool,
    content: Option<Lines>,
    _task: Task<()>,
}
struct Lines {
    label: &'static str,
    lines: Arc<Vec<String>>,
    width: f32,
}

fn xml(value: &str) -> Option<String> {
    let mut reader = Reader::from_str(value);
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    let (mut depth, mut roots) = (0usize, 0);
    loop {
        let event = reader.read_event().ok()?;
        match &event {
            Event::Eof => break,
            Event::DocType(_) => return None,
            Event::Start(_) | Event::Empty(_) => {
                if depth == 0 {
                    roots += 1;
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
                if depth > 128 {
                    return None;
                }
            }
            Event::End(_) => depth = depth.checked_sub(1)?,
            Event::Text(s) if depth == 0 && !s.iter().all(u8::is_ascii_whitespace) => {
                return None;
            }
            _ => (),
        }
        writer.write_event(event).ok()?;
        if writer.get_ref().len() > 8 * 1024 * 1024 {
            return None;
        }
    }
    if depth != 0 || roots != 1 {
        return None;
    }
    String::from_utf8(writer.into_inner()).ok()
}
fn format_value(cell: &db::Cell, pretty: bool) -> (&'static str, std::borrow::Cow<'_, str>) {
    let text = cell.text.as_str();
    if cell.kind == db::Kind::Null {
        return ("NULL", "NULL".into());
    }
    if cell.kind == db::Kind::Binary {
        return ("HEX", text.into());
    }
    if pretty && text.len() <= 1024 * 1024 {
        let value = text.trim();
        if value.starts_with(['[', '{'])
            && let Ok(out) = dbhero_sql::json::format(value, true)
        {
            return ("JSON", out.into());
        }
        if value.starts_with('<')
            && let Some(out) = xml(value)
        {
            return ("XML", out.into());
        }
    }
    ("TEXT", text.into())
}
impl Lines {
    fn new(cell: &db::Cell, pretty: bool) -> Self {
        let (label, value) = format_value(cell, pretty);
        let mut lines = vec![];
        let mut longest = 0;
        for mut line in value.split('\n') {
            line = line.trim_end_matches('\r');
            loop {
                // Bound layout cost even for a single multi-megabyte line.
                let end = line.char_indices().nth(80).map_or(line.len(), |(i, _)| i);
                let current = line[..end].replace('\t', "    ");
                longest = longest.max(current.chars().count());
                lines.push(current);
                if end == line.len() {
                    break;
                }
                line = &line[end..];
            }
        }
        Self {
            label,
            lines: Arc::new(lines),
            width: longest as f32 * 8.5 + 24.,
        }
    }
}

pub trait InspectorHost: GridHost {
    fn inspector(&self, ids: &[usize], cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette();
        let doc = self.doc();
        let out = doc.output();
        if !out.inspect {
            return None;
        }
        let (i, j) = out.selected.filter(|(i, _)| ids.contains(i)).or_else(|| {
            ids.first()
                .zip(out.layout.order.first())
                .map(|(&i, &j)| (i, j))
        })?;
        let grid = &out.grid;
        let mut panel = col()
            .flex_none()
            .w(relative(0.42))
            .min_w(px(236.))
            .bg(panel_tint(p.panel, cx))
            .border_l_1()
            .border_color(p.line)
            .child(
                row()
                    .flex_none()
                    .h(px(36.))
                    .gap_1()
                    .px_1()
                    .children(
                        [(false, tr::record()), (true, tr::cell_value())]
                            .into_iter()
                            .map(|(value, label)| {
                                p.button(("record-mode", value as usize), "", label)
                                    .when(value == out.cell_view, |b| {
                                        b.bg(p.selected).text_color(p.blue)
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.doc_mut().output_mut().cell_view = value;
                                        cx.notify();
                                    }))
                            }),
                    )
                    .child(div().flex_1())
                    .child(p.button("close-record", "close", "").on_click(cx.listener(
                        |v, _, _, cx| {
                            v.doc_mut().output_mut().inspect = false;
                            cx.notify();
                        },
                    ))),
            );
        if !out.cell_view {
            let mut list = col().id("record-view").overflow_y_scroll().p_2().gap_1();
            for &k in &out.layout.order {
                let name = &grid.columns[k];
                let cell = &grid.rows[i][k];
                let snippet = Self::prefs(cx).grid.display(cell, grid.temporal(k));
                list = list
                    .child(div().text_xs().text_color(p.muted).child(name.clone()))
                    .child(
                        div()
                            .id(("record-field", k))
                            .p_2()
                            .rounded_sm()
                            .bg(p.bg)
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .child(div().line_clamp(3).child(snippet))
                            .on_click(cx.listener(move |v, _, w, cx| {
                                let out = &mut v.doc_mut().output_mut();
                                out.select((i, k), false, w);
                                out.cell_view = true;
                                cx.notify();
                            })),
                    );
            }
            return Some(panel.child(list));
        }
        let pretty = out.pretty;
        let id = doc.id();
        let mut preview = out.preview.borrow_mut();
        if preview
            .as_ref()
            .is_none_or(|v| v.cell != (i, j) || v.pretty != pretty)
        {
            let grid = grid.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(55))
                    .await;
                let data = grid.clone();
                let content = cx
                    .background_executor()
                    .spawn(async move { Lines::new(&data.rows[i][j], pretty) })
                    .await;
                let _ = this.update(cx, |v, cx| {
                    if let Some(doc) = v.docs().iter().find(|d| d.id() == id)
                        && Arc::ptr_eq(&doc.output().grid, &grid)
                        && let Some(preview) = doc.output().preview.borrow_mut().as_mut()
                        && preview.cell == (i, j)
                        && preview.pretty == pretty
                    {
                        preview.content = Some(content);
                        cx.notify();
                    }
                });
            });
            *preview = Some(Preview {
                cell: (i, j),
                pretty,
                content: None,
                _task: task,
            });
        }
        let Some(data) = preview.as_ref().and_then(|v| v.content.as_ref()) else {
            return Some(panel);
        };
        let lines = data.lines.clone();
        let original = grid.clone();
        panel = panel.child(
            row()
                .gap_1()
                .px_2()
                .h(px(34.))
                .flex_none()
                .child(div().flex_1().truncate().child(grid.columns[j].clone()))
                .child(div().text_xs().text_color(p.muted).child(format!(
                    "{} · {} B",
                    data.label,
                    grid.rows[i][j].len()
                )))
                .when(self.json_available(i, j), |bar| {
                    bar.child(
                        p.button("json-editor", "code", "")
                            .px_1()
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(tr::json_open()).build(w, cx)
                            })
                            .on_click(cx.listener(move |v, _, w, cx| v.open_json(i, j, w, cx))),
                    )
                })
                .child(
                    p.button("format-value", "format", "")
                        .px_1()
                        .when(pretty, |b| b.bg(p.selected))
                        .tooltip(|w, cx| {
                            gpui_component::tooltip::Tooltip::new(tr::pretty_value()).build(w, cx)
                        })
                        .on_click(cx.listener(|v, _, _, cx| {
                            let out = &mut v.doc_mut().output_mut();
                            out.pretty = !out.pretty;
                            cx.notify();
                        })),
                )
                .child(
                    p.button("copy-value", "copy", "")
                        .px_1()
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                original.rows[i][j].text.clone(),
                            ))
                        }),
                ),
        );
        let list = uniform_list(
            ("cell-lines", i * grid.columns.len() + j),
            lines.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
                range
                    .map(|n| {
                        div()
                            .px_2()
                            .h(px(21.))
                            .line_height(px(21.))
                            .font_family(dbhero_ui::code_font())
                            .text_size(px(13.))
                            .whitespace_nowrap()
                            .child(lines[n].clone())
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h_full()
        .min_w_full()
        .w(px(data.width));
        Some(
            panel.child(
                col()
                    .id("value-scroll")
                    .flex_1()
                    .overflow_x_scroll()
                    .bg(p.bg)
                    .child(list),
            ),
        )
    }
}
impl<V: GridHost> InspectorHost for V {}

#[cfg(test)]
mod tests {
    use super::{Lines, format_value, xml};
    use dbhero_engine::{Cell, Kind};
    #[test]
    fn pretty_or_keep_original() {
        let cell = |text: &str| Cell {
            kind: Kind::Text,
            text: text.into(),
        };
        assert_eq!(format_value(&cell(r#"{"n":1}"#), true).0, "JSON");
        assert_eq!(format_value(&cell("<x><a>3</a></x>"), true).0, "XML");
        assert_eq!(format_value(&cell("<x>"), true).0, "TEXT");
        assert!(xml("<!DOCTYPE x><x/>").is_none());
        let long = "ю".repeat(100_000);
        let lines = Lines::new(&cell(&long), true);
        assert_eq!(lines.lines.concat(), long);
    }
}
