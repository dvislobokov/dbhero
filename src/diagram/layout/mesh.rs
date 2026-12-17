//! For blocked connectors, decompose free space into vertical strips. Each
//! free interval in a strip is a rectangular room. Neighboring rooms share
//! a vertical opening. This keeps empty space cheap, regardless of scale.
use super::{Port, Pt, STEM, Wall};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Copy, Default)]
struct Door {
    next: usize,
    x: f32,
    top: f32,
    bottom: f32,
}

struct Room {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    doors: Vec<Door>,
}

#[derive(Clone, Copy)]
struct Step {
    cost: f32,
    at: Pt,
    prior: usize,
    via: Door,
    start: usize,
}

const EMPTY: Step = Step {
    cost: f32::INFINITY,
    at: (0., 0.),
    prior: usize::MAX,
    via: Door {
        next: 0,
        x: 0.,
        top: 0.,
        bottom: 0.,
    },
    start: 0,
};

pub(super) struct Mesh {
    rooms: Vec<Room>,
    steps: Vec<Step>,
    queue: BinaryHeap<Reverse<(u32, Reverse<u32>, usize)>>,
}

impl Mesh {
    pub fn new(walls: &[Wall]) -> Self {
        let mut cuts: Vec<_> = walls.iter().flat_map(|w| [w.left, w.right]).collect();
        cuts.sort_by(f32::total_cmp);
        cuts.dedup();
        cuts.insert(0, cuts[0] - 96.);
        cuts.push(cuts.last().unwrap() + 96.);
        let ceiling = walls.iter().map(|w| w.top).fold(f32::INFINITY, f32::min) - 96.;
        let floor = walls
            .iter()
            .map(|w| w.bottom)
            .fold(f32::NEG_INFINITY, f32::max)
            + 96.;
        let mut sorted = walls.to_vec();
        sorted.sort_by(|a, b| a.top.total_cmp(&b.top));

        let mut rooms: Vec<Room> = Vec::new();
        let mut previous: Vec<usize> = Vec::new();
        let mut current = Vec::new();
        for pair in cuts.windows(2) {
            let (left, right) = (pair[0], pair[1]);
            let mut first = 0;
            current.clear();
            let mut add = |top, bottom| {
                while first < previous.len() && rooms[previous[first]].bottom <= top {
                    first += 1;
                }
                // Do not subdivide a free room when an unrelated obstacle
                // starts or ends elsewhere in the strip.
                if let Some(&id) = previous.get(first)
                    && rooms[id].top == top
                    && rooms[id].bottom == bottom
                {
                    rooms[id].right = right;
                    current.push(id);
                    return;
                }
                let id = rooms.len();
                let mut room = Room {
                    left,
                    right,
                    top,
                    bottom,
                    doors: Vec::new(),
                };
                for &adjacent in &previous[first..] {
                    let before = &mut rooms[adjacent];
                    if before.top >= bottom {
                        break;
                    }
                    let opening = Door {
                        next: id,
                        x: left,
                        top: top.max(before.top),
                        bottom: bottom.min(before.bottom),
                    };
                    before.doors.push(opening);
                    room.doors.push(Door {
                        next: adjacent,
                        ..opening
                    });
                }
                rooms.push(room);
                current.push(id);
            };
            let mut y = ceiling;
            for w in &sorted {
                if w.right <= left || w.left >= right {
                    continue;
                }
                if y < w.top {
                    add(y, w.top);
                }
                y = y.max(w.bottom);
            }
            add(y, floor);
            std::mem::swap(&mut previous, &mut current);
        }
        Self {
            steps: vec![EMPTY; rooms.len()],
            rooms,
            queue: BinaryHeap::new(),
        }
    }

    fn room(&self, p: Pt) -> Option<usize> {
        self.rooms
            .iter()
            .position(|r| r.left <= p.0 && p.0 <= r.right && r.top <= p.1 && p.1 <= r.bottom)
    }

    // One A* search considers both sides of each card. Priorities are
    // nonnegative finite costs quantized to eighths of a diagram unit.
    pub fn find(
        &mut self,
        start: [Port; 2],
        end: [Port; 2],
        loopback: bool,
        offset: f32,
    ) -> Option<Vec<Pt>> {
        let anchor = |p: Port| p.bend((30. + offset * 8.).clamp(STEM, 60.));
        let goals = end.map(|p| {
            if p.open() && (!loopback || p.side < 0.) {
                self.room(anchor(p))
            } else {
                None
            }
        });
        if goals == [None, None] {
            return None;
        }
        let distance = |a: Pt, b: Pt| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let target = end.map(|p| {
            if p.open() && (!loopback || p.side < 0.) {
                let x = anchor(p).0;
                (x, (x - p.edge.0).abs())
            } else {
                (0., f32::INFINITY)
            }
        });
        let remaining = |p: Pt| {
            ((p.0 - target[0].0).abs() + target[0].1).min((p.0 - target[1].0).abs() + target[1].1)
                + (p.1 - end[0].edge.1).abs()
        };
        let estimate = |cost: f32, at: Pt| ((cost + remaining(at)) * 8.) as u32;
        self.steps.fill(EMPTY);
        self.queue.clear();
        for (i, &p) in start.iter().enumerate() {
            if !p.open() || (loopback && i != 0) {
                continue;
            }
            let at = anchor(p);
            if let Some(room) = self.room(at) {
                let cost = distance(p.edge, at);
                self.steps[room] = Step {
                    cost,
                    at,
                    start: i,
                    ..EMPTY
                };
                self.queue.push(Reverse((
                    estimate(cost, at),
                    Reverse((cost * 8.) as u32),
                    room,
                )));
            }
        }
        let mut best = f32::INFINITY;
        let mut goal = None;
        while let Some(Reverse((score, Reverse(spent), room))) = self.queue.pop() {
            if score >= (best * 8.) as u32 {
                break;
            }
            let step = self.steps[room];
            if spent != (step.cost * 8.) as u32 {
                continue;
            }
            if goals[0] == Some(room) || goals[1] == Some(room) {
                let i = usize::from(goals[1] == Some(room));
                let cost = step.cost
                    + (step.at.0 - target[i].0).abs()
                    + target[i].1
                    + (step.at.1 - end[i].edge.1).abs();
                if cost < best {
                    best = cost;
                    goal = Some((room, end[i]));
                }
            }
            for &via in &self.rooms[room].doors {
                let at = (via.x, step.at.1.clamp(via.top, via.bottom));
                let cost =
                    step.cost + distance(step.at, at) + if at.1 != step.at.1 { 12. } else { 0. };
                if cost < self.steps[via.next].cost {
                    self.steps[via.next] = Step {
                        cost,
                        at,
                        prior: room,
                        via,
                        start: step.start,
                    };
                    self.queue.push(Reverse((
                        estimate(cost, at),
                        Reverse((cost * 8.) as u32),
                        via.next,
                    )));
                }
            }
        }

        let (mut room, target) = goal?;
        let mut doors = Vec::new();
        while self.steps[room].prior != usize::MAX {
            doors.push(self.steps[room].via);
            room = self.steps[room].prior;
        }
        // A shorter path to an earlier room may have changed the starting
        // side since the goal was queued. Use the actual root of the path.
        let source = start[self.steps[room].start];
        doors.reverse();
        Some(self.trace(
            &doors,
            source,
            target,
            anchor(source).0,
            anchor(target).0,
            offset,
        ))
    }

    // Combine all consecutive openings with a common y interval. Turn only
    // when the next opening cannot be reached by the same horizontal line.
    fn trace(&self, doors: &[Door], a: Port, b: Port, ax: f32, bx: f32, offset: f32) -> Vec<Pt> {
        // In a narrow passage the two reserved stems can overlap. Cross
        // between their parallel sections instead of shortening either one.
        if doors.is_empty() && a.edge.1 != b.edge.1 && ax != bx {
            let y = (a.edge.1 + b.edge.1) / 2.;
            return vec![
                a.edge,
                (ax, a.edge.1),
                (ax, y),
                (bx, y),
                (bx, b.edge.1),
                b.edge,
            ];
        }
        let mut line = vec![a.edge];
        let mut y = a.edge.1;
        let mut i = 0;
        while i < doors.len() {
            let (mut top, mut bottom) = (doors[i].top, doors[i].bottom);
            let mut next = i + 1;
            while let Some(d) = doors.get(next) {
                if d.top >= bottom || d.bottom <= top {
                    break;
                }
                top = top.max(d.top);
                bottom = bottom.min(d.bottom);
                next += 1;
            }
            let x = if i == 0 {
                ax
            } else {
                let r = &self.rooms[doors[i - 1].next];
                let mid = (r.left + r.right) / 2.;
                (mid + offset * 8.).clamp(r.left, r.right)
            };
            let last = next == doors.len();
            let keep_start =
                y >= top && y <= bottom && (i != 0 || (doors[i].x - ax) * a.side >= 0.);
            let keep_end = last
                && b.edge.1 >= top
                && b.edge.1 <= bottom
                && (doors[next - 1].x - bx) * b.side >= 0.;
            let mut lane = if keep_start {
                y
            } else if keep_end {
                b.edge.1
            } else {
                let target = if last { b.edge.1 } else { doors[next].top };
                let mid = (top + bottom) / 2.;
                let center = target.clamp((top + 12.).min(mid), (bottom - 12.).max(mid));
                (center + offset * 7.).clamp(top, bottom)
            };
            // A doorway between a reserved stem and its card can force a
            // turn back towards the card. Route that turn on a different row.
            let short = |level: f32| {
                (i == 0 && level == a.edge.1 && (doors[i].x - ax) * a.side < 0.)
                    || (last && level == b.edge.1 && (doors[next - 1].x - bx) * b.side < 0.)
            };
            if short(lane) {
                let toward = if lane > (top + bottom) / 2. {
                    top
                } else {
                    bottom
                };
                let delta = (toward - lane).clamp(-12., 12.);
                lane += if short(lane + delta) {
                    delta / 2.
                } else {
                    delta
                };
            }
            if lane != y {
                line.push((x, y));
                line.push((x, lane));
                y = lane;
            }
            i = next;
        }
        if y != b.edge.1 {
            line.push((bx, y));
            line.push((bx, b.edge.1));
        }
        line.push(b.edge);
        line
    }
}
