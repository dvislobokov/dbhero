use super::*;

impl AccessEditor {
    fn principal_row(&self, i: usize, p: Palette, cx: &Context<Dialog>) -> AnyElement {
        let role = &self.data.roles[i];
        let selected = self.selected == Some(i) && self.page != Page::NewRole;
        let name = role.id.to_string();
        row()
            .id(("access-principal", i))
            .w_full()
            .px_2()
            .h(px(32.))
            .gap_2()
            .rounded(px(4.))
            .when(!self.dirty(), |r| {
                r.hover(move |r| r.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.edit_access(false, w, cx, |a| {
                            if !a.dirty() {
                                a.selected = Some(i);
                                a.revoke = false;
                                if a.page == Page::NewRole {
                                    a.page = Page::Members;
                                }
                            }
                        })
                    }))
            })
            .when(selected, |r| r.bg(p.selected).text_color(p.blue))
            .child(
                glyph(if role.login { "user" } else { "shield" }).text_color(if selected {
                    p.blue
                } else {
                    p.muted
                }),
            )
            .child(div().min_w_0().flex_1().truncate().child(name.clone()))
            .when(role.id == self.data.current, |r| {
                r.child(div().text_xs().text_color(p.muted).child(tr::you()))
            })
            .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
            .into_any_element()
    }

    fn sidebar(&self, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let list = uniform_list(
            "access-principals",
            self.visible.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                let Some(Editor::Access(a)) = &v.editor else {
                    return Vec::new();
                };
                range
                    .filter_map(|row| a.visible.get(row).map(|&i| a.principal_row(i, p, cx)))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(v.list.clone())
        .size_full();
        let mut side = col()
            .w(relative(0.33))
            .min_w(px(246.))
            .max_w(px(370.))
            .h_full()
            .bg(panel_tint(p.panel, cx))
            .border_r_1()
            .border_color(p.line)
            .p_2()
            .gap_2();
        if self.page != Page::Permissions {
            let enabled = self.data.can_create_role && !self.dirty();
            side = side.child(
                row().h(px(32.)).flex_none().child(
                    p.button("new-role", "plus", tr::new_role())
                        .when(!enabled, |r| r.opacity(0.5).cursor_default())
                        .when(self.page == Page::NewRole, |r| r.bg(p.selected))
                        .when(enabled, |r| {
                            r.text_color(p.blue).on_click(cx.listener(|v, _, w, cx| {
                                v.edit_access(true, w, cx, |a| {
                                    if !a.dirty() {
                                        a.page = Page::NewRole;
                                        a.reset();
                                    }
                                })
                            }))
                        }),
                ),
            );
        }
        let count = self.visible.len();
        side.child(
            Input::new(&v.search)
                .small()
                .prefix(glyph("search"))
                .cleanable(true),
        )
        .child(
            row()
                .flex_none()
                .px_2()
                .text_xs()
                .text_color(p.muted)
                .child(tr::principals())
                .child(count.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(list)
                .vertical_scrollbar(&v.list),
        )
        .when(self.dirty(), |d| {
            d.child(
                div()
                    .px_2()
                    .pb_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(tr::finish_access_edit()),
            )
        })
    }

    fn privilege_choices(&self, target: &Target, p: Palette, cx: &Context<Dialog>) -> Div {
        let mut group = div().flex().flex_wrap().gap_2().flex_none();
        let initial = self.page == Page::Schema;
        let selected = self.selected_role();
        for &privilege in access::privileges(self.data.dialect, target) {
            let has = selected.is_some_and(|role| {
                self.data
                    .grants
                    .iter()
                    .any(|g| g.privilege == privilege && g.grantee == role.id)
            });
            let enabled = initial
                || (has == self.revoke
                    && self.data.grantable.contains(&privilege)
                    && selected.is_some());
            group = group.child(
                div().w(px(144.)).child(
                    Checkbox::new(("privilege", privilege as usize))
                        .checked(self.privileges.contains(&privilege))
                        .disabled(!enabled)
                        .label(privilege.sql())
                        .on_click(cx.listener(move |v, on: &bool, w, cx| {
                            if !enabled || !v.editing() {
                                return;
                            }
                            if let Some(Editor::Access(a)) = &mut v.editor {
                                if *on {
                                    a.privileges.insert(privilege);
                                } else {
                                    a.privileges.remove(&privilege);
                                }
                                v.update_preview(w, cx);
                            }
                        })),
                ),
            );
        }
        col()
            .flex_none()
            .gap_2()
            .child(group)
            .when(!initial, |d| d.child(note(p, tr::grantable_only())))
    }

    fn schema(&self, v: &Dialog, cx: &Context<Dialog>) -> Stateful<Div> {
        let p = v.p;
        let f = &v.fields;
        let mut form = properties(&v.scroll)
            .child(heading(
                p,
                if self.data.dialect.mysql() {
                    tr::new_database()
                } else {
                    tr::new_schema()
                },
            ))
            .child(line(ddl::name()).child(f.input(Field::Name)));
        if !self.data.can_create_schema {
            form = form.child(note(p, tr::create_denied()))
        }
        if self.data.dialect.mysql() {
            form = form.child(note(p, tr::database_scope()));
        } else {
            form = form
                .child(line(ddl::owner()).child(f.select(Field::Owner, ddl::current_user())))
                .child(heading(p, tr::initial_grants()))
                .child(line(tr::grantee()).child(f.select(Field::Grantee, ddl::none())));
            if self.grantee.is_some() {
                form = form.child(self.privilege_choices(&Target::Schema(self.name.clone()), p, cx))
            }
        }
        form
    }

    fn memberships(&self, role: &Role, v: &Dialog) -> Div {
        let p = v.p;
        let mut form = col().gap_2().flex_none().child(heading(p, tr::member_of()));
        let mut parents = vec![];
        let mut members = vec![];
        for edge in &self.data.memberships {
            if edge.member == role.id {
                parents.push(edge.role.to_string())
            }
            if edge.role == role.id {
                members.push(edge.member.to_string())
            }
        }
        let names = |items: Vec<String>| {
            if items.is_empty() {
                ddl::none().to_owned()
            } else {
                items.join(", ")
            }
        };
        form = form.child(note(p, names(parents)));
        if role.can_assign {
            form = form
                .child(heading(p, tr::role_members()))
                .child(note(p, names(members)))
        }
        if v.fields.has(Field::Parent) {
            let action = if self.revoke {
                tr::remove_membership()
            } else {
                tr::grant_membership()
            };
            form = form
                .child(heading(p, action))
                .child(line(ddl::role()).child(v.fields.select(Field::Parent, ddl::choose())))
                .child(note(p, tr::membership_hint()));
        } else {
            form = form.child(note(p, tr::membership_readonly()));
        }
        form
    }

    fn permissions(&self, role: &Role, p: Palette, cx: &Context<Dialog>) -> Div {
        let Some(target) = self.data.target.as_ref() else {
            return col();
        };
        let granted = self
            .data
            .grants
            .iter()
            .filter(|g| g.grantee == role.id)
            .map(|g| {
                if g.grantable {
                    format!("{} WITH GRANT OPTION", g.privilege.sql())
                } else {
                    g.privilege.sql().into()
                }
            })
            .collect::<Vec<_>>();
        let form = col()
            .flex_none()
            .gap_2()
            .child(heading(p, tr::direct_grants()))
            .child(note(
                p,
                if granted.is_empty() {
                    ddl::none().to_owned()
                } else {
                    granted.join(", ")
                },
            ));
        if self.data.grantable.is_empty() {
            return form.child(note(p, tr::grant_readonly()));
        }
        let mut mode = row().flex_none().mt_2();
        for (revoke, label) in [(false, tr::grant_access()), (true, tr::revoke_access())] {
            mode = mode.child(
                p.button(("access-operation", usize::from(revoke)), "", label)
                    .when(revoke == self.revoke, |b| {
                        b.bg(p.selected).text_color(p.blue)
                    })
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if !v.editing() {
                            return;
                        }
                        if let Some(Editor::Access(a)) = &mut v.editor
                            && a.revoke != revoke
                        {
                            a.revoke = revoke;
                            a.privileges.clear();
                            v.update_preview(w, cx);
                        }
                    })),
            );
        }
        form.child(mode)
            .child(self.privilege_choices(target, p, cx))
    }

    fn details(&self, v: &Dialog, cx: &Context<Dialog>) -> Stateful<Div> {
        if self.page == Page::Schema {
            return self.schema(v, cx);
        }
        let p = v.p;
        let mut form = properties(&v.scroll);
        if self.page == Page::NewRole {
            return form
                .child(heading(p, tr::new_role()))
                .child(line(ddl::name()).child(v.fields.input(Field::Name)))
                .child(note(p, tr::role_without_login()));
        }
        if let Some(role) = self.selected_role() {
            form = form
                .child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(glyph(if role.login { "user" } else { "shield" }).text_color(p.blue))
                        .child(
                            bold(role.id.to_string())
                                .min_w_0()
                                .truncate()
                                .text_size(px(16.)),
                        )
                        .child(div().text_color(p.muted).child(if role.login {
                            tr::login_role()
                        } else {
                            ddl::role()
                        })),
                )
                .child(if self.page == Page::Members {
                    self.memberships(role, v)
                } else {
                    self.permissions(role, p, cx)
                });
        } else {
            form = form.child(note(p, tr::no_principals()))
        }
        form
    }

    pub(in crate::admin) fn render(&self, v: &Dialog, cx: &Context<Dialog>) -> Div {
        let p = v.p;
        let data = &self.data;
        let caption = format!("{} · {}", data.database, data.current);
        let right = col()
            .flex_1()
            .bg(panel_tint(p.bg, cx))
            .child(
                row()
                    .flex_none()
                    .px_4()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(glyph("shield").text_color(p.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(caption),
                    )
                    .when(self.dirty(), |r| {
                        r.child(
                            p.button("discard-selection", "undo", tr::clear_change())
                                .on_click(cx.listener(|v, _, w, cx| {
                                    v.edit_access(false, w, cx, Self::reset)
                                })),
                        )
                    }),
            )
            .when_some(data.warning.clone(), |d, text| {
                d.child(
                    div()
                        .flex_none()
                        .px_4()
                        .pt_2()
                        .text_color(p.muted)
                        .text_xs()
                        .child(text),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(self.details(v, cx))
                    .vertical_scrollbar(&v.scroll),
            );
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(self.page != Page::Schema, |d| d.child(self.sidebar(v, cx)))
            .child(right)
    }
}
