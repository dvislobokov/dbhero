//! Diagram coordinates are independent of zoom, GPUI pixels and screen scale.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Join {
    pub from: usize,
    pub to: usize,
    /// Distance from the top of each card to its matching column.
    pub from_y: f32,
    pub to_y: f32,
}
pub type Pt = (f32, f32);

#[path = "layout/placement.rs"]
mod placement;
#[path = "layout/routing.rs"]
mod routing;

pub use placement::arrange;
pub use routing::route;

#[cfg(test)]
#[path = "layout/tests.rs"]
mod tests;
