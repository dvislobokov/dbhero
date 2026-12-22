use super::{
    Graph, Pt, Rect, SavedDiagram, TableId,
    draft::NodeRef,
    layout::{self, Join},
    model,
};
use std::sync::Arc;

pub const HEADER: f32 = 44.;
pub const ROW: f32 = 25.;
pub const PAD: f32 = 5.;
const SHOW: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Table(usize),
    Column(usize, usize),
    More(usize),
    Edge(usize),
}
impl Hit {
    pub fn table(self) -> Option<usize> {
        match self {
            Self::Table(i) | Self::Column(i, _) | Self::More(i) => Some(i),
            Self::Edge(_) => None,
        }
    }
}
impl Rect {
    // Keep an explicit placement when a table changes height. If it would
    // cover another card, slide only the colliding one to the closest free
    // position on either axis. Both extremes are always available.
    fn beside(self, others: &[Self]) -> Self {
        const GAP: f32 = 26.;
        let free = |r: &Self| {
            !others.iter().any(|o| {
                r.x < o.x + o.w + GAP - 0.01
                    && r.x + r.w + GAP - 0.01 > o.x
                    && r.y < o.y + o.h + GAP - 0.01
                    && r.y + r.h + GAP - 0.01 > o.y
            })
        };
        if free(&self) {
            return self;
        }
        let distance = |r: &Self| (r.x - self.x).abs() + (r.y - self.y).abs();
        others
            .iter()
            .flat_map(|o| {
                [
                    Self {
                        y: o.y + o.h + GAP,
                        ..self
                    },
                    Self {
                        y: o.y - self.h - GAP,
                        ..self
                    },
                    Self {
                        x: o.x + o.w + GAP,
                        ..self
                    },
                    Self {
                        x: o.x - self.w - GAP,
                        ..self
                    },
                ]
            })
            .filter(free)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap_or(self)
    }

    pub fn contains(self, (x, y): Pt) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
    pub fn overlaps(self, r: Self) -> bool {
        self.x <= r.x + r.w
            && self.x + self.w >= r.x
            && self.y <= r.y + r.h
            && self.y + self.h >= r.y
    }
    pub fn center(self) -> Pt {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
    fn include(&mut self, (x, y): Pt) {
        let max_x = (self.x + self.w).max(x);
        let max_y = (self.y + self.h).max(y);
        self.x = self.x.min(x);
        self.y = self.y.min(y);
        self.w = max_x - self.x;
        self.h = max_y - self.y;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub origin: Pt,
    pub size: Pt,
    pub center: Pt,
    pub zoom: f32,
    pub auto_fit: bool,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            origin: (0., 0.),
            size: (0., 0.),
            center: (0., 0.),
            zoom: 1.,
            auto_fit: true,
        }
    }
}
impl Camera {
    pub fn resize(&mut self, origin: Pt, size: Pt, world: Rect) {
        self.origin = origin;
        self.size = size;
        if self.auto_fit {
            self.center = world.center();
            // Leave room for the floating zoom tools below the fitted graph.
            let controls = 40_f32.min(size.1 * 0.15);
            self.zoom = ((size.0 - 60.) / world.w.max(1.))
                .min((size.1 - 42. - controls) / world.h.max(1.))
                .clamp(0.08, 1.15);
            self.center.1 += controls * 0.5 / self.zoom;
        }
    }
    pub fn center_on(&mut self, r: Rect) {
        self.auto_fit = false;
        self.center = r.center();
        self.zoom = self.zoom.max(0.9);
    }
    // Keep a visible link still. When stepping to a different part of a large
    // graph, frame the two endpoint columns and the path between them.
    pub fn reveal_link(&mut self, scene: &Scene, index: usize) {
        let join = scene.joins[index];
        let a = scene.nodes[join.from];
        let b = scene.nodes[join.to];
        let mut r = Rect {
            x: a.x,
            y: a.y + join.from_y - ROW,
            w: a.w,
            h: 2. * ROW,
        };
        r.include((b.x, b.y + join.to_y - ROW));
        r.include((b.x + b.w, b.y + join.to_y + ROW));
        for &pt in &scene.wires[index] {
            r.include(pt);
        }
        let viewport = self.area();
        if self.zoom >= 0.5
            && viewport.contains((r.x, r.y))
            && viewport.contains((r.x + r.w, r.y + r.h))
        {
            return;
        }
        self.auto_fit = false;
        self.center = r.center();
        let ideal = ((self.size.0 - 42.) / r.w).min((self.size.1 - 50.) / r.h);
        self.zoom = ideal.clamp(0.08, self.zoom.max(0.95));
    }
    pub fn screen(&self, (x, y): Pt) -> Pt {
        (
            self.origin.0 + self.size.0 / 2. + (x - self.center.0) * self.zoom,
            self.origin.1 + self.size.1 / 2. + (y - self.center.1) * self.zoom,
        )
    }
    pub fn world(&self, (x, y): Pt) -> Pt {
        (
            (x - self.origin.0 - self.size.0 / 2.) / self.zoom + self.center.0,
            (y - self.origin.1 - self.size.1 / 2.) / self.zoom + self.center.1,
        )
    }
    pub fn area(&self) -> Rect {
        let (x, y) = self.world(self.origin);
        Rect {
            x,
            y,
            w: self.size.0 / self.zoom,
            h: self.size.1 / self.zoom,
        }
    }
    pub fn scale_at(&mut self, factor: f32, pointer: Option<Pt>) {
        let anchor = pointer.unwrap_or_else(|| self.screen(self.center));
        let before = self.world(anchor);
        self.auto_fit = false;
        self.zoom = (self.zoom * factor).clamp(0.08, 2.4);
        let after = self.world(anchor);
        self.center.0 += before.0 - after.0;
        self.center.1 += before.1 - after.1;
    }
}

#[derive(Clone, Debug)]
pub struct Card {
    pub visible: Vec<usize>,
    pub foreign: Vec<bool>,
    pub hidden: usize,
    pub expanded: bool,
    pub draft: bool,
}
impl Card {
    pub fn footer(&self) -> bool {
        self.hidden > 0 || self.expanded || self.visible.is_empty()
    }
    pub fn row_y(&self, col: Option<usize>) -> f32 {
        let row = col.and_then(|ci| self.visible.iter().position(|&i| i == ci));
        if let Some(y) = row.or_else(|| self.footer().then_some(self.visible.len())) {
            HEADER + PAD + (y as f32 + 0.5) * ROW
        } else {
            HEADER / 2.
        }
    }
}
#[derive(Clone)]
pub struct Scene {
    /// Catalog tables followed by draft tables.
    pub graph: Arc<Graph>,
    /// The graph as loaded from the database, without draft tables or links.
    pub catalog: Arc<Graph>,
    /// Number of nodes that belong to the catalog.
    pub catalog_nodes: usize,
    /// For every merged edge the index of its draft link, if any.
    pub edge_links: Vec<Option<usize>>,
    pub cards: Vec<Card>,
    pub nodes: Vec<Rect>,
    pub joins: Vec<Join>,
    pub wires: Vec<Vec<Pt>>,
    pub world: Rect,
}
impl Scene {
    pub fn new(catalog: Arc<Graph>, saved: &SavedDiagram) -> Self {
        let mut graph = (*catalog).clone();
        let catalog_nodes = graph.nodes.len();
        let draft = &saved.draft;
        for t in &draft.tables {
            graph.nodes.push(model::Node {
                id: TableId::new(t.schema.trim(), t.name.trim()),
                columns: t
                    .columns
                    .iter()
                    .map(|c| model::Column {
                        name: c.name.clone(),
                        ty: c.ty.clone(),
                        primary: c.primary,
                        nullable: !c.not_null && !c.primary,
                    })
                    .collect(),
            });
        }
        let node_of = |r: &NodeRef| match r {
            NodeRef::Catalog(id) => catalog.nodes.iter().position(|n| &n.id == id),
            NodeRef::Draft(id) => draft
                .tables
                .iter()
                .position(|t| t.id == *id)
                .map(|i| catalog_nodes + i),
        };
        let mut edge_links = vec![None; graph.edges.len()];
        for (index, link) in draft.links.iter().enumerate() {
            let (Some(from), Some(to)) = (node_of(&link.from), node_of(&link.to)) else {
                continue;
            };
            if from >= graph.nodes.len() || to >= graph.nodes.len() {
                continue;
            }
            let optional = graph.nodes[from]
                .columns
                .iter()
                .find(|c| c.name == link.from_column)
                .is_some_and(|c| c.nullable);
            graph.edges.push(model::Edge {
                name: String::new(),
                from,
                to,
                columns: vec![(link.from_column.clone(), link.to_column.clone())],
                unique: false,
                optional,
            });
            edge_links.push(Some(index));
        }
        let graph = Arc::new(graph);
        let mut foreign: Vec<_> = graph
            .nodes
            .iter()
            .map(|n| vec![false; n.columns.len()])
            .collect();
        let mut key = foreign.clone();
        let mut endpoints = Vec::with_capacity(graph.edges.len());
        for e in &graph.edges {
            let mut first = None;
            for (a, b) in &e.columns {
                let col = |i: usize, name: &str| {
                    graph.nodes[i].columns.iter().position(|c| c.name == name)
                };
                let from = col(e.from, a);
                let to = col(e.to, b);
                if let Some(k) = from {
                    foreign[e.from][k] = true;
                    key[e.from][k] = true;
                }
                if let Some(k) = to {
                    key[e.to][k] = true;
                }
                first.get_or_insert((from, to));
            }
            endpoints.push(first.unwrap_or_default());
        }
        let mut cards = Vec::with_capacity(graph.nodes.len());
        let mut sizes = Vec::with_capacity(cards.capacity());
        for (i, (node, foreign)) in graph.nodes.iter().zip(foreign).enumerate() {
            let is_draft = i >= catalog_nodes;
            let expanded = !is_draft
                && saved.expanded.contains(&node.id)
                && (node.columns.len() > SHOW || saved.keys_only);
            let mut visible: Vec<_> = (0..node.columns.len())
                .filter(|&j| {
                    is_draft || expanded || !saved.keys_only || node.columns[j].primary || key[i][j]
                })
                .collect();
            if !is_draft && !expanded && visible.len() > SHOW {
                visible.sort_by_key(|&j| !(node.columns[j].primary || key[i][j]));
                visible.truncate(SHOW);
                visible.sort_unstable();
            }
            let hidden = node.columns.len() - visible.len();
            let card = Card {
                visible,
                foreign,
                hidden,
                expanded,
                draft: is_draft,
            };
            let field_width = node
                .columns
                .iter()
                .map(|c| c.name.chars().count().min(35) + c.ty.chars().count().min(23))
                .max()
                .unwrap_or(0);
            let width = (field_width.max(node.id.name.chars().count().min(50)) as f32 * 7.1 + 84.)
                .clamp(238., 380.);
            let height =
                HEADER + 2. * PAD + (card.visible.len() + usize::from(card.footer())) as f32 * ROW;
            sizes.push((width, height));
            cards.push(card);
        }
        let joins: Vec<_> = graph
            .edges
            .iter()
            .zip(endpoints)
            .map(|(e, (a, b))| Join {
                from: e.from,
                to: e.to,
                from_y: cards[e.from].row_y(a),
                to_y: cards[e.to].row_y(b),
            })
            .collect();
        let mut nodes = layout::arrange(&sizes, &joins);
        let draft_count = graph.nodes.len() - catalog_nodes;
        if !saved.positions.is_empty() || draft_count > 0 {
            // A refresh may introduce new nodes. Existing manual positions
            // take priority over the automatic locations of newcomers.
            let mut placed = Vec::with_capacity(nodes.len());
            let mut order = Vec::with_capacity(nodes.len());
            for (i, (rect, n)) in nodes.iter_mut().zip(&graph.nodes).enumerate() {
                let manual = if i >= catalog_nodes {
                    draft.tables[i - catalog_nodes].pos
                } else {
                    saved
                        .positions
                        .iter()
                        .find(|(id, _)| id == &n.id)
                        .map(|&(_, p)| p)
                };
                if let Some((x, y)) = manual {
                    rect.x = x;
                    rect.y = y;
                }
                order.push((manual.is_none(), i));
            }
            order.sort_by(|(fresh, i), (new, j)| {
                fresh.cmp(new).then(nodes[*i].y.total_cmp(&nodes[*j].y))
            });
            for (_, i) in order {
                nodes[i] = nodes[i].beside(&placed);
                placed.push(nodes[i]);
            }
        }
        let mut scene = Self {
            graph,
            catalog,
            catalog_nodes,
            edge_links,
            cards,
            nodes,
            joins,
            wires: vec![],
            world: Rect::default(),
        };
        scene.route();
        scene
    }
    pub fn is_draft(&self, node: usize) -> bool {
        node >= self.catalog_nodes
    }
    /// Index of the draft table for a draft node.
    pub fn draft_index(&self, node: usize) -> Option<usize> {
        node.checked_sub(self.catalog_nodes)
    }
    /// Index of the draft link behind a merged edge.
    pub fn link_index(&self, edge: usize) -> Option<usize> {
        self.edge_links.get(edge).copied().flatten()
    }
    pub fn route(&mut self) {
        self.wires = layout::route(&self.nodes, &self.joins);
        let mut world = self.nodes.first().copied().unwrap_or_default();
        for r in &self.nodes {
            world.include((r.x, r.y));
            world.include((r.x + r.w, r.y + r.h));
        }
        for &p in self.wires.iter().flatten() {
            world.include(p)
        }
        self.world = world;
    }
    pub fn finish_drag(&mut self, index: usize) {
        let mut others = self.nodes.clone();
        let moving = others.swap_remove(index);
        self.nodes[index] = moving.beside(&others);
        self.route();
    }
    // Keep dragging independent of the global router. Recompute the final
    // obstacle-avoiding paths once, on release.
    pub fn drag(&mut self, index: usize, p: Pt) {
        self.nodes[index].x = p.0;
        self.nodes[index].y = p.1;
        for (j, wire) in self.joins.iter().zip(&mut self.wires) {
            if j.from != index && j.to != index {
                continue;
            }
            let a = self.nodes[j.from];
            let b = self.nodes[j.to];
            let (x, u, mid) = if a.x + a.w + 40. < b.x {
                (a.x + a.w, b.x, (a.x + a.w + b.x) / 2.)
            } else if b.x + b.w + 40. < a.x {
                (a.x, b.x + b.w, (a.x + b.x + b.w) / 2.)
            } else {
                (a.x + a.w, b.x + b.w, (a.x + a.w).max(b.x + b.w) + 32.)
            };
            let (y, v) = (a.y + j.from_y, b.y + j.to_y);
            *wire = vec![(x, y), (mid, y), (mid, v), (u, v)];
        }
    }
    pub fn hit(&self, p: Pt, zoom: f32) -> Option<Hit> {
        for (i, r) in self.nodes.iter().enumerate().rev() {
            if !r.contains(p) {
                continue;
            }
            let top = r.y + HEADER + PAD;
            let card = &self.cards[i];
            if p.1 >= top && zoom >= 0.5 {
                let idx = ((p.1 - top) / ROW) as usize;
                if let Some(&ci) = card.visible.get(idx) {
                    return Some(Hit::Column(i, ci));
                }
                if (card.expanded || card.hidden > 0) && idx == card.visible.len() {
                    return Some(Hit::More(i));
                }
            }
            return Some(Hit::Table(i));
        }
        let mut nearest = 6. / zoom;
        let mut hit = None;
        for (i, path) in self.wires.iter().enumerate() {
            for segment in path.windows(2) {
                let [(x, y), (u, v)] = [segment[0], segment[1]];
                let dx = p.0 - p.0.clamp(x.min(u), x.max(u));
                let dy = p.1 - p.1.clamp(y.min(v), y.max(v));
                let d = dx.hypot(dy);
                if d < nearest {
                    nearest = d;
                    hit = Some(Hit::Edge(i));
                }
            }
        }
        hit
    }
    pub fn find(&self, text: &str) -> Vec<Hit> {
        if text.is_empty() {
            return vec![];
        }
        let needle = text.to_lowercase();
        let mut hits = Vec::new();
        let mut partial = Vec::new();
        for (i, n) in self.graph.nodes.iter().enumerate() {
            let table = n.id.name.to_lowercase();
            let full = format!("{}.{table}", n.id.schema.to_lowercase());
            if table == needle || full == needle {
                hits.push(Hit::Table(i));
            } else if full.contains(&needle) {
                partial.push(Hit::Table(i));
            }
            for (j, col) in n.columns.iter().enumerate() {
                let name = col.name.to_lowercase();
                if name == needle {
                    hits.push(Hit::Column(i, j));
                } else if name.contains(&needle)
                    || (needle.contains('.') && format!("{full}.{name}").ends_with(&needle))
                {
                    partial.push(Hit::Column(i, j));
                }
            }
        }
        hits.extend(partial);
        hits
    }
    pub fn matches_edge(&self, index: usize, focus: Hit) -> bool {
        let e = &self.graph.edges[index];
        match focus {
            Hit::Edge(i) => index == i,
            Hit::Table(i) | Hit::More(i) => e.from == i || e.to == i,
            Hit::Column(i, c) => {
                let name = &self.graph.nodes[i].columns[c].name;
                e.columns
                    .iter()
                    .any(|(a, b)| (e.from == i && a == name) || (e.to == i && b == name))
            }
        }
    }
    pub fn next_edge(&self, hit: Hit) -> Option<usize> {
        (0..self.graph.edges.len()).find(|&i| self.matches_edge(i, hit))
    }
}
