//! Prompt for named values without adding them to the editor, tab snapshots or logs.
use super::*;
use gpui_component::input::InputEvent;
use run::{Batch, Mode};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Text,
    Number,
    Null,
}
struct Field {
    name: String,
    value: Entity<InputState>,
    kind: Type,
}
pub struct Dialog {
    batch: Batch,
    fields: Vec<Field>,
    error: Option<String>,
}

fn literal(d: dbhero_editor::Dialect, kind: Type, value: &str) -> Option<String> {
    match kind {
        Type::Text => (!value.contains('\0')).then(|| d.text_literal(value)),
        Type::Null => Some("NULL".into()),
        Type::Number => {
            let value = value.trim();
            let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
            let mut parts = digits.split('.');
            let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            (valid(parts.next()?) && parts.next().is_none_or(valid) && parts.next().is_none())
                .then(|| format!("({value})"))
        }
    }
}

impl Workspace {
    pub fn prepare_batch(&mut self, batch: Batch, w: &mut Window, cx: &mut Context<Self>) {
        if !self.batch_current(&batch, cx) {
            return;
        }
        let names = batch.draft.parameters();
        if names.is_empty() {
            let statements = batch.draft.bind(
                batch.schema.clone(),
                &HashMap::new(),
                matches!(batch.mode, Mode::Plan(_)),
            );
            self.dispatch(batch, statements, w, cx);
            return;
        }
        let fields = names
            .into_iter()
            .map(|name| {
                let value = input(tr::param_value(), "", w, cx);
                cx.subscribe_in(&value, w, |s, _, event: &InputEvent, w, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        s.accept_parameters(true, w, cx);
                    }
                })
                .detach();
                Field {
                    name,
                    value,
                    kind: Type::Text,
                }
            })
            .collect::<Vec<_>>();
        fields[0].value.update(cx, |v, cx| v.focus(w, cx));
        self.parameters = Some(Dialog {
            batch,
            fields,
            error: None,
        });
        cx.notify();
    }
    pub fn dismiss_parameters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.parameters.take() {
            self.close_parameter_panel(dialog.fields, dialog.error, cx);
        }
        if let Some(c) = self.doc_mut().sql_mut() {
            c.editor.update(cx, |v, cx| v.focus(w, cx));
        }
        cx.notify();
    }
    fn accept_parameters(&mut self, substitute: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut dialog) = self.parameters.take() else {
            return;
        };
        let mut values = HashMap::new();
        if substitute {
            for field in &dialog.fields {
                let Some(sql) = literal(
                    dialog.batch.draft.dialect,
                    field.kind,
                    &field.value.read(cx).value(),
                ) else {
                    dialog.error = Some(tr::bad_value(&field.name));
                    field.value.update(cx, |v, cx| v.focus(w, cx));
                    self.parameters = Some(dialog);
                    cx.notify();
                    return;
                };
                values.insert(field.name.clone(), sql);
            }
        }
        self.close_parameter_panel(dialog.fields, dialog.error, cx);
        let batch = dialog.batch;
        let statements = batch.draft.bind(
            batch.schema.clone(),
            &values,
            matches!(batch.mode, Mode::Plan(_)),
        );
        self.dispatch(batch, statements, w, cx);
        cx.notify();
    }
    pub fn parameter_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.parameters.as_ref()?;
        Some(Self::parameter_panel(
            &dialog.fields,
            &dialog.error,
            self.source.label(),
            self.palette(),
            cx,
        ))
    }

    fn close_parameter_panel(&mut self, fields: Vec<Field>, error: Option<String>, cx: &App) {
        let p = self.palette();
        let label = self.source.label();
        self.dialogs.close(cx, move |cx| {
            Self::parameter_panel(&fields, &error, label.clone(), p, cx)
        });
    }

    fn parameter_panel(
        fields: &[Field],
        error: &Option<String>,
        label: String,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let mut list = col()
            .min_h_0()
            .id("parameter-fields")
            .overflow_y_scroll()
            .gap_3()
            .px_4();
        for (i, f) in fields.iter().enumerate() {
            let mut line = row().gap_1().child(
                div()
                    .w(px(120.))
                    .truncate()
                    .font_family(dbhero_ui::code_font())
                    .child(format!(":{}", f.name)),
            );
            line = line.child(
                div()
                    .w(px(215.))
                    .flex_shrink()
                    .min_w(px(105.))
                    .child(Input::new(&f.value).w_full().disabled(f.kind == Type::Null)),
            );
            for (j, (kind, title)) in [
                (Type::Text, tr::text_value()),
                (Type::Number, tr::number_value()),
                (Type::Null, "NULL"),
            ]
            .into_iter()
            .enumerate()
            {
                line = line.child(
                    p.button(("param-kind", i * 3 + j), "", title)
                        .when(f.kind == kind, |d| d.bg(p.selected).text_color(p.blue))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(d) = s.parameters.as_mut() {
                                d.fields[i].kind = kind;
                                if kind != Type::Null {
                                    d.fields[i].value.update(cx, |v, cx| v.focus(w, cx));
                                }
                                cx.notify();
                            }
                        })),
                );
            }
            list = list.child(line.flex_none());
        }
        let panel = dialog_frame(p)
            .w(px(565.))
            .max_w_full()
            .max_h_full()
            .bg(panel_tint(p.panel, cx))
            .child(
                row()
                    .p_4()
                    .child(bold(tr::query_params()))
                    .child(div().flex_1())
                    .child(div().text_color(p.muted).child(label)),
            )
            .child(list)
            .when_some(error.clone(), |d, e| {
                d.child(div().text_color(p.bad).px_4().child(e))
            })
            .child(
                row()
                    .justify_end()
                    .p_4()
                    .child(
                        p.button("run-raw", "", tr::run_as_written())
                            .debug_selector(|| "run-without-substitution".to_owned())
                            .on_click(cx.listener(|s, _, w, cx| s.accept_parameters(false, w, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        p.button("dismiss-params", "", tr::cancel())
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss_parameters(w, cx))),
                    )
                    .child(
                        p.primary_button("submit-params", tr::run())
                            .on_click(cx.listener(|s, _, w, cx| s.accept_parameters(true, w, cx))),
                    ),
            );
        motion::dialog(panel).p_4()
    }
}

#[cfg(test)]
mod tests {
    use super::{Type, literal};
    use crate::Source;
    use dbhero_editor::Dialect::*;
    #[test]
    fn parameters_cannot_be_commands() {
        for value in [
            "1);DROP TABLE t;--",
            "NAN",
            "2+2",
            "'",
            "3e5",
            "--4",
            "1.2.3",
            "1,4",
            "",
        ] {
            assert!(literal(Ms, Type::Number, value).is_none());
        }
        assert_eq!(literal(Pg, Type::Number, "-1.25").unwrap(), "(-1.25)");
        let bad = "'\\'; -- :evil";
        assert_eq!(
            Source::demo()
                .query(&format!(
                    "SELECT {}",
                    literal(Sqlite, Type::Text, bad).unwrap()
                ))
                .unwrap()
                .rows[0][0],
            bad
        );
        assert!(
            literal(Maria, Type::Text, bad)
                .unwrap()
                .starts_with("CONVERT(X'")
        );
        assert_eq!(literal(Ms, Type::Text, "it's").unwrap(), "N'it''s'");
    }
}
