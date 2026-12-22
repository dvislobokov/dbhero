//! Canvas and vector export share coordinates, key markers and typography.
//! Painting only visible rows keeps the element tree independent of catalog size.
use super::{
    scene::{HEADER, PAD, ROW},
    *,
};

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Style {
    Name,
    Schema,
    Type,
    Field,
    Key,
    Hint,
    Overview(f32),
}
impl Style {
    pub fn size(self) -> f32 {
        match self {
            Self::Name => 15.,
            Self::Schema => 11.,
            Self::Field => 13.,
            Self::Type | Self::Hint => 12.,
            Self::Key => 10.,
            Self::Overview(zoom) => 8.5 / zoom,
        }
    }
    pub fn bold(self) -> bool {
        matches!(
            self,
            Self::Name | Self::Key | Self::Hint | Self::Overview(_)
        )
    }
    pub fn right(self) -> bool {
        self == Self::Type
    }
}

pub(super) trait Painter {
    fn rect(&mut self, r: Rect, radius: f32, color: Rgba, border: Option<(f32, Rgba)>);
    fn line(&mut self, path: &[Pt], width: f32, color: Rgba);
    fn text(&mut self, value: &str, r: Rect, style: Style, color: Rgba);
    fn begin_node(&mut self, _n: &model::Node) {}
    fn begin_link(&mut self, _graph: &Graph, _e: &model::Edge) {}
    fn end(&mut self) {}
}

fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

pub(super) struct Screen<'a> {
    pub w: &'a mut Window,
    pub cx: &'a mut App,
    pub cam: Camera,
}

impl Screen<'_> {
    fn at(&self, p: Pt) -> Point<Pixels> {
        let (x, y) = self.cam.screen(p);
        point(px(x), px(y))
    }
    fn bounds(&self, r: Rect) -> Bounds<Pixels> {
        let z = self.cam.zoom;
        Bounds::new(self.at((r.x, r.y)), size(px(r.w * z), px(r.h * z)))
    }
    pub fn grid(&mut self, p: Palette) {
        let cam = self.cam;
        let mut step = 26. * cam.zoom;
        while step < 20. {
            step *= 2.;
        }
        let (x, y) = cam.screen((0., 0.));
        let x = cam.origin.0 + (x - cam.origin.0).rem_euclid(step);
        let y = cam.origin.1 + (y - cam.origin.1).rem_euclid(step);
        let color = if p.light {
            rgb(0xdce3ec)
        } else {
            rgb(0x2d3138)
        };
        let mut left = x;
        while left < cam.origin.0 + cam.size.0 {
            let mut top = y;
            while top < cam.origin.1 + cam.size.1 {
                self.w.paint_quad(fill(
                    Bounds::new(point(px(left), px(top)), size(px(1.2), px(1.2))),
                    color,
                ));
                top += step;
            }
            left += step;
        }
    }
}
impl Painter for Screen<'_> {
    fn rect(&mut self, r: Rect, radius: f32, color: Rgba, border: Option<(f32, Rgba)>) {
        let mut quad = fill(self.bounds(r), color).corner_radii(px(radius * self.cam.zoom));
        if let Some((width, tint)) = border {
            quad = quad
                .border_color(tint)
                .border_widths(px((width * self.cam.zoom).max(0.65)));
        }
        self.w.paint_quad(quad);
    }
    fn line(&mut self, path: &[Pt], width: f32, color: Rgba) {
        let Some((&start, rest)) = path.split_first() else {
            return;
        };
        let mut pen = PathBuilder::stroke(px((width * self.cam.zoom).max(0.8)));
        pen.move_to(self.at(start));
        for &p in rest {
            pen.line_to(self.at(p));
        }
        if let Ok(path) = pen.build() {
            self.w.paint_path(path, color);
        }
    }
    fn text(&mut self, value: &str, r: Rect, style: Style, color: Rgba) {
        if value.is_empty() {
            return;
        }
        let bounds = self.bounds(r);
        let mut typeface = self.w.text_style().font();
        typeface.weight = if style.bold() {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        };
        let font_size = px(style.size() * self.cam.zoom);
        let shape = |s: String| {
            let run = TextRun {
                len: s.len(),
                font: typeface.clone(),
                color: color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            self.w
                .text_system()
                .shape_line(s.into(), font_size, &[run], None)
        };
        let mut line = shape(value.replace(char::is_control, " "));
        if line.width > bounds.size.width {
            let idx = line
                .index_for_x((bounds.size.width - font_size).max(px(0.)))
                .unwrap_or(0);
            line = shape(format!("{}…", line.text.get(..idx).unwrap_or_default()));
        }
        let mut origin = bounds.origin;
        if style.right() {
            origin.x += bounds.size.width - line.width;
        }
        self.w.with_content_mask(Some(ContentMask { bounds }), |w| {
            let _ = line.paint(origin, bounds.size.height, w, self.cx);
        });
    }
}

/// A child can appear zero or many times, or at most once for a unique FK.
/// Nullable child columns make a parent optional.
fn marker(
    canvas: &mut impl Painter,
    end: Pt,
    neighbor: Pt,
    many: bool,
    zero: bool,
    color: Rgba,
    bg: Rgba,
) {
    let (x, y) = end;
    let dx = if neighbor.0 < x { -1. } else { 1. };
    let bar = |offset: f32| [(x + dx * offset, y - 5.), (x + dx * offset, y + 5.)];
    if many {
        canvas.line(&[(x, y - 5.), (x + 8. * dx, y), (x, y + 5.)], 1.6, color);
    } else {
        canvas.line(&bar(6.), 1.6, color);
    }
    if zero {
        canvas.rect(
            area(x + dx * 14. - 3.2, y - 3.2, 6.4, 6.4),
            3.2,
            bg,
            Some((1.45, color)),
        );
    } else {
        canvas.line(&bar(11.), 1.6, color);
    }
}

pub(super) struct View<'a> {
    pub p: Palette,
    pub clip: Rect,
    pub zoom: f32,
    pub selected: Option<Hit>,
    pub hover: Option<Hit>,
    pub linking: Option<Hit>,
    pub matches: &'a [Hit],
}
impl View<'_> {
    pub fn draw(&self, canvas: &mut impl Painter, scene: &Scene) {
        let p = self.p;
        let focus = self.hover.or(self.selected);
        let wire_color = if p.light {
            rgb(0x5277a6)
        } else {
            rgb(0x7d99bb)
        };
        let active: Vec<_> = (0..scene.graph.edges.len())
            .filter(|&i| focus.is_some_and(|h| scene.matches_edge(i, h)))
            .collect();
        let mut highlighted = vec![false; scene.nodes.len()];
        let mut found = vec![false; scene.nodes.len()];
        for i in self.matches.iter().filter_map(|hit| hit.table()) {
            found[i] = true;
        }
        for hot in [false, true] {
            for (i, (path, e)) in scene.wires.iter().zip(&scene.graph.edges).enumerate() {
                if path.len() < 2 || active.binary_search(&i).is_ok() != hot {
                    continue;
                }
                if hot {
                    highlighted[e.from] = true;
                    highlighted[e.to] = true;
                }
                if !path.windows(2).any(|s| {
                    let [(x, y), (a, b)] = [s[0], s[1]];
                    area(
                        x.min(a) - 6.,
                        y.min(b) - 6.,
                        (x - a).abs() + 12.,
                        (y - b).abs() + 12.,
                    )
                    .overlaps(self.clip)
                }) {
                    continue;
                }
                let color = if hot {
                    p.blue
                } else if active.is_empty() {
                    wire_color
                } else {
                    p.muted
                };
                canvas.begin_link(&scene.graph, e);
                canvas.line(path, if hot { 2.35 } else { 1.7 }, color);
                if self.zoom >= 0.45 {
                    marker(canvas, path[0], path[1], !e.unique, true, color, p.bg);
                    let end = path.len() - 1;
                    marker(
                        canvas,
                        path[end],
                        path[end - 1],
                        false,
                        e.optional,
                        color,
                        p.bg,
                    );
                }
                canvas.end();
            }
        }
        for (i, &r) in scene.nodes.iter().enumerate() {
            if !self.clip.overlaps(r) {
                continue;
            }
            let node = &scene.graph.nodes[i];
            let card = &scene.cards[i];
            let draft = card.draft;
            let selected = self.selected.and_then(Hit::table) == Some(i);
            let hovered = self.hover.and_then(Hit::table) == Some(i);
            let strong = selected || found[i];
            let emphasis = strong || hovered || highlighted[i];
            let border = if emphasis || draft {
                p.blue
            } else if p.light {
                rgb(0xb9c9dd)
            } else {
                rgb(0x444d59)
            };
            let header = if strong {
                p.selected
            } else if p.light {
                p.bar
            } else {
                rgb(0x282e37)
            };
            let body = if p.light {
                rgb(0xffffff)
            } else {
                rgb(0x1e2228)
            };
            let Rect { x, y, w, h } = r;
            canvas.begin_node(node);
            canvas.rect(r, 7., body, Some((if strong { 2. } else { 1. }, border)));
            let inset = if strong { 2. } else { 1. };
            let inner = w - 2. * inset;
            if self.zoom < 0.5 {
                // Keep one readable name per table even when the ordinary
                // column rows would be only a couple of screen pixels high.
                let heading = (14. / self.zoom).max(HEADER).min(h - 2. * inset);
                canvas.rect(area(x + inset, y + inset, inner, heading), 5., header, None);
                canvas.text(
                    &node.id.name,
                    area(x + 9., y + inset, w - 18., heading),
                    Style::Overview(self.zoom),
                    p.text,
                );
                for (row, &ci) in card.visible.iter().enumerate() {
                    let top = y + HEADER + PAD + (row as f32 + 0.5) * ROW;
                    if top < y + heading + 8.
                        || top < self.clip.y
                        || top > self.clip.y + self.clip.h
                    {
                        continue;
                    }
                    let field = &node.columns[ci];
                    let color = if field.primary {
                        p.good
                    } else if card.foreign[ci] {
                        p.blue
                    } else {
                        p.line
                    };
                    let width = (field.name.chars().count() as f32 * 7. + 14.).min(w * 0.68);
                    canvas.rect(area(x + 12., top - 2.5, width, 5.), 2., color, None);
                }
                canvas.end();
                continue;
            }
            canvas.rect(
                area(x + inset, y + inset, inner, HEADER - inset),
                6.,
                header,
                None,
            );
            canvas.rect(
                area(x + inset, y + HEADER - 8., inner, 8.),
                0.,
                header,
                None,
            );
            canvas.rect(
                area(x + inset, y + HEADER - 1., inner, 1.),
                0.,
                p.line,
                None,
            );
            {
                let (u, v) = (x + 13., y + 14.);
                canvas.rect(area(u, v, 17., 16.), 2., header, Some((1.4, p.blue)));
                canvas.line(&[(u, v + 5.), (u + 17., v + 5.)], 1.4, p.blue);
                canvas.line(&[(u + 6., v + 5.), (u + 6., v + 15.)], 1.2, p.blue);
                canvas.line(&[(u, v + 10.5), (u + 17., v + 10.5)], 1.2, p.blue);
                let schema = &node.id.schema;
                let mut title_width = w - 50.;
                if draft {
                    let label = tr::er_draft();
                    let width = label.chars().count() as f32 * 6.7 + 16.;
                    let left = x + w - width - 10.;
                    let fill = if strong { body } else { p.selected };
                    canvas.rect(area(left, y + 12., width, 20.), 4., fill, None);
                    canvas.text(
                        label,
                        area(left + 8., y + 12., width - 10., 20.),
                        Style::Schema,
                        p.blue,
                    );
                    title_width -= width + 6.;
                }
                if self.zoom >= 0.6 && !schema.is_empty() {
                    canvas.text(
                        schema,
                        area(x + 40., y + 3., title_width, 15.),
                        Style::Schema,
                        p.muted,
                    );
                    canvas.text(
                        &node.id.name,
                        area(x + 40., y + 16., title_width, 23.),
                        Style::Name,
                        p.text,
                    );
                } else {
                    canvas.text(
                        &node.id.name,
                        area(x + 40., y, title_width, HEADER),
                        Style::Name,
                        p.text,
                    );
                }
            }
            let top = y + HEADER + PAD;
            let first = ((self.clip.y - top) / ROW).floor().max(0.) as usize;
            let last = ((self.clip.y + self.clip.h - top) / ROW).ceil().max(0.) as usize;
            for (row, &ci) in card.visible.iter().enumerate().take(last).skip(first) {
                let field = &node.columns[ci];
                let pos = top + row as f32 * ROW;
                let lit = highlighted[i]
                    && active
                        .iter()
                        .any(|&ei| scene.matches_edge(ei, Hit::Column(i, ci)));
                let hit = Some(Hit::Column(i, ci));
                let marked = lit || self.selected == hit || self.linking == hit;
                if marked || self.hover == hit {
                    canvas.rect(
                        area(x + inset, pos, inner, ROW),
                        0.,
                        if marked { p.selected } else { p.hover },
                        None,
                    );
                }
                let pk = if p.light {
                    rgb(0x945100)
                } else {
                    rgb(0xf4c26d)
                };
                let fk = card.foreign[ci];
                let both = field.primary && fk;
                if field.primary {
                    canvas.text(
                        "PK",
                        area(x + if both { 5. } else { 12. }, pos, 16., ROW),
                        Style::Key,
                        pk,
                    );
                }
                if fk {
                    canvas.text(
                        "FK",
                        area(x + if both { 22. } else { 12. }, pos, 16., ROW),
                        Style::Key,
                        p.blue,
                    );
                }
                if !field.primary && !fk {
                    let tint = if p.light {
                        rgb(0x8c9fb7)
                    } else {
                        rgb(0x778497)
                    };
                    let dot = area(x + 16., pos + ROW / 2. - 2.4, 4.8, 4.8);
                    canvas.rect(
                        dot,
                        2.4,
                        if field.nullable { body } else { tint },
                        Some((1., tint)),
                    );
                }
                let name = field.name.chars().count() as f32 * 7.1 + 6.;
                let room = (w - 60. - name).max((w - 60.) * 0.5).min(w - 110.);
                let ty = (field.ty.chars().count() as f32 * 7.3 + 4.).min(room);
                canvas.text(
                    &field.name,
                    area(x + 40., pos, w - ty - 60., ROW),
                    Style::Field,
                    if lit { p.blue } else { p.text },
                );
                canvas.text(
                    &field.ty,
                    area(x + w - ty - 12., pos, ty, ROW),
                    Style::Type,
                    p.muted,
                );
            }
            if card.footer() {
                let pos = y + h - ROW - PAD;
                if self.hover == Some(Hit::More(i)) {
                    canvas.rect(area(x + inset, pos, inner, ROW), 0., p.hover, None);
                }
                let text = if let Some(Hit::Column(idx, ci)) = self.selected
                    && i == idx
                    && !card.visible.contains(&ci)
                {
                    canvas.rect(area(x + inset, pos, inner, ROW), 0., p.selected, None);
                    let c = &node.columns[ci];
                    format!("+  {}  ·  {}", c.name, c.ty)
                } else if card.expanded {
                    tr::er_collapse().to_owned()
                } else if card.visible.is_empty() && card.hidden > 0 {
                    format!("{} · {}", tr::er_no_keys(), tr::er_show_all())
                } else if card.hidden > 0 {
                    tr::er_more(card.hidden)
                } else {
                    tr::er_no_columns().to_owned()
                };
                canvas.text(&text, area(x + 12., pos, w - 24., ROW), Style::Hint, p.blue);
            }
            canvas.end();
        }
    }
}
