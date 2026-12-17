use super::{Join, Pt, Rect};
use std::collections::BTreeMap;

#[path = "mesh.rs"]
mod mesh;

const CLEARANCE: f32 = 12.;
const STEM: f32 = 22.;
const PITCH: f32 = 10.;

#[derive(Clone, Copy, Debug)]
struct Wall {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

#[derive(Clone, Copy)]
struct Port {
    edge: Pt,
    side: f32,
    // Legal x coordinates for the first bend along this port's horizontal ray.
    lo: f32,
    hi: f32,
}

impl Port {
    fn open(self) -> bool {
        self.lo <= self.hi
    }

    fn bend(self, reach: f32) -> Pt {
        (
            (self.edge.0 + self.side * reach).clamp(self.lo, self.hi),
            self.edge.1,
        )
    }
}

fn ports(cards: &[Rect], i: usize, offset: f32) -> [Port; 2] {
    let c = cards[i];
    let (left, right, y) = (c.x, c.x + c.w, c.y + offset);
    let mut near_left = f32::NEG_INFINITY;
    let mut near_right = f32::INFINITY;
    for (j, other) in cards.iter().enumerate() {
        if i == j || y <= other.y - CLEARANCE || y >= other.y + other.h + CLEARANCE {
            continue;
        }
        if other.x < left {
            near_left = near_left.max(other.x + other.w + CLEARANCE);
        }
        if other.x + other.w > right {
            near_right = near_right.min(other.x - CLEARANCE);
        }
    }
    [
        Port {
            edge: (right, y),
            side: 1.,
            lo: right + STEM,
            hi: near_right,
        },
        Port {
            edge: (left, y),
            side: -1.,
            lo: near_left,
            hi: left - STEM,
        },
    ]
}

// Parallel constraints and the two directions of a cycle share a corridor.
// Rank them in input order so the assignment is stable while dragging cards.
#[derive(Clone, Copy, Default)]
struct Bundle {
    count: usize,
    next: usize,
}
impl Bundle {
    fn take(&mut self) -> (f32, usize) {
        let rank = self.next;
        self.next += 1;
        (rank as f32 - (self.count - 1) as f32 / 2., rank)
    }
}

/// One polyline per join, in exactly the caller's order. Each endpoint reserves
/// a horizontal run for the relationship notation. Stale indices yield an empty
/// polyline instead of shifting the following relationships.
pub fn route(nodes: &[Rect], joins: &[Join]) -> Vec<Vec<Pt>> {
    let mut walls = nodes
        .iter()
        .map(|r| Wall {
            left: r.x - CLEARANCE,
            right: r.x + r.w + CLEARANCE,
            top: r.y - CLEARANCE,
            bottom: r.y + r.h + CLEARANCE,
        })
        .collect::<Vec<_>>();
    walls.sort_by(|a, b| a.left.total_cmp(&b.left));
    let mut bundles = BTreeMap::<_, Bundle>::new();
    let mut repeats = BTreeMap::<_, Bundle>::new();
    let pair = |j: &Join| (j.from.min(j.to), j.from.max(j.to));
    let endpoints = |j: &Join| {
        let a = (j.from, j.from_y.to_bits());
        let b = (j.to, j.to_y.to_bits());
        (a.min(b), a.max(b))
    };
    for j in joins {
        bundles.entry(pair(j)).or_default().count += 1;
        repeats.entry(endpoints(j)).or_default().count += 1;
    }

    let mut mesh = None;
    let mut tracks = Tracks::default();
    let mut paths = Vec::with_capacity(joins.len());
    for j in joins {
        if j.from >= nodes.len() || j.to >= nodes.len() {
            paths.push(Vec::new());
            continue;
        }
        let (offset, rank) = bundles.get_mut(&pair(j)).unwrap().take();
        let (repeat, _) = repeats.get_mut(&endpoints(j)).unwrap().take();
        let start = ports(nodes, j.from, j.from_y);
        let end = ports(nodes, j.to, j.to_y);
        let loopback = j.from == j.to && j.from_y == j.to_y;
        let path = if let Some(direct) = tracks.direct(&walls, &start, &end, offset, rank, repeat) {
            direct
        } else {
            // Build the free-space graph at most once per frame, and only if a
            // connector actually needs to go around another card.
            let mesh = mesh.get_or_insert_with(|| mesh::Mesh::new(&walls));
            mesh.find(start, end, loopback, offset)
                .unwrap_or_else(|| overlapping(start, end))
        };
        tracks.record(&path);
        paths.push(path);
    }
    paths
}

#[derive(Default)]
struct Tracks {
    vertical: Vec<(f32, f32, f32)>,
}
impl Tracks {
    fn record(&mut self, line: &[Pt]) {
        for s in line.windows(2) {
            if s[0].0 == s[1].0 {
                self.vertical
                    .push((s[0].0, s[0].1.min(s[1].1), s[0].1.max(s[1].1)));
            }
        }
    }

    fn direct(
        &self,
        walls: &[Wall],
        start: &[Port; 2],
        end: &[Port; 2],
        offset: f32,
        rank: usize,
        repeat: f32,
    ) -> Option<Vec<Pt>> {
        let y1 = start[0].edge.1;
        let y2 = end[0].edge.1;
        let (top, bottom) = (y1.min(y2), y1.max(y2));
        let mut best = f32::INFINITY;
        let mut line = None;
        for &a in start {
            for &b in end {
                let (lo, hi) = (a.lo.max(b.lo), a.hi.min(b.hi));
                if lo > hi {
                    continue;
                }
                if y1 == y2 {
                    if a.side == b.side {
                        continue;
                    }
                    if repeat != 0. {
                        let p = a.bend(STEM);
                        let q = b.bend(STEM);
                        let via = y1 + repeat * (PITCH * 2.);
                        let left = p.0.min(q.0);
                        let right = p.0.max(q.0);
                        if right > left
                            && !walls.iter().any(|w| {
                                left < w.right
                                    && right > w.left
                                    && y1.min(via) < w.bottom
                                    && y1.max(via) > w.top
                            })
                        {
                            return Some(vec![a.edge, p, (p.0, via), (q.0, via), q, b.edge]);
                        }
                    }
                    return Some(vec![a.edge, b.edge]);
                }
                let ideal = if a.side == b.side {
                    let outer = if a.side > 0. { lo } else { hi };
                    outer + a.side * (10. + rank as f32 * PITCH)
                } else {
                    (a.edge.0 + b.edge.0) / 2. + offset * PITCH
                };
                let mut consider = |low: f32, high: f32| {
                    let candidate = ideal.clamp(low, high);
                    let length = (a.edge.0 - candidate).abs() + (b.edge.0 - candidate).abs();
                    if length >= best {
                        return;
                    }
                    for delta in [
                        0.,
                        PITCH,
                        -PITCH,
                        2. * PITCH,
                        -2. * PITCH,
                        3. * PITCH,
                        -3. * PITCH,
                    ] {
                        let x = candidate + delta;
                        if x < low || x > high {
                            continue;
                        }
                        let mut cost =
                            (a.edge.0 - x).abs() + (b.edge.0 - x).abs() + (x - ideal).abs() * 0.6;
                        if cost >= best {
                            continue;
                        }
                        let busy = self
                            .vertical
                            .iter()
                            .any(|&(u, t, b)| (u - x).abs() < PITCH - 0.1 && top < b && bottom > t);
                        if busy {
                            cost += 45.;
                        }
                        if cost < best {
                            best = cost;
                            line = Some((a.edge, x, b.edge));
                        }
                        if !busy {
                            break;
                        }
                    }
                };
                // Subtract the projections of obstacles between the two rows.
                // No grid search is necessary for a straight or two-bend edge.
                let mut x = lo;
                for wall in walls {
                    if wall.left > hi || x > hi {
                        break;
                    }
                    if wall.right <= x || top >= wall.bottom || bottom <= wall.top {
                        continue;
                    }
                    if wall.left >= x {
                        consider(x, wall.left);
                    }
                    x = wall.right;
                }
                if x <= hi {
                    consider(x, hi);
                }
            }
        }
        line.map(|(a, x, b)| vec![a, (x, y1), (x, y2), b])
    }
}

// While dragging, both exits can temporarily lie inside overlapping cards.
// Keep a readable, finite line with correct endpoints even in this case.
fn overlapping(start: [Port; 2], end: [Port; 2]) -> Vec<Pt> {
    let side =
        usize::from((!start[0].open() || !end[0].open()) && start[1].open() && end[1].open());
    let sign = start[side].side;
    let (a, b) = (start[side].edge, end[side].edge);
    let x = if sign > 0. {
        a.0.max(b.0) + STEM + PITCH
    } else {
        a.0.min(b.0) - STEM - PITCH
    };
    if a.1 == b.1 {
        vec![
            a,
            (x, a.1),
            (x, a.1 - PITCH * 2.),
            (x + sign * PITCH * 2., a.1 - PITCH * 2.),
            (x + sign * PITCH * 2., a.1),
            b,
        ]
    } else {
        vec![a, (x, a.1), (x, b.1), b]
    }
}
