use super::*;
use gpui_component::{
    IndexPath,
    select::{Select, SelectEvent, SelectState},
};

pub(super) type Scope = Entity<SelectState<Vec<String>>>;

pub trait ExportMenuHost: GridHost {
    fn open_export(&mut self, open: bool, w: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc();
        if !open || doc.output().editing() || doc.busy() || self.export().task.is_some() {
            self.doc_mut().output_mut().export_scope = None;
            cx.notify();
            return;
        }
        let count = doc.output().indices(cx).len();
        let all = if doc.table_index().is_some() {
            tr::whole_table()
        } else {
            tr::whole_query()
        };
        let items = vec![tr::visible(count), all.to_owned()];
        let scope = cx.new(|cx| {
            SelectState::new(
                items,
                Some(IndexPath::new(doc.output().all as usize)),
                w,
                cx,
            )
        });
        cx.subscribe(&scope, |s, scope, event: &SelectEvent<Vec<String>>, cx| {
            let active = s.active();
            if let Some(doc) = s.docs_mut().get_mut(active)
                && doc.output().export_scope.as_ref() == Some(&scope)
                && let SelectEvent::Confirm(Some(_)) = event
            {
                doc.output_mut().all = scope
                    .read(cx)
                    .selected_index(cx)
                    .is_some_and(|path| path.row == 1);
                cx.notify();
            }
        })
        .detach();
        scope.update(cx, |scope, cx| scope.focus(w, cx));
        self.doc_mut().output_mut().export_scope = Some(scope);
        cx.notify();
    }

    fn export_button(&self, cx: &Context<Self>) -> impl IntoElement + use<Self> {
        let p = self.palette();
        let doc = self.doc();
        let out = doc.output();
        let disabled = doc.busy() || self.export().task.is_some() || out.editing();
        let bounds = out.export_bounds.clone();
        let open = out.export_scope.is_some();
        p.button("export", "export", tr::export())
            .relative()
            .child(glyph("down"))
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .when(open, |d| d.bg(p.selected).text_color(p.blue))
            .when(disabled, |d| d.opacity(0.45))
            .when(!disabled, |d| {
                d.on_click(cx.listener(move |s, _, w, cx| s.open_export(!open, w, cx)))
            })
    }

    // Render in the workspace overlay. GPUI cannot defer a second overlay
    // (the native Select list) inside a deferred Popover.
    fn export_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = self.palette();
        let doc = self.doc();
        let id = doc.id();
        let out = doc.output();
        let scope = out.export_scope.as_ref()?;
        let bounds = out.export_bounds.get();
        let hint = if out.all {
            if doc.table_index().is_some() {
                tr::export_table_hint()
            } else if out.grid.request.snapshot.is_some() {
                tr::export_snapshot()
            } else {
                tr::export_all()
            }
        } else if out.grid.truncated || out.grid.request.offset > 0 {
            tr::export_preview()
        } else {
            tr::export_visible()
        };
        let mut menu = col()
            .id("export-options")
            .occlude()
            .bg(popup_tint(p.panel, cx))
            .rounded_lg()
            .border_1()
            .border_color(p.line)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                if !bounds.contains(&e.position) {
                    s.open_export(false, w, cx);
                }
            }))
            .w(px(288.))
            .p_1()
            .gap_1()
            .child(
                col()
                    .p_2()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(tr::export_scope()),
                    )
                    .child(Select::new(scope).small().w_full()),
            )
            .child(div().h(px(1.)).bg(p.line));
        for (format, label, icon) in [
            (Format::Csv, "CSV", "grid"),
            (Format::Json, "JSON", "code"),
            (Format::Xlsx, "Excel", "sheet"),
        ] {
            menu = menu.child(
                p.button(format.extension(), icon, label)
                    .w_full()
                    .h(px(34.))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(format!(".{}", format.extension())),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.doc().id() == id && !s.doc().busy() && !s.doc().output().editing() {
                            let data = s.doc().table_index().is_some();
                            s.doc_mut().output_mut().export_scope = None;
                            w.focus(&s.doc().output().grid_focus);
                            s.start_export(data, format, cx);
                        }
                    })),
            );
        }
        Some(
            anchored()
                .anchor(Corner::TopRight)
                .position(bounds.bottom_right() + point(px(0.), px(3.)))
                .snap_to_window_with_margin(px(6.))
                .child(gpui_component::animation::appear(
                    menu.child(
                        col()
                            .p_2()
                            .gap_1()
                            .text_xs()
                            .text_color(p.muted)
                            .border_t_1()
                            .border_color(p.line)
                            .child(hint)
                            .when(
                                out.all && out.layout.order.len() != out.grid.columns.len(),
                                |d| d.child(tr::column_export_hint()),
                            ),
                    ),
                    cx,
                ))
                .into_any_element(),
        )
    }
}
impl<V: GridHost> ExportMenuHost for V {}
