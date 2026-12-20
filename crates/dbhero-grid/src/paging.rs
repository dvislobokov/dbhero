use super::*;
use gpui_component::{Disableable, tooltip::Tooltip};

fn resize_offset(offset: usize, size: usize) -> usize {
    offset / size * size
}

pub trait PagingHost: GridHost {
    fn page_controls(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let doc = self.doc();
        let out = doc.output();
        let grid = &out.grid;
        let read = &grid.request;
        let offset = read.offset;
        let limit = read.limit;
        let page = offset / limit + 1;
        let len = out.sets[out.active_set].grid.rows.len();
        let (first, last) = if len == 0 {
            (0, 0)
        } else {
            (offset + 1, offset + len)
        };
        let busy = doc.busy() || out.pending_edits() || read.expected.is_none();
        let jump = |id: &'static str, icon, hint: &'static str, to: usize, enabled: bool| {
            p.button(id, icon, "")
                .px_1()
                .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                .when(busy || !enabled, |d| d.opacity(0.35))
                .when(enabled && !busy, |d| {
                    d.on_click(cx.listener(move |v, _, w, cx| v.page_to(to, limit, w, cx)))
                })
        };
        let view = cx.weak_entity();
        let original = grid.clone();
        let mut sizes = db::PAGE_SIZES.to_vec();
        sizes.extend([limit, Self::prefs(cx).page_size]);
        sizes.sort_unstable();
        sizes.dedup();
        let mut controls = row().gap_1().flex_none();
        if read.browse.as_ref().is_some_and(|b| !b.stable) && (offset > 0 || grid.truncated) {
            controls = controls.child(
                div()
                    .id("no-primary")
                    .child(glyph("shield").text_color(p.bad))
                    .tooltip(|w, cx| Tooltip::new(tr::unstable_page()).build(w, cx)),
            );
        }
        controls
            .child(jump("page-first", "first", tr::page_first(), 0, offset > 0))
            .child(jump(
                "page-prev",
                "left",
                tr::page_prev(),
                offset.saturating_sub(limit),
                offset > 0,
            ))
            .child(
                div()
                    .text_color(p.text)
                    .child(tr::page_range(page, first, last)),
            )
            .child(jump(
                "page-next",
                "right",
                tr::page_next(),
                offset + len,
                grid.truncated,
            ))
            .child(
                Button::new("page-size")
                    .ghost()
                    .xsmall()
                    .disabled(busy)
                    .tooltip(tr::page_size())
                    .label(tr::page_rows(limit))
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(Corner::BottomRight, move |mut menu, _, _| {
                        for &size in &sizes {
                            let view = view.clone();
                            let grid = original.clone();
                            menu = menu.item(
                                PopupMenuItem::new(tr::page_rows(size))
                                    .checked(limit == size)
                                    .on_click(move |_, w, cx| {
                                        let _ = view.update(cx, |v, cx| {
                                            if size != limit
                                                && Arc::ptr_eq(&v.doc().output().grid, &grid)
                                            {
                                                v.page_to(resize_offset(offset, size), size, w, cx);
                                            }
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
    }
}
impl<V: GridHost> PagingHost for V {}

#[cfg(test)]
mod tests {
    use super::resize_offset;
    use dbhero_engine::{self as db, Source};
    #[test]
    fn console_pages_follow_original_statement_and_explicit_limit() -> anyhow::Result<()> {
        let source = Source::demo();
        let sql = "SELECT id, total FROM orders ORDER BY id LIMIT 71;";
        let first = source.page(
            db::Read {
                sql: sql.into(),
                limit: 50,
                ..Default::default()
            },
            &db::Cancel::default(),
        )?;
        assert!(first.request.browse.is_none());
        assert_eq!(first.rows.len(), 50);
        assert!(first.truncated);
        assert_eq!(first.rows[49][0], "50");
        let mut read = first.request.clone();
        read.offset = 50;
        let second = source.page(read, &db::Cancel::default())?;
        assert_eq!(second.rows.len(), 21);
        assert_eq!(second.rows[0][0], "51");
        assert_eq!(second.rows[20][0], "71");
        assert!(!second.truncated);
        let mut read = second.request;
        assert_eq!(read.sql, sql);
        read.limit = 100;
        read.offset = resize_offset(read.offset, read.limit);
        let all = source.page(read, &db::Cancel::default())?;
        assert_eq!(all.rows.len(), 71);
        assert!(!all.truncated);
        assert_eq!(resize_offset(250, 100), 200);
        Ok(())
    }
}
