use gpui::{prelude::*, *};
use gpui_component_assets::Assets;
use std::borrow::Cow;

pub struct Icons;
impl AssetSource for Icons {
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Assets.list(path)
    }
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = LOGOS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        let d = match path {
            "function" => "M15 4 Q10 1 9 7 L6 18 Q5 22 2 20 M4 10 H13 M14 13 L21 21 M21 13 L14 21",
            "types" => "M12 2l9 5v10l-9 5-9-5V7zM3 7l9 5 9-5M12 12v10",
            "schema" => "M8 2h8v6H8zM2 16h7v6H2zM15 16h7v6h-7zM12 8v4M5.5 16v-4h13v4",
            "folder" => "M2 5h8l2 3h10v12H2Z",
            "columns" => "M3 4h18v16H3ZM9 4v16M15 4v16",
            "index" => "M2 5h18M2 10h8M2 15h6M19 15a4 4 0 1 1-8 0 4 4 0 1 1 8 0M18 18l4 4",
            "fk" => {
                "M8 8a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M8 8h13l-3 3m3-3-3-3M5 12v5h12m-3-3 3 3-3 3"
            }
            "refs" => "M2 5h6v6H2zM16 14h6v6h-6zM8 8h4v9h4M8 14l-3 3-3-3M5 11v6",
            "bolt" => "M14 2L4 14h7l-1 8 10-12h-7Z",
            "db" => {
                "M3 5a9 3.5 0 1 0 18 0 9 3.5 0 1 0-18 0 M3 5v14a9 3.5 0 0 0 18 0V5 M3 12a9 3.5 0 0 0 18 0"
            }
            "grid" => "M3 4H21V20H3Z M3 10H21M3 15H21M10 4V20",
            "time" => "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M12 6v6l4 2",
            "save" => "M4 3h12l5 5v13H3V3h1M8 3v6h8V3M7 21v-8h10v8",
            "pin" => "M15 3l6 6-4 1-5 5v4l-7-7h4l5-5zM9 15l-6 6",
            "refresh" => "M20 10a8 8 0 1 0 0 5M20 4v6h-6",
            "star" => "M12 2l3 6 7 1-5 5 1 7-6-3-6 3 1-7-5-5 7-1Z",
            "search" => "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6",
            "plus" => "M4 12h16M12 4v16",
            "down" => "M6 9l6 6 6-6",
            "collapse" => "M6 3l6 6 6-6M6 21l6-6 6 6",
            "right" => "M9 6l6 6-6 6",
            "left" => "M15 6l-6 6 6 6",
            "key" => "M21 7a5 5 0 1 1-10 0 5 5 0 1 1 10 0 M12 11l-10 10h5v-3h3v-3l4-4",
            "doc" => "M4 3h16v18H4Z M8 8h8M8 12h8M8 16h4",
            "hash" => "M5 8h16M3 16h16M10 3L6 21M18 3l-4 18",
            "cal" => "M3 5H21V21H3ZM3 10h18M8 3v4M16 3v4",
            "close" => "M5 5l14 14M19 5L5 19",
            "min" => "M4 12h16",
            "max" => "M4 4h16v16H4Z",
            "run" => "M5 3l15 9-15 9Z",
            "format" => "M3 5h18M3 10h12M3 15h8M13 21l8-8",
            "check" => "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M7 12l3 3 7-7",
            "filter" => "M2 4h20l-8 9v6l-4 2v-8Z",
            "copy" => "M8 8h13v13H8Z M4 16H3V3h13v1",
            "export" => "M12 2v13M7 10l5 5 5-5M3 16v5h18v-5",
            "sun" => {
                "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0 M12 2v2M12 20v2M2 12h2M20 12h2M5 5l1 1M18 18l1 1M19 5l-1 1M6 18l-1 1"
            }
            "moon" => "M20 15A9 9 0 0 1 9 3 9 9 0 1 0 20 15Z",
            "density" => "M3 5h18M3 10h18M3 15h18M3 20h18",
            "panel" => "M2 4h20v16H2ZM15 4v16",
            "code" => "M7 6l-6 6 6 6M17 6l6 6-6 6M14 3l-4 18",
            "shield" => "M12 2L3 6v5q1 7 9 11 8-4 9-11V6Z",
            "settings" => "M3 6h4m4 0h10M3 18h10m4 0h4M7 4h4v4H7ZM13 16h4v4h-4Z",
            _ => return Assets.load(path),
        };
        Ok(Some(Cow::Owned(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="{d}"/></svg>"#).into_bytes())))
    }
}
const LOGOS: &[(&str, &[u8])] = &[
    ("sqlite.svg", include_bytes!("../design/icons/sqlite.svg")),
    (
        "postgresql.svg",
        include_bytes!("../design/icons/postgresql.svg"),
    ),
    ("mysql.svg", include_bytes!("../design/icons/mysql.svg")),
    (
        "microsoftsqlserver.svg",
        include_bytes!("../design/icons/microsoftsqlserver.svg"),
    ),
    ("mongodb.svg", include_bytes!("../design/icons/mongodb.svg")),
    ("mariadb.svg", include_bytes!("../design/icons/mariadb.svg")),
    ("redis.svg", include_bytes!("../design/icons/redis.svg")),
    ("title.png", include_bytes!("../assets/app/title.png")),
];
pub fn app_icon() -> Img {
    img(ImageSource::Resource(Resource::Embedded(
        "title.png".into(),
    )))
    .size(px(19.))
    .flex_none()
}
pub fn logo(index: usize, side: f32) -> Img {
    img(ImageSource::Resource(Resource::Embedded(
        LOGOS[index.saturating_sub(1)].0.into(),
    )))
    .size(px(side))
    .flex_none()
}
#[derive(Copy, Clone)]
pub struct Palette {
    pub bg: Rgba,
    pub panel: Rgba,
    pub bar: Rgba,
    pub line: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub blue: Rgba,
    pub selected: Rgba,
    pub hover: Rgba,
    pub good: Rgba,
    pub bad: Rgba,
}
impl Palette {
    pub fn new(light: bool) -> Self {
        let c = |d, l| rgb(if light { l } else { d });
        Self {
            bg: c(0x18191b, 0xffffff),
            panel: c(0x1d1e20, 0xf7f8f9),
            bar: c(0x212225, 0xf4f5f6),
            line: c(0x34363a, 0xdfe1e5),
            text: c(0xeceef1, 0x1b1d20),
            muted: c(0xa0a5ae, 0x5e6570),
            blue: c(0x8ec1ff, 0x125ba8),
            selected: c(0x223d60, 0xd9eaff),
            hover: c(0x2d3035, 0xe7edf5),
            good: c(0x80d2a6, 0x0e7047),
            bad: c(0xff9f99, 0xb22421),
        }
    }
    pub fn button(
        &self,
        id: impl Into<ElementId>,
        icon: &'static str,
        label: impl Into<SharedString>,
    ) -> Stateful<Div> {
        let label = label.into();
        Self::button_base(id, self.hover)
            .when(!icon.is_empty(), |d| {
                d.child(glyph(icon).text_color(self.muted))
            })
            .when(!label.is_empty(), |d| d.child(label))
    }

    pub fn primary_button(&self, id: &'static str, label: &'static str) -> Stateful<Div> {
        Self::button_base(id, rgb(0x165bb3))
            .h(px(34.))
            .px_4()
            .bg(rgb(0x236ac8))
            .text_color(rgb(0xffffff))
            .child(label)
    }

    fn button_base(id: impl Into<ElementId>, hover: Rgba) -> Stateful<Div> {
        row()
            .id(id)
            .px_2()
            .h(px(28.))
            .flex_none()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
    }
    pub fn strip(&self) -> Div {
        row()
            .h(px(42.))
            .px_3()
            .flex_none()
            .border_b_1()
            .border_color(self.line)
            .bg(self.bar)
    }
}
pub fn row() -> Div {
    div().flex().items_center().gap_2()
}
pub fn col() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub fn glyph(name: &'static str) -> Svg {
    svg()
        .path(name)
        .size(px(16.))
        .flex_none()
        .text_color(rgb(0x858c98))
}
pub fn bold(label: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(label.into())
}
