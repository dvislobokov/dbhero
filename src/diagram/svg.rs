//! Standalone, inert SVG. Only metadata and diagram geometry are exported.
use super::{
    paint::{Painter, Style, View},
    *,
};
use std::fmt::Write;

struct Svg(String);

fn escape(value: &str) -> String {
    let clean = value.replace(
        |c: char| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'),
        " ",
    );
    quick_xml::escape::escape(clean).into_owned()
}

fn color(c: Rgba) -> String {
    let byte = |x: f32| (x * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

impl Painter for Svg {
    fn rect(&mut self, r: Rect, radius: f32, fill: Rgba, border: Option<(f32, Rgba)>) {
        let Rect { x, y, w, h } = r;
        write!(
            self.0,
            r#"<rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" rx="{radius}" fill="{}""#,
            color(fill)
        )
        .unwrap();
        if let Some((width, tint)) = border {
            write!(
                self.0,
                r#" stroke="{}" stroke-width="{width}""#,
                color(tint)
            )
            .unwrap();
        }
        self.0.push_str("/>\n");
    }
    fn line(&mut self, path: &[Pt], width: f32, tint: Rgba) {
        write!(
            self.0,
            r#"<polyline fill="none" stroke="{}" stroke-width="{width}" points=""#,
            color(tint)
        )
        .unwrap();
        for (x, y) in path {
            write!(self.0, "{x:.2},{y:.2} ").unwrap();
        }
        self.0.push_str("\"/>\n");
    }
    fn text(&mut self, value: &str, r: Rect, style: Style, tint: Rgba) {
        if value.is_empty() {
            return;
        }
        let (x, anchor) = if style.right() {
            (r.x + r.w, "end")
        } else {
            (r.x, "start")
        };
        let size = style.size();
        let weight = if style.bold() { 600 } else { 400 };
        let y = r.y + r.h / 2. + size * 0.34;
        let mut width = 0.;
        let mut display = String::new();
        for c in value.chars() {
            width += size
                * match c {
                    'i' | 'j' | 'l' | '.' | ' ' | ',' | ':' | '!' | '|' => 0.32,
                    'W' | 'M' | '@' | 'Ж' | 'Ш' | 'Щ' => 0.95,
                    _ if u32::from(c) >= 0x2e80 => 1.05,
                    _ if c.is_uppercase() => 0.72,
                    _ => 0.59,
                };
            if width > r.w {
                display.pop();
                display.push('…');
                break;
            }
            display.push(c);
        }
        write!(self.0,r#"<text x="{x:.2}" y="{y:.2}" text-anchor="{anchor}" font-size="{size}" font-weight="{weight}" fill="{}">"#,color(tint)).unwrap();
        if display != value {
            write!(self.0, "<title>{}</title>", escape(value)).unwrap();
        }
        writeln!(self.0, "{}</text>", escape(&display)).unwrap();
    }
    fn begin_node(&mut self, node: &model::Node) {
        writeln!(
            self.0,
            "<g><title>{}.{}</title>",
            escape(&node.id.schema),
            escape(&node.id.name)
        )
        .unwrap();
    }
    fn begin_link(&mut self, graph: &Graph, edge: &model::Edge) {
        writeln!(
            self.0,
            "<g><title>{}</title>",
            escape(&edge_label(graph, edge))
        )
        .unwrap();
    }
    fn end(&mut self) {
        self.0.push_str("</g>\n");
    }
}

fn encode(scene: &Scene, p: Palette) -> String {
    let world = scene.world;
    let clip = Rect {
        x: world.x - 28.,
        y: world.y - 28.,
        w: (world.w + 56.).ceil(),
        h: (world.h + 56.).ceil(),
    };
    let Rect { x, y, w, h } = clip;
    let mut svg = Svg(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{x} {y} {w} {h}" font-family="Segoe UI, Helvetica, Arial, sans-serif" stroke-linejoin="round">
"#
    ));
    svg.rect(clip, 0., p.bg, None);
    View {
        p,
        clip,
        zoom: 1.,
        selected: None,
        hover: None,
        linking: None,
        matches: &[],
    }
    .draw(&mut svg, scene);
    svg.0.push_str("</svg>\n");
    svg.0
}

impl Workspace {
    pub(super) fn export_diagram(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.doc().id;
        let p = self.palette();
        let Some(d) = self.doc_mut().diagram_mut() else {
            return;
        };
        if d.saving {
            return;
        }
        let Some(scene) = d.scene.as_ref().map(|rc| rc.borrow().clone()) else {
            return;
        };
        if scene.nodes.is_empty() {
            return;
        }
        d.saving = true;
        d.notice = None;
        let picker = cx.prompt_for_new_path(std::path::Path::new(""), Some("diagram.svg"));
        cx.spawn(async move |this, cx| {
            let message = match picker.await {
                Ok(Ok(Some(path))) => {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            crate::files::write_file(
                                path,
                                "svg",
                                encode(&scene, p).as_bytes(),
                                None,
                            )
                        })
                        .await;
                    Some(match result {
                        Ok(path) => format!("{} · {}", tr::er_exported(), path.display()),
                        Err(e) => format!("{} · {e:#}", tr::file_error()),
                    })
                }
                Ok(Err(e)) => Some(format!("{} · {e:#}", tr::file_error())),
                _ => None,
            };
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = v
                    .docs
                    .iter_mut()
                    .find(|doc| doc.id == id)
                    .and_then(Document::diagram_mut)
                {
                    d.saving = false;
                    d.notice = message;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Graph, Palette, SavedDiagram, Scene, TableId, encode, model};
    #[test]
    fn svg_contains_inert_utf8_metadata_and_every_card_in_both_themes() {
        let mut graph = Graph::default();
        for name in ["table<&>", "</title><script>1</script>", "заказы\"'🛒\u{b}"] {
            graph.nodes.push(model::Node {
                id: TableId::new("public", name),
                columns: vec![model::Column {
                    name: "id".into(),
                    ty: "int".into(),
                    primary: true,
                    nullable: false,
                }],
            });
        }
        graph.edges.push(model::Edge {
            from: 2,
            to: 0,
            name: "link<&>".into(),
            columns: vec![("id".into(), "id".into())],
            ..Default::default()
        });
        let scene = Scene::new(Arc::new(graph), &SavedDiagram::default());
        for light in [false, true] {
            let svg = encode(&scene, Palette::new(light));
            assert!(
                svg.contains("заказы")
                    && svg.contains("&lt;script&gt;")
                    && svg.contains("link&lt;&amp;&gt;")
            );
            assert!(!svg.contains("<script") && !svg.contains('\u{b}'));
            assert_eq!(svg.matches("<g>").count(), 4);
            let mut reader = quick_xml::Reader::from_str(&svg);
            while reader.read_event().unwrap() != quick_xml::events::Event::Eof {}
        }
    }
}
