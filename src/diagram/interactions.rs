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
}

#[derive(Clone, Copy)]
pub(super) enum StringTarget {
    Table(usize),
    Edge(usize),
}

impl Workspace {
    pub(super) fn diagram_action(
        &mut self,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use self::Action::*;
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
                let graph = scene.borrow().graph.clone();
                match action {
                    Keys => {
                        d.state.keys_only = !d.state.keys_only;
                        d.state.expanded.clear();
                    }
                    More(i) => {
                        let Some(node) = graph.nodes.get(i) else {
                            return;
                        };
                        if d.state.expanded.contains(&node.id) {
                            d.state.expanded.retain(|id| *id != node.id)
                        } else {
                            d.state.expanded.push(node.id.clone())
                        }
                    }
                    Arrange => d.state.positions.clear(),
                    _ => unreachable!(),
                }
                let next = Scene::new(graph, &d.state);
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
                let graph = scene.borrow().graph.clone();
                let Some(edge) = graph.edges.get(i) else {
                    return;
                };
                let sql = model::join_sql(self.source.dialect(), &graph, edge, true);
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
                        model::join_sql(self.source.dialect(), &graph, edge, false)
                    }
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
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
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        let Some(scene) = &d.scene else { return };
        w.focus(&d.focus);
        d.notice = None;
        let cam = d.camera.get();
        let pointer = pos(e.position);
        let hit = scene.borrow().hit(cam.world(pointer), cam.zoom);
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
            d.state.positions = scene
                .graph
                .nodes
                .iter()
                .zip(&scene.nodes)
                .map(|(node, r)| (node.id.clone(), (r.x, r.y)))
                .collect();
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
