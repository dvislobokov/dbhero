//! Export table definitions as source-code models (Go, C#, Java, Prisma, ...).
use super::*;
use dbhero_sql::models::Lang;
use std::path::Path;

pub struct ModelExport {
    title: String,
    tables: Vec<usize>,
    lang: Lang,
}

impl Workspace {
    pub fn open_model_export(&mut self, title: String, tables: Vec<usize>, cx: &mut Context<Self>) {
        if tables.is_empty() {
            return;
        }
        for &i in &tables {
            self.load_table(i, cx);
        }
        let lang = self
            .model_export
            .as_ref()
            .map(|m| m.lang)
            .unwrap_or_default();
        self.model_export = Some(ModelExport {
            title,
            tables,
            lang,
        });
        cx.notify();
    }

    fn model_text(&self, m: &ModelExport) -> Option<String> {
        if m.tables.iter().any(|&i| !self.tables[i].loaded) {
            return None;
        }
        let tables: Vec<Table> = m
            .tables
            .iter()
            .map(|&i| {
                let t = &self.tables[i];
                Table {
                    schema: t.schema.clone(),
                    name: t.name.clone(),
                    primary: t.primary.clone(),
                    fields: t.fields.clone(),
                    links: t.links.clone(),
                    comment: t.comment.clone(),
                    ..Default::default()
                }
            })
            .collect();
        Some(dbhero_sql::models::render(m.lang, &tables))
    }

    pub fn dismiss_model_export(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.model_export.take() {
            let p = self.palette();
            let title = m.title.clone();
            self.dialogs
                .close(cx, move |cx| Self::model_frame(p, &title, m.lang, None, cx));
        }
        cx.notify();
    }

    fn save_model(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.model_export.as_ref() else {
            return;
        };
        let Some(text) = self.model_text(m) else {
            return;
        };
        let ext = m.lang.extension();
        let stem = if m.tables.len() == 1 {
            self.tables[m.tables[0]].name.clone()
        } else {
            "models".into()
        };
        let name = format!(
            "{}.{ext}",
            stem.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_")
        );
        let picker = cx.prompt_for_new_path(Path::new(""), Some(&name));
        cx.spawn_in(w, async move |_, cx| {
            let path = match picker.await {
                Ok(Ok(Some(path))) => path,
                Ok(Err(e)) => {
                    let _ = cx.update(|w, cx| files::report(e, w, cx));
                    return;
                }
                _ => return,
            };
            let result = cx
                .background_executor()
                .spawn(async move { std::fs::write(&path, text) })
                .await;
            if let Err(e) = result {
                let _ = cx.update(|w, cx| files::report(e.into(), w, cx));
            }
        })
        .detach();
    }

    pub fn model_export_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let m = self.model_export.as_ref()?;
        let text = self.model_text(m);
        Some(Self::model_frame(
            self.palette(),
            &m.title,
            m.lang,
            Some(text),
            cx,
        ))
    }

    // `text` is None while closing, Some(None) while columns load.
    fn model_frame(
        p: Palette,
        title: &str,
        lang: Lang,
        text: Option<Option<String>>,
        cx: &Context<Self>,
    ) -> Div {
        let mut langs = row().gap_1().flex_wrap().px_4();
        for (i, l) in Lang::ALL.into_iter().enumerate() {
            langs = langs.child(
                p.button(("model-lang", i), "", l.label())
                    .when(l == lang, |d| d.bg(p.selected).text_color(p.blue))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(m) = s.model_export.as_mut() {
                            m.lang = l;
                            cx.notify();
                        }
                    })),
            );
        }
        let ready = matches!(text, Some(Some(_)));
        let preview = match text.flatten() {
            Some(code) => div()
                .font_family(dbhero_ui::code_font())
                .text_sm()
                .children(
                    code.lines()
                        .map(|l| div().min_h(px(16.)).child(l.replace('\t', "    ")))
                        .collect::<Vec<_>>(),
                ),
            None => div().text_color(p.muted).child(tr::qb_loading()),
        };
        let panel = dialog_frame(p)
            .w(px(760.))
            .max_w_full()
            .h(px(620.))
            .max_h_full()
            .bg(panel_tint(p.panel, cx))
            .child(
                row()
                    .p_4()
                    .child(bold(tr::export_models()))
                    .child(div().flex_1())
                    .child(div().text_color(p.muted).truncate().child(title.to_owned())),
            )
            .child(langs)
            .child(
                div()
                    .id("model-preview")
                    .m_4()
                    .p_2()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .bg(dbhero_ui::editor_tint(p.bg, cx))
                    .overflow_scroll()
                    .child(preview),
            )
            .child(
                row()
                    .gap_1()
                    .px_4()
                    .pb_4()
                    .child(div().flex_1())
                    .child(
                        p.button("model-close", "", tr::cancel())
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss_model_export(cx))),
                    )
                    .when(ready, |r| {
                        r.child(
                            p.button("model-copy", "copy", tr::copy())
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(text) =
                                        s.model_export.as_ref().and_then(|m| s.model_text(m))
                                    {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                })),
                        )
                        .child(
                            p.primary_button("model-save", tr::save())
                                .on_click(cx.listener(|s, _, w, cx| s.save_model(w, cx))),
                        )
                    }),
            );
        motion::dialog(panel).p_4()
    }
}
