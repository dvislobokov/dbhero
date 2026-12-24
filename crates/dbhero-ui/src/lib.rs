use gpui::{prelude::*, *};
use gpui_component_assets::Assets;
use std::borrow::Cow;

pub mod motion;

/// Window surface settings shared by the UI helpers. The application keeps its
/// own preferences and mirrors the visual subset here before rendering.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct SurfacePrefs {
    pub light: bool,
    pub motion: bool,
    pub translucent: bool,
    pub editor_translucent: bool,
    pub translucency: u8,
    pub blur: bool,
}

impl Global for SurfacePrefs {}

impl Default for SurfacePrefs {
    fn default() -> Self {
        let translucent = !cfg!(target_os = "linux");
        Self {
            light: false,
            motion: true,
            translucent,
            editor_translucent: translucent,
            translucency: 2,
            blur: translucent,
        }
    }
}

impl SurfacePrefs {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    pub fn panel_alpha(self) -> f32 {
        if !self.translucent {
            return 1.;
        }
        // Light surfaces need a white base even over a completely black desktop.
        if self.light {
            return match self.translucency {
                1 => 0.97,
                3 => 0.87,
                _ => 0.93,
            };
        }
        match self.translucency {
            1 => 0.84,
            3 => 0.62,
            _ => 0.70,
        }
    }

    pub fn editor_alpha(self) -> f32 {
        if !self.editor_translucent {
            return 1.;
        }
        if self.light {
            return match self.translucency {
                1 => 0.985,
                3 => 0.925,
                _ => 0.965,
            };
        }
        match self.translucency {
            1 => 0.90,
            3 => 0.72,
            _ => 0.80,
        }
    }
}

// Resolve the family once on theme changes. GPUI retries missing names on every text run.
pub fn system_font(cx: &App) -> SharedString {
    let preferred = if cfg!(windows) {
        "Segoe UI"
    } else if cfg!(target_os = "linux") {
        "Adwaita Sans"
    } else {
        ".SystemUIFont"
    };
    let system = cx.text_system();
    let id = system.resolve_font(&font(preferred));
    system
        .get_font_for_id(id)
        .map(|resolved| resolved.family)
        .unwrap_or_else(|| preferred.into())
}

// GPUI resolves fonts by family name. A missing family may fall back to a proportional UI font.
#[cfg(target_os = "linux")]
static MONO_FONT: std::sync::OnceLock<&str> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
pub fn select_code_font(cx: &App) {
    MONO_FONT.get_or_init(|| {
        let installed = cx.text_system().all_font_names();
        [
            "JetBrains Mono",
            "Noto Sans Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Source Code Pro",
            "Adwaita Mono",
            "Fira Code",
            "Ubuntu Mono",
        ]
        .into_iter()
        .find(|name| installed.iter().any(|family| family == name))
        .unwrap_or("monospace")
    });
}

pub fn code_font() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        MONO_FONT.get().copied().unwrap_or("monospace")
    }
    #[cfg(target_os = "macos")]
    {
        "Menlo"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        "Consolas"
    }
}

pub struct Icons;
impl AssetSource for Icons {
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Assets.list(path)
    }
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = LOGOS
            .iter()
            .chain(PRESET_LOGOS.iter())
            .chain(std::iter::once(&TITLE))
            .find(|(name, _)| *name == path)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        let d = match path {
            "pencil" => "M15 5l4 4M4 20l5-1L21 7l-4-4L5 15z",
            "user" => "M16 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 21v-2a5 5 0 0 1 5-5h6a5 5 0 0 1 5 5v2",
            "trash" => "M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7",
            "undo" => "M3 11l6-6M3 11l6 6M4 11h10a6 6 0 0 1 6 6v2",
            "function" => "M15 4 Q10 1 9 7 L6 18 Q5 22 2 20 M4 10 H13 M14 13 L21 21 M21 13 L14 21",
            "types" => "M12 2l9 5v10l-9 5-9-5V7zM3 7l9 5 9-5M12 12v10",
            "database" => {
                "M5 5V2h15a2 2 0 0 1 2 2v14h-3M4 6h11a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2Z"
            }
            "server" => "M2 3h20v7H2zM2 14h20v7H2zM5 6.5h2M5 17.5h2",
            "activity" => "M2 12h5l3-9 4 18 3-9h5",
            "diagram" => "M2 3h8v8H2zM2 6h8m4 7h8v8h-8zM14 16h8M6 11v6h8M10 7h8v6",
            "fit" => "M9 3H3v6M15 3h6v6M21 15v6h-6M9 21H3v-6M8 9h8v6H8z",
            "arrange" => "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
            "minus" => "M4 12h16",
            "submit-rows" => "M4 20h16M12 16V4M5 11l7-7 7 7",
            "sessions" => "M2 3h20v16H2zM2 8h20M6 3v16M9 14h2l2-3 2 5 2-2h2",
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
            "first" => "M5 5v14M18 5l-7 7 7 7",
            "left" => "M15 6l-6 6 6 6",
            "key" => "M21 7a5 5 0 1 1-10 0 5 5 0 1 1 10 0 M12 11l-10 10h5v-3h3v-3l4-4",
            "doc" => "M4 3h16v18H4Z M8 8h8M8 12h8M8 16h4",
            "hash" => "M5 8h16M3 16h16M10 3L6 21M18 3l-4 18",
            "cal" => "M3 5H21V21H3ZM3 10h18M8 3v4M16 3v4",
            "close" => "M5 5l14 14M19 5L5 19",
            "min" => "M4 12h16",
            "max" => "M4 4h16v16H4Z",
            "stop" => "M5 5h14v14H5Z",
            "script" => "M3 4h16M3 9h11M3 14h6M3 19h6M14 12l7 5-7 5Z",
            "run" => "M5 3l15 9-15 9Z",
            "format" => "M3 5h18M3 10h12M3 15h8M13 21l8-8",
            "check" => "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M7 12l3 3 7-7",
            "filter" => "M2 4h20l-8 9v6l-4 2v-8Z",
            "copy" => "M8 8h13v13H8Z M4 16H3V3h13v1",
            "sheet" => "M5 2h10l4 4v16H5ZM14 2v5h5M8 11h8v7H8ZM12 11v7M8 14.5h8",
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
    (
        "sqlite.svg",
        include_bytes!("../../../design/icons/sqlite.svg"),
    ),
    (
        "postgresql.svg",
        include_bytes!("../../../design/icons/postgresql.svg"),
    ),
    (
        "mysql.svg",
        include_bytes!("../../../design/icons/mysql.svg"),
    ),
    (
        "microsoftsqlserver.svg",
        include_bytes!("../../../design/icons/microsoftsqlserver.svg"),
    ),
    (
        "mongodb.svg",
        include_bytes!("../../../design/icons/mongodb.svg"),
    ),
    (
        "mariadb.svg",
        include_bytes!("../../../design/icons/mariadb.svg"),
    ),
    (
        "redis.svg",
        include_bytes!("../../../design/icons/redis.svg"),
    ),
    (
        "clickhouse.svg",
        include_bytes!("../../../design/icons/clickhouse.svg"),
    ),
    (
        "cassandra.svg",
        include_bytes!("../../../design/icons/cassandra.svg"),
    ),
    (
        "duckdb.svg",
        include_bytes!("../../../design/icons/duckdb.svg"),
    ),
];
// The application icon is not a driver logo. Keep it out of the driver id range.
static TITLE: (&str, &[u8]) = ("title.png", include_bytes!("../../../assets/app/title.png"));
const PRESET_LOGOS: &[(&str, &[u8])] = &[
    (
        "cockroachdb.svg",
        include_bytes!("../../../design/icons/cockroachdb.svg"),
    ),
    (
        "redshift.svg",
        include_bytes!("../../../design/icons/redshift.svg"),
    ),
    (
        "greenplum.svg",
        include_bytes!("../../../design/icons/greenplum.svg"),
    ),
    ("tidb.svg", include_bytes!("../../../design/icons/tidb.svg")),
    (
        "scylladb.svg",
        include_bytes!("../../../design/icons/scylladb.svg"),
    ),
    (
        "aurora-mysql.svg",
        include_bytes!("../../../design/icons/aurora-mysql.svg"),
    ),
    (
        "documentdb.svg",
        include_bytes!("../../../design/icons/documentdb.svg"),
    ),
    (
        "singlestore.svg",
        include_bytes!("../../../design/icons/singlestore.svg"),
    ),
    (
        "yugabytedb.svg",
        include_bytes!("../../../design/icons/yugabytedb.svg"),
    ),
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
pub fn preset_logo(slug: &str, side: f32) -> Img {
    let name = PRESET_LOGOS
        .iter()
        .find(|(name, _)| name.strip_suffix(".svg") == Some(slug))
        .map_or(LOGOS[1].0, |(name, _)| *name);
    img(ImageSource::Resource(Resource::Embedded(name.into())))
        .size(px(side))
        .flex_none()
}
#[derive(Copy, Clone)]
pub struct Palette {
    pub light: bool,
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
            light,
            bg: c(0x17191c, 0xfcfdff),
            panel: c(0x1b1e22, 0xf4f8ff),
            bar: c(0x202328, 0xeff4fb),
            line: c(0x34383e, 0xd6dfea),
            text: c(0xeceef1, 0x172538),
            muted: c(0xaab2bc, 0x4b5c72),
            blue: c(0x8ec1ff, 0x0757b3),
            selected: c(0x223d60, 0xd3e7ff),
            hover: c(0x31363d, 0xe0ebfa),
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
            .relative()
            .hover(|s| s.cursor_pointer())
            .active(|s| s.opacity(0.82))
            .child(gpui_component::animation::hover_fill(
                hover.into(),
                px(4.),
                false,
            ))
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
// GPUI clips children to a rectangle, even on a rounded parent. The surfaces
// touching the frame need their own concentric curve inside its 1 px border.
pub const DIALOG_RADIUS: Pixels = px(10.);
pub const DIALOG_INNER: Pixels = px(9.);

pub fn dialog_frame(p: Palette) -> Div {
    col()
        .relative()
        .border_1()
        .border_color(p.line)
        .rounded(DIALOG_RADIUS)
        .overflow_hidden()
        .shadow_lg()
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

// Panels and editor paint their backgrounds exactly once. Applying opacity to
// a container would also fade text, the caret, SVG icons and selected rows.
pub fn panel_tint(color: Rgba, cx: &App) -> Background {
    panel_surface(color, crate::SurfacePrefs::current(cx))
}
pub fn editor_tint(color: Rgba, cx: &App) -> Background {
    editor_surface(color, crate::SurfacePrefs::current(cx))
}
// Menus float directly over code and grid cells, without a modal dimmer.
pub fn popup_tint(color: Rgba, cx: &App) -> Rgba {
    let alpha = crate::SurfacePrefs::current(cx).panel_alpha();
    Rgba {
        a: 1. - (1. - alpha) * 0.22,
        ..color
    }
}
pub fn toolbar_tint(color: Rgba, cx: &App) -> Background {
    let prefs = crate::SurfacePrefs::current(cx);
    if prefs.light && prefs.translucent {
        return surface(
            rgb(0xfafeff),
            rgb(0xf0f6ff),
            (1. + prefs.panel_alpha()) * 0.5,
            160.,
        );
    }
    panel_surface(color, prefs)
}
pub fn panel_surface(color: Rgba, prefs: crate::SurfacePrefs) -> Background {
    let top = if prefs.light { 0xeaf3ff } else { 0x2a394c };
    surface(color, rgb(top), prefs.panel_alpha(), 160.)
}
pub fn editor_surface(color: Rgba, prefs: crate::SurfacePrefs) -> Background {
    let top = if prefs.light { 0xf3f9ff } else { 0x1e2936 };
    surface(color, rgb(top), prefs.editor_alpha(), 130.)
}
fn surface(color: Rgba, tint: Rgba, alpha: f32, angle: f32) -> Background {
    if alpha >= 1. {
        return color.into();
    }
    let lift = ((1. - alpha) * 2.8).min(1.);
    let start = Rgba {
        r: color.r + (tint.r - color.r) * lift,
        g: color.g + (tint.g - color.g) * lift,
        b: color.b + (tint.b - color.b) * lift,
        a: alpha,
    };
    linear_gradient(
        angle,
        linear_color_stop(start, 0.),
        linear_color_stop(Rgba { a: alpha, ..color }, 1.),
    )
}
fn backdrop(prefs: crate::SurfacePrefs) -> WindowBackgroundAppearance {
    if !prefs.translucent && !prefs.editor_translucent {
        WindowBackgroundAppearance::Opaque
    } else if prefs.blur {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Transparent
    }
}
pub fn apply_backdrop(prefs: crate::SurfacePrefs, w: &mut Window, cx: &mut App) {
    motion::set_enabled(prefs.motion, cx);
    w.set_background_appearance(backdrop(prefs));
}

pub fn sql_keyword(light: bool) -> Rgba {
    rgb(if light { 0x184f90 } else { 0xffd18b })
}

// Keep the SQL tokens legible when a light window sits behind the dark editor.
pub fn syntax_colors(s: &mut gpui_component::highlighter::SyntaxColors, light: bool) {
    // The SQL grammar classifies ASC, DESC, NULLS FIRST and DEFAULT as attributes.
    for slot in [&mut s.keyword, &mut s.attribute] {
        *slot = Some(gpui_component::highlighter::ThemeStyle::foreground(
            *slot,
            sql_keyword(light).into(),
        ));
    }
    for (slot, dark, paper) in [
        (&mut s.string, 0xb7e6ac, 0x185732),
        (&mut s.function, 0xb6d9ff, 0x45377f),
        (&mut s.number, 0xb2e9df, 0x0b5858),
        (&mut s.constant, 0xf5c1df, 0x7d2c53),
        (&mut s.boolean, 0xf5c1df, 0x7d2c53),
        (&mut s.type_, 0xc9ceff, 0x503982),
        (&mut s.property, 0xb6d9ff, 0x184f90),
        (&mut s.variable, 0xf5d5b9, 0x753a17),
        (&mut s.comment, 0xb0becb, 0x3c5064),
        (&mut s.operator, 0xe2e7f0, 0x26374a),
    ] {
        let color = rgb(if light { paper } else { dark });
        *slot = Some(gpui_component::highlighter::ThemeStyle::foreground(
            *slot,
            color.into(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{Palette, WindowBackgroundAppearance, backdrop};
    use crate::SurfacePrefs;

    #[test]
    fn every_driver_id_has_its_own_logo() {
        for (id, name) in [(1, "sqlite.svg"), (9, "cassandra.svg"), (10, "duckdb.svg")] {
            assert_eq!(super::LOGOS[id - 1].0, name);
        }
        for (name, bytes) in super::LOGOS {
            assert!(name.ends_with(".svg"), "{name}");
            let svg = std::str::from_utf8(bytes).unwrap();
            assert!(svg.starts_with("<svg") && !svg.contains("script"), "{name}");
        }
        assert_eq!(super::TITLE.0, "title.png");
    }

    #[test]
    fn every_preset_has_a_logo() {
        for (name, bytes) in super::PRESET_LOGOS {
            let svg = std::str::from_utf8(bytes).unwrap();
            assert!(name.ends_with(".svg"), "{name}");
            assert!(svg.starts_with("<svg") && !svg.contains("script"), "{name}");
        }
    }

    #[test]
    fn default_backdrop_keeps_animations_on_every_platform() {
        let prefs = SurfacePrefs::default();
        assert!(prefs.motion);
        if cfg!(target_os = "linux") {
            assert!(!prefs.translucent && !prefs.editor_translucent && !prefs.blur);
            assert_eq!((prefs.panel_alpha(), prefs.editor_alpha()), (1., 1.));
            assert_eq!(backdrop(prefs), WindowBackgroundAppearance::Opaque);
        } else {
            assert!(prefs.translucent && prefs.editor_translucent && prefs.blur);
            assert_eq!(backdrop(prefs), WindowBackgroundAppearance::Blurred);
        }
    }

    #[test]
    fn backdrop_follows_each_surface_and_blur_setting() {
        use WindowBackgroundAppearance::*;
        let mut p = SurfacePrefs::default();
        for panels in [true, false] {
            for editor in [true, false] {
                p.translucent = panels;
                p.editor_translucent = editor;
                assert_eq!(p.panel_alpha() < 1., panels);
                assert_eq!(p.editor_alpha() < 1., editor);
                p.blur = true;
                assert_eq!(backdrop(p), if panels || editor { Blurred } else { Opaque });
                p.blur = false;
                assert_eq!(
                    backdrop(p),
                    if panels || editor {
                        Transparent
                    } else {
                        Opaque
                    }
                );
            }
        }
    }

    #[test]
    fn light_surfaces_remain_light_even_over_black() {
        let mut p = SurfacePrefs {
            translucent: true,
            editor_translucent: true,
            ..Default::default()
        };
        let light = Palette::new(true);
        let mut last = (1., 1.);
        for level in 1..=3 {
            p.translucency = level;
            p.light = false;
            let dark = (p.panel_alpha(), p.editor_alpha());
            p.light = true;
            let alpha = (p.panel_alpha(), p.editor_alpha());
            assert!(alpha.0 > dark.0 && alpha.1 > dark.1);
            assert!(alpha.0 < last.0 && alpha.1 < last.1);
            assert!(alpha.0 < alpha.1);
            assert!(light.panel.r * alpha.0 > 0.82);
            assert!(light.bg.r * alpha.1 > 0.90);
            last = alpha;
        }
    }
}
