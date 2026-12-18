use super::*;
use admin::{Closed, Request};
use gpui_component::{WindowExt, notification::Notification};

impl Shell {
    pub(super) fn has_dialog(&self) -> bool {
        self.manager.is_some()
            || self.settings.is_some()
            || self.designer.is_some()
            || self.administration.is_some()
    }

    pub(super) fn administer(
        &mut self,
        index: usize,
        request: Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_dialog() {
            return;
        }
        let workspace = self.sessions[index].view.clone();
        let v = workspace.read(cx);
        if let Request::Table(id, _) = &request {
            let Some(i) = v
                .tables
                .iter()
                .position(|t| t.name == id.name && t.schema == id.schema && !t.view)
            else {
                return;
            };
            if v.docs.iter().any(|d| {
                d.table_index() == Some(i)
                    && (d.busy() || d.output.pending_edits() || d.output.waiting_for_table())
            }) {
                w.push_notification(Notification::warning(tr::admin_pending()), cx);
                return;
            }
        }
        let source = v.source.clone();
        self.select(index, w, cx);
        let dialog =
            cx.new(|cx| admin::Dialog::new(source, request, self.preferences.light, w, cx));
        cx.subscribe_in(&dialog, w, move |s, sender, event: &Closed, w, cx| {
            if s.administration.as_ref() != Some(sender) {
                return;
            }
            let dialog = s.administration.take().unwrap();
            dialog.update(cx, |v, _| v.retire());
            s.dialogs.close(cx, move |_| motion::dialog(dialog.clone()));
            w.blur();
            let Some(index) = s
                .sessions
                .iter()
                .position(|session| session.view == workspace)
            else {
                return;
            };
            let session = &mut s.sessions[index];
            let message = match event {
                Closed::Modified { before, after } => {
                    session.branches.expand_schema(&after.schema);
                    workspace.update(cx, |v, cx| v.table_modified(before, after, w, cx));
                    Some(tr::admin_success(format!(
                        "{}.{}",
                        after.schema, after.name
                    )))
                }
                Closed::Schema(name) => {
                    session.branches.expand_schema(name);
                    Some(tr::schema_created(name))
                }
                Closed::Access => Some(tr::access_updated().to_owned()),
                Closed::Unconfirmed | Closed::Cancelled => None,
            };
            if !matches!(event, Closed::Cancelled) {
                workspace.update(cx, |v, cx| v.refresh_catalog(cx));
            }
            if let Some(message) = message {
                w.push_notification(Notification::success(message), cx);
            }
            s.select(index, w, cx);
            cx.notify();
        })
        .detach();
        self.administration = Some(dialog);
        cx.notify();
    }
}
