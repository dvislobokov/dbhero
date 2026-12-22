use super::*;

#[derive(Clone, Copy)]
pub(super) struct Drag {
    start: Pt,
    original: Pt,
    node: Option<usize>,
    moved: bool,
}
fn pos(p: Point<Pixels>) -> Pt {
    (p.x.into(), p.y.into())
}

/// Relationship creation: off, waiting for the child column, or that column
/// has been chosen and the referenced column is expected next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Linking {
    #[default]
    Off,
    Pick,
    Source(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flag {
    Primary,
    NotNull,
    Identity,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Fit,
    Zoom(f32),
    Arrange,
    Keys,
    More(usize),
    Match(bool),
    Open(usize),
    Related(usize),
    Export,
    Refresh,
    SelectEdge(usize),
    JoinConsole(usize),
    Copy(StringTarget),
    AddTable,
    DismissInspector,
    ToggleLink,
    ToggleSql,
    CopySql,
    ApplyModel,
    DeleteTable(u64),
    AddColumn(u64),
    AddId(u64),
    RemoveColumn(u64, usize),
    SetFlag(u64, usize, Flag, bool),
    DeleteLink(usize),
    CycleOnDelete(usize),
}

#[derive(Clone, Copy)]
pub(super) enum StringTarget {
    Table(usize),
    Edge(usize),
}

impl Workspace {
    fn draft_schema(&self) -> String {
        let ns = &self.catalog.namespace;
        ns.current
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| (!ns.configured.is_empty()).then(|| ns.configured.clone()))
            .or_else(|| (!ns.database.is_empty()).then(|| ns.database.clone()))
            .unwrap_or_default()
    }

    /// Rebuild the merged scene and the DDL preview from the draft model.
    pub(super) fn rebuild_model(&mut self, doc_id: usize, cx: &mut Context<Self>) {
        let dialect = self.source.dialect();
        let existing = existing_tables(&self.tables);
        let Some(doc) = self.docs.iter_mut().find(|d| d.id == doc_id) else {
            return;
        };
        let Some(d) = doc.diagram_mut() else {
            return;
        };
        let Some(scene) = &d.scene else {
            return;
        };
        let catalog = scene.borrow().catalog.clone();
        let (sql, error) = model_sql(dialect, &existing, &d.state, &catalog);
        let next = Scene::new(catalog, &d.state);
        d.set_scene(next, cx);
        d.sql = sql;
        d.sql_error = error;
    }

    pub(super) fn diagram_action(
        &mut self,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use self::Action::*;
        let doc_id = self.doc().id;
        let source = self.source.clone();
        let dialect = source.dialect();
        let fallback_schema = self.draft_schema();
        let existing = existing_tables(&self.tables);
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        d.notice = None;
        match action {
            Fit => d.fit(),
            Zoom(scale) => {
                let mut cam = d.camera.get();
                cam.scale_at(scale, None);
                d.camera.set(cam);
            }
            Match(prev) => d.step(prev),
            Open(i) | Related(i) => {
                let Some(scene) = &d.scene else { return };
                let is_draft = scene.borrow().is_draft(i);
                if is_draft {
                    return;
                }
                let Some(node) = scene.borrow().graph.nodes.get(i).map(|t| t.id.clone()) else {
                    return;
                };
                if matches!(action, Related(_)) {
                    self.open_diagram(Scope::Table(node), w, cx);
                } else if let Some(idx) = self
                    .tables
                    .iter()
                    .position(|t| t.schema == node.schema && t.name == node.name)
                {
                    self.open_table(idx, Some(Page::Data), w, cx);
                } else {
                    self.doc_mut().diagram_mut().unwrap().notice =
                        Some(tr::er_missing().to_owned());
                }
            }
            Arrange | Keys | More(_) => {
                let Some(scene) = &d.scene else { return };
                let catalog = scene.borrow().catalog.clone();
                match action {
                    Keys => {
                        d.state.keys_only = !d.state.keys_only;
                        d.state.expanded.clear();
                    }
                    More(i) => {
                        let graph = scene.borrow().graph.clone();
                        let Some(node) = graph.nodes.get(i) else {
                            return;
                        };
                        if d.state.expanded.contains(&node.id) {
                            d.state.expanded.retain(|id| *id != node.id)
                        } else {
                            d.state.expanded.push(node.id.clone())
                        }
                    }
                    Arrange => {
                        d.state.positions.clear();
                        for table in &mut d.state.draft.tables {
                            table.pos = None;
                        }
                    }
                    _ => unreachable!(),
                }
                let next = Scene::new(catalog, &d.state);
                if let More(i) = action {
                    let mut cam = d.camera.get();
                    let old = scene.borrow().nodes[i];
                    cam.auto_fit = false;
                    cam.center.0 += next.nodes[i].x - old.x;
                    cam.center.1 += next.nodes[i].y - old.y;
                    d.camera.set(cam);
                } else if matches!(action, Arrange) {
                    d.fit()
                }
                let focus_search = matches!(action,More(i) if d.selected.and_then(Hit::table)==Some(i)
                    && d.selected.as_ref()==d.matches.get(d.match_index));
                d.set_scene(next, cx);
                if focus_search {
                    d.focus_match();
                }
                self.save_tabs_later(cx);
            }
            Refresh => self.refresh_diagram(cx),
            Export => self.export_diagram(w, cx),
            SelectEdge(idx) => {
                if let Some(scene) = &d.scene
                    && idx < scene.borrow().graph.edges.len()
                {
                    let mut cam = d.camera.get();
                    cam.reveal_link(&scene.borrow(), idx);
                    d.camera.set(cam);
                    d.selected = Some(Hit::Edge(idx));
                    d.hover = None;
                }
            }
            JoinConsole(i) => {
                let Some(scene) = &d.scene else { return };
                if scene.borrow().link_index(i).is_some() {
                    return;
                }
                let graph = scene.borrow().graph.clone();
                let Some(edge) = graph.edges.get(i) else {
                    return;
                };
                let sql = model::join_sql(dialect, &graph, edge, true);
                self.add_console(sql, Some(graph.nodes[edge.from].id.schema.clone()), w, cx);
            }
            Copy(target) => {
                let Some(scene) = &d.scene else { return };
                let graph = scene.borrow().graph.clone();
                let text = match target {
                    StringTarget::Table(i) => {
                        let Some(node) = graph.nodes.get(i) else {
                            return;
                        };
                        self.source.table_name(&node.id.schema, &node.id.name)
                    }
                    StringTarget::Edge(i) => {
                        let Some(edge) = graph.edges.get(i) else {
                            return;
                        };
                        model::join_sql(dialect, &graph, edge, false)
                    }
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            AddTable => {
                if d.creating || d.scene.is_none() {
                    return;
                }
                let schema = match &d.state.scope {
                    Scope::Schema(s) => s.clone(),
                    Scope::Table(t) => t.schema.clone(),
                    Scope::Database => fallback_schema.clone(),
                };
                let mut n = 1;
                let name = loop {
                    let candidate = format!("table_{n}");
                    let clash = d.state.draft.tables.iter().any(|t| {
                        t.schema.eq_ignore_ascii_case(&schema)
                            && t.name.eq_ignore_ascii_case(&candidate)
                    }) || existing.iter().any(|(s, t)| {
                        s.eq_ignore_ascii_case(&schema) && t.eq_ignore_ascii_case(&candidate)
                    });
                    if !clash {
                        break candidate;
                    }
                    n += 1;
                };
                let cam = d.camera.get();
                let at = if cam.size.0 > 0. && cam.size.1 > 0. {
                    (cam.center.0 - 120., cam.center.1 - 60.)
                } else {
                    (40., 40.)
                };
                let id = d.state.draft.next_id();
                let columns = vec![draft::DraftColumn {
                    name: "id".into(),
                    ty: draft::Draft::integer_type(dialect).into(),
                    primary: true,
                    not_null: true,
                    identity: true,
                    default: String::new(),
                }];
                d.state.draft.tables.push(draft::DraftTable {
                    id,
                    schema,
                    name,
                    columns,
                    pos: (!cam.auto_fit).then_some(at),
                });
                d.form = None;
                d.inspector_scroll.set_offset(point(px(0.), px(0.)));
                d.selected = None;
                d.hover = None;
                self.rebuild_model(doc_id, cx);
                if let Some(d) = self.doc_mut().diagram_mut() {
                    d.select_draft(id);
                }
                self.save_tabs_later(cx);
            }
            DismissInspector => {
                d.selected = None;
                d.form = None;
                d.linking = Linking::Off;
                w.focus(&d.focus);
            }
            ToggleLink => {
                if d.creating {
                    return;
                }
                d.linking = match d.linking {
                    Linking::Off if d.scene.is_some() => Linking::Pick,
                    _ => Linking::Off,
                };
                w.focus(&d.focus);
            }
            ToggleSql => d.show_sql = !d.show_sql,
            CopySql => {
                if !d.sql.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(d.sql.clone()));
                }
            }
            ApplyModel => {
                if d.creating || d.sql.is_empty() || d.sql_error.is_some() {
                    return;
                }
                let Some(scene) = &d.scene else { return };
                let catalog = scene.borrow().catalog.clone();
                let Ok(built) = draft::build(&d.state.draft, dialect, &catalog, &existing) else {
                    return;
                };
                let source = source.clone();
                let task = cx.background_executor().spawn(async move {
                    let mut created = Vec::new();
                    for (id, design) in &built.designs {
                        if let Err(e) = design.apply(&source) {
                            return (Err(format!("{e:#}")), created);
                        }
                        created.push(*id);
                    }
                    (Ok(()), created)
                });
                d.creating = true;
                d.linking = Linking::Off;
                cx.spawn(async move |this, cx| {
                    let (result, created) = task.await;
                    let _ = this.update(cx, |view, cx| {
                        let Some(d) = view
                            .docs
                            .iter_mut()
                            .find(|doc| doc.id == doc_id)
                            .and_then(Document::diagram_mut)
                        else {
                            return;
                        };
                        for id in &created {
                            d.state.draft.remove_table(*id);
                        }
                        d.creating = false;
                        d.selected = None;
                        d.form = None;
                        let (message, ok) = match result {
                            Ok(()) => (tr::er_model_created(created.len()), true),
                            Err(message) => (message, false),
                        };
                        view.rebuild_model(doc_id, cx);
                        if let Some(d) = view
                            .docs
                            .iter_mut()
                            .find(|doc| doc.id == doc_id)
                            .and_then(Document::diagram_mut)
                        {
                            d.notice = Some(message);
                        }
                        if ok || !created.is_empty() {
                            view.refresh_catalog(cx);
                        }
                        view.save_tabs_later(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            DeleteTable(id) => {
                if d.creating {
                    return;
                }
                d.state.draft.remove_table(id);
                d.form = None;
                d.selected = None;
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            AddColumn(table) => {
                if d.creating {
                    return;
                }
                let Some(t) = d.state.draft.table_mut(table) else {
                    return;
                };
                let ty = t
                    .columns
                    .last()
                    .map(|c| c.ty.clone())
                    .unwrap_or_else(|| draft::Draft::integer_type(dialect).to_owned());
                let mut n = t.columns.len() + 1;
                let name = loop {
                    let candidate = format!("column_{n}");
                    if !t
                        .columns
                        .iter()
                        .any(|c| c.name.eq_ignore_ascii_case(&candidate))
                    {
                        break candidate;
                    }
                    n += 1;
                };
                t.columns.push(draft::DraftColumn {
                    name,
                    ty,
                    ..Default::default()
                });
                d.form = None;
                d.inspector_scroll.scroll_to_bottom();
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            AddId(table) => {
                if d.creating {
                    return;
                }
                let Some(t) = d.state.draft.table_mut(table) else {
                    return;
                };
                let ty = draft::Draft::integer_type(dialect).to_owned();
                let mut n = 1;
                let name = loop {
                    let candidate = if n == 1 {
                        "id".to_owned()
                    } else {
                        format!("id_{n}")
                    };
                    if !t
                        .columns
                        .iter()
                        .any(|c| c.name.eq_ignore_ascii_case(&candidate))
                    {
                        break candidate;
                    }
                    n += 1;
                };
                t.columns.push(draft::DraftColumn {
                    name,
                    ty,
                    primary: true,
                    not_null: true,
                    identity: true,
                    default: String::new(),
                });
                d.form = None;
                d.inspector_scroll.scroll_to_bottom();
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            RemoveColumn(table, col) => {
                if d.creating {
                    return;
                }
                let model = &mut d.state.draft;
                let Some(index) = model.tables.iter().position(|t| t.id == table) else {
                    return;
                };
                let Some(removed) = model.tables[index].columns.get(col).map(|c| c.name.clone())
                else {
                    return;
                };
                model.tables[index].columns.remove(col);
                d.linking = Linking::Off;
                model.links.retain(|l| {
                    !((l.from == draft::NodeRef::Draft(table) && l.from_column == removed)
                        || (l.to == draft::NodeRef::Draft(table) && l.to_column == removed))
                });
                d.form = None;
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            SetFlag(table, col, flag, on) => {
                if d.creating {
                    return;
                }
                let Some(t) = d.state.draft.table_mut(table) else {
                    return;
                };
                let Some(c) = t.columns.get_mut(col) else {
                    return;
                };
                match flag {
                    Flag::Primary => c.primary = on,
                    Flag::NotNull => c.not_null = on,
                    Flag::Identity => c.identity = on,
                }
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            DeleteLink(edge) => {
                if d.creating {
                    return;
                }
                let Some(id) = d
                    .scene
                    .as_ref()
                    .and_then(|s| s.borrow().link_index(edge))
                    .and_then(|li| d.state.draft.links.get(li))
                    .map(|l| l.id)
                else {
                    return;
                };
                d.state.draft.remove_link(id);
                d.selected = None;
                self.rebuild_model(doc_id, cx);
                self.save_tabs_later(cx);
            }
            CycleOnDelete(edge) => {
                if d.creating {
                    return;
                }
                let Some(li) = d.scene.as_ref().and_then(|s| s.borrow().link_index(edge)) else {
                    return;
                };
                let Some(link) = d.state.draft.links.get_mut(li) else {
                    return;
                };
                link.on_delete = draft::Draft::next_on_delete(dialect, &link.on_delete).to_owned();
                self.rebuild_model(doc_id, cx);
                if let Some(d) = self.doc_mut().diagram_mut() {
                    d.selected = Some(Hit::Edge(edge));
                }
                self.save_tabs_later(cx);
            }
        }
        cx.notify();
    }
    pub(super) fn diagram_down(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc_id = self.doc().id;
        let edge = 'link: {
            let Some(d) = self.doc_mut().diagram_mut() else {
                return;
            };
            let Some(scene) = &d.scene else { return };
            w.focus(&d.focus);
            d.notice = None;
            let cam = d.camera.get();
            let pointer = pos(e.position);
            let hit = scene.borrow().hit(cam.world(pointer), cam.zoom);
            if d.linking != Linking::Off {
                let Some(Hit::Column(node, col)) = hit else {
                    cx.notify();
                    return;
                };
                match d.linking {
                    Linking::Off => unreachable!(),
                    Linking::Pick => {
                        if scene.borrow().is_draft(node) {
                            d.linking = Linking::Source(node, col);
                            d.selected = Some(Hit::Column(node, col));
                            d.hover = None;
                        } else {
                            d.notice = Some(tr::er_link_from_draft().to_owned());
                        }
                        cx.notify();
                        return;
                    }
                    Linking::Source(from_node, from_col) => {
                        let link = {
                            let s = scene.borrow();
                            if from_node == node && from_col == col {
                                Err(tr::er_link_self_col().to_owned())
                            } else if let Some(from_idx) = s.draft_index(from_node) {
                                let Some(from_table) =
                                    d.state.draft.tables.get(from_idx).map(|t| t.id)
                                else {
                                    return;
                                };
                                let from_column =
                                    s.graph.nodes[from_node].columns[from_col].name.clone();
                                let to_column = s.graph.nodes[node].columns[col].name.clone();
                                let to = if let Some(to_idx) = s.draft_index(node) {
                                    let Some(table) = d.state.draft.tables.get(to_idx) else {
                                        return;
                                    };
                                    draft::NodeRef::Draft(table.id)
                                } else {
                                    draft::NodeRef::Catalog(s.graph.nodes[node].id.clone())
                                };
                                let duplicate = d.state.draft.links.iter().any(|l| {
                                    l.from == draft::NodeRef::Draft(from_table)
                                        && l.from_column == from_column
                                        && l.to == to
                                        && l.to_column == to_column
                                });
                                if duplicate {
                                    Err(tr::er_link_duplicate().to_owned())
                                } else {
                                    Ok(draft::DraftLink {
                                        id: 0,
                                        from: draft::NodeRef::Draft(from_table),
                                        from_column,
                                        to,
                                        to_column,
                                        on_delete: String::new(),
                                    })
                                }
                            } else {
                                Err(tr::er_link_from_draft().to_owned())
                            }
                        };
                        match link {
                            Ok(mut link) => {
                                let catalog_edges = scene.borrow().catalog.edges.len();
                                link.id = d.state.draft.next_id();
                                d.state.draft.links.push(link);
                                d.linking = Linking::Off;
                                d.form = None;
                                break 'link catalog_edges + d.state.draft.links.len() - 1;
                            }
                            Err(message) => {
                                d.notice = Some(message);
                                cx.notify();
                                return;
                            }
                        }
                    }
                }
            } else {
                if let Some(Hit::More(i)) = hit {
                    return self.diagram_action(Action::More(i), w, cx);
                }
                let node = hit.and_then(Hit::table);
                if let Some(i) = node
                    && e.click_count >= 2
                {
                    return self.diagram_action(Action::Open(i), w, cx);
                }
                d.selected = hit;
                let original = node.map_or(cam.center, |i| {
                    let r = scene.borrow().nodes[i];
                    (r.x, r.y)
                });
                d.drag = Some(Drag {
                    start: pointer,
                    original,
                    node,
                    moved: false,
                });
                cx.notify();
                return;
            }
        };
        self.rebuild_model(doc_id, cx);
        if let Some(d) = self.doc_mut().diagram_mut() {
            d.selected = Some(Hit::Edge(edge));
            d.hover = None;
            if let Some(scene) = &d.scene {
                let mut cam = d.camera.get();
                cam.reveal_link(&scene.borrow(), edge);
                d.camera.set(cam);
            }
        }
        self.save_tabs_later(cx);
        cx.notify();
    }
    pub(super) fn diagram_move(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        let Some(rc) = &d.scene else { return };
        let mut cam = d.camera.get();
        let pointer = pos(e.position);
        if let Some(drag) = &mut d.drag {
            if e.pressed_button != Some(MouseButton::Left) {
                self.end_diagram_drag(cx);
                return;
            }
            let dx = pointer.0 - drag.start.0;
            let dy = pointer.1 - drag.start.1;
            if !drag.moved && dx.abs() + dy.abs() < 3. {
                return;
            }
            drag.moved = true;
            cam.auto_fit = false;
            d.hover = None;
            if let Some(index) = drag.node {
                rc.borrow_mut().drag(
                    index,
                    (
                        drag.original.0 + dx / cam.zoom,
                        drag.original.1 + dy / cam.zoom,
                    ),
                );
            } else {
                cam.center = (
                    drag.original.0 - dx / cam.zoom,
                    drag.original.1 - dy / cam.zoom,
                );
            }
            d.camera.set(cam);
            cx.notify();
        } else {
            let hit = rc.borrow().hit(cam.world(pointer), cam.zoom);
            if hit != d.hover {
                d.hover = hit;
                cx.notify()
            }
        }
    }
    pub(super) fn end_diagram_drag(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        let Some(drag) = d.drag.take() else { return };
        if drag.moved
            && let Some(index) = drag.node
            && let Some(scene) = &d.scene
        {
            let mut scene = scene.borrow_mut();
            scene.finish_drag(index);
            let count = scene.catalog_nodes;
            d.state.positions = scene.graph.nodes[..count]
                .iter()
                .zip(&scene.nodes[..count])
                .map(|(node, r)| (node.id.clone(), (r.x, r.y)))
                .collect();
            for (i, table) in d.state.draft.tables.iter_mut().enumerate() {
                if let Some(r) = scene.nodes.get(count + i) {
                    table.pos = Some((r.x, r.y));
                }
            }
            drop(scene);
            self.save_tabs_later(cx);
        }
        cx.notify();
    }
    pub(super) fn diagram_scroll(
        &mut self,
        e: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        if d.drag.is_some() {
            return;
        }
        let mut cam = d.camera.get();
        let delta = e.delta.pixel_delta(px(18.));
        let (dx, dy) = pos(delta);
        if e.modifiers.shift || (e.delta.precise() && !e.modifiers.secondary()) {
            cam.auto_fit = false;
            let (x, y) = if e.modifiers.shift && dx == 0. {
                (dy, 0.)
            } else {
                (dx, dy)
            };
            cam.center.0 -= x / cam.zoom;
            cam.center.1 -= y / cam.zoom;
        } else {
            cam.scale_at((dy * 0.004).clamp(-0.45, 0.45).exp(), Some(pos(e.position)));
        }
        d.camera.set(cam);
        d.hover = None;
        cx.stop_propagation();
        cx.notify();
    }
    pub fn diagram_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(d) = self.doc_mut().diagram_mut() else {
            return false;
        };
        let key = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        let in_search = d.search.read(cx).focus_handle(cx).is_focused(w);
        if mods.secondary() && key == "f" && (in_search || d.focus.is_focused(w)) {
            d.search.update(cx, |field, cx| field.focus(w, cx));
        } else if in_search {
            if key != "escape" {
                return false;
            }
            d.search.update(cx, |field, cx| field.set_value("", w, cx));
            w.focus(&d.focus);
        } else if d.focus.is_focused(w) {
            let action = match key {
                "escape" => {
                    if d.linking != Linking::Off {
                        d.linking = Linking::Off;
                        cx.notify();
                        return true;
                    }
                    d.selected = None;
                    d.hover = None;
                    d.notice = None;
                    cx.notify();
                    return true;
                }
                "0" => Action::Fit,
                "+" | "=" => Action::Zoom(1.2),
                "-" => Action::Zoom(1. / 1.2),
                "enter" => {
                    if let Some(i) = d.selected.and_then(Hit::table) {
                        Action::Open(i)
                    } else {
                        return false;
                    }
                }
                "s" if mods.secondary() => Action::Export,
                _ => return false,
            };
            self.diagram_action(action, w, cx);
        } else {
            return false;
        }
        true
    }
}
