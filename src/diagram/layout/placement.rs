use super::{Join, Rect};
use std::cmp::Reverse;
use std::collections::BTreeSet;

const GAP_X: f32 = 96.;
const GAP_Y: f32 = 48.;
const ASPECT: f32 = 1.8;

#[derive(Clone, Copy)]
struct Constraint {
    other: usize,
    local_y: f32,
    remote_y: f32,
}

#[derive(Default)]
struct Vertex {
    // Multiplicity matters for aligning ports, but not for graph depth.
    links: Vec<Constraint>,
    children: Vec<usize>,
    parents: usize,
    layer: usize,
}

struct BoxGroup {
    nodes: Vec<usize>,
    width: f32,
    height: f32,
}

/// Cards are returned in input order. The top-left of their joint bounds
/// is (0, 0), regardless of the viewport, zoom, and any surrounding loops.
pub fn arrange(sizes: &[(f32, f32)], joins: &[Join]) -> Vec<Rect> {
    let n = sizes.len();
    let mut cards = sizes
        .iter()
        .map(|&(w, h)| Rect {
            w,
            h,
            ..Rect::default()
        })
        .collect::<Vec<_>>();
    let mut graph: Vec<Vertex> = (0..n).map(|_| Vertex::default()).collect();
    for &Join {
        from,
        to,
        from_y,
        to_y,
    } in joins
    {
        if from == to || from >= n || to >= n {
            continue;
        }
        graph[to].children.push(from);
        graph[to].links.push(Constraint {
            other: from,
            local_y: to_y,
            remote_y: from_y,
        });
        graph[from].links.push(Constraint {
            other: to,
            local_y: from_y,
            remote_y: to_y,
        });
    }
    for i in 0..n {
        graph[i].children.sort_unstable();
        graph[i].children.dedup();
        for j in 0..graph[i].children.len() {
            let child = graph[i].children[j];
            graph[child].parents += 1;
        }
    }

    let mut seen = vec![false; n];
    let mut groups = Vec::new();
    for root in 0..n {
        if seen[root] {
            continue;
        }
        let mut nodes = vec![root];
        seen[root] = true;
        let mut next = 0;
        while next < nodes.len() {
            for link in &graph[nodes[next]].links {
                if !seen[link.other] {
                    nodes.push(link.other);
                    seen[link.other] = true;
                }
            }
            next += 1;
        }
        let (width, height) = if nodes.len() == 1 {
            sizes[root]
        } else {
            place_component(&nodes, &mut graph, &mut cards)
        };
        groups.push(BoxGroup {
            nodes,
            width,
            height,
        });
    }
    pack(groups, &mut cards);
    cards
}

// Kahn's algorithm with a deterministic fallback for cycles. If the frontier
// has no root, release the node with the fewest unplaced parents and most
// children. Only incoming edges from the remaining cycle can go backwards.
fn layers(nodes: &[usize], graph: &mut [Vertex]) -> Vec<Vec<usize>> {
    let priority = |i, v: &Vertex| (v.parents, Reverse(v.children.len()), i);
    let mut frontier = nodes
        .iter()
        .map(|&i| priority(i, &graph[i]))
        .collect::<BTreeSet<_>>();
    let mut layers = Vec::<Vec<usize>>::new();
    while let Some((_, _, i)) = frontier.pop_first() {
        let rank = graph[i].layer;
        if rank == layers.len() {
            layers.push(Vec::new());
        }
        layers[rank].push(i);
        for j in 0..graph[i].children.len() {
            let child = graph[i].children[j];
            let v = &mut graph[child];
            if frontier.remove(&priority(child, v)) {
                v.parents -= 1;
                v.layer = v.layer.max(rank + 1);
                frontier.insert(priority(child, v));
            }
        }
    }
    layers
}

fn height(ids: &[usize], cards: &[Rect]) -> f32 {
    ids.iter().map(|&i| cards[i].h + GAP_Y).sum::<f32>() - GAP_Y
}

fn width(ids: &[usize], cards: &[Rect]) -> f32 {
    ids.iter().map(|&i| cards[i].w).fold(0., f32::max)
}

fn place_component(nodes: &[usize], graph: &mut [Vertex], cards: &mut [Rect]) -> (f32, f32) {
    let area = nodes
        .iter()
        .map(|&i| (cards[i].w + GAP_X) * (cards[i].h + GAP_Y))
        .sum::<f32>();
    let target_height = (area / ASPECT).sqrt().max(800.);
    let mut lanes = Vec::new();
    // A large fan-out should not produce a column taller than the entire graph.
    for layer in layers(nodes, graph) {
        let count = (height(&layer, cards) / target_height).round().max(1.) as usize;
        let per_lane = layer.len().div_ceil(count);
        for chunk in layer.chunks(per_lane) {
            for &i in chunk {
                graph[i].layer = lanes.len();
            }
            lanes.push(chunk.to_vec());
        }
    }
    let w = lanes
        .iter()
        .map(|ids| width(ids, cards) + GAP_X)
        .sum::<f32>()
        - GAP_X;
    let h = lanes
        .iter()
        .map(|ids| height(ids, cards))
        .fold(0., f32::max);
    // Include the band gap, plus room for port alignment on long chains.
    // A compact four-lane chain can already fit in two legible rows.
    let band_height = h + if lanes.len() < 8 { 2. } else { 4. } * GAP_Y;
    let bands =
        ((w / (band_height * ASPECT)).sqrt().round() as usize).clamp(1, (lanes.len() / 2).max(1));
    let per_band = lanes.len().div_ceil(bands);
    let (mut widest, mut top) = (0_f32, 0.);
    for (band, columns) in lanes.chunks_mut(per_band).enumerate() {
        let max_height = columns
            .iter()
            .map(|ids| height(ids, cards))
            .fold(0., f32::max);
        let mut x = 0.;
        for ids in columns.iter() {
            let span = width(ids, cards);
            let mut y = (max_height - height(ids, cards)) / 2.;
            for &i in ids {
                cards[i].x = x + (span - cards[i].w) / 2.;
                cards[i].y = y;
                y += cards[i].h + GAP_Y;
            }
            x += span + GAP_X;
        }
        let first = band * per_band;
        let after = first + columns.len();
        // Alternate incoming and outgoing sweeps. Align actual column ports,
        // not card centers. Some slack allows a perfectly straight short chain.
        for _ in 0..3 {
            for (j, ids) in columns.iter_mut().enumerate() {
                align(ids, first..first + j, max_height, graph, cards);
            }
            for (j, ids) in columns.iter_mut().enumerate().rev() {
                align(ids, first + j + 1..after, max_height, graph, cards);
            }
        }
        let min_y = columns
            .iter()
            .map(|ids| cards[ids[0]].y)
            .fold(f32::INFINITY, f32::min);
        let mut bottom = top;
        for &i in columns.iter().flatten() {
            // Keep the end of one band next to the start of the next one.
            if band % 2 == 1 {
                cards[i].x = x - GAP_X - cards[i].x - cards[i].w;
            }
            cards[i].y += top - min_y;
            bottom = bottom.max(cards[i].y + cards[i].h);
        }
        widest = widest.max(x - GAP_X);
        top = bottom + 2. * GAP_Y;
    }
    (widest, top - 2. * GAP_Y)
}

// Least-squares projection onto nonoverlapping positions. Subtracting the
// cumulative card heights turns the spacing constraints into a monotone
// sequence, solvable by pooling adjacent violators in linear time.
fn align(
    ids: &mut [usize],
    neighbors: std::ops::Range<usize>,
    max_height: f32,
    graph: &[Vertex],
    cards: &mut [Rect],
) {
    if neighbors.is_empty() {
        return;
    }
    let mut targets = Vec::with_capacity(ids.len());
    for &i in ids.iter() {
        let (mut key, mut y, mut weight) = (0., 0., 0.);
        for link in &graph[i].links {
            if neighbors.contains(&graph[link.other].layer) {
                let port = cards[link.other].y + link.remote_y;
                key += port;
                y += port - link.local_y;
                weight += 1.;
            }
        }
        if weight == 0. {
            targets.push((cards[i].y + cards[i].h / 2., i, cards[i].y, 1.));
        } else {
            targets.push((key / weight, i, y / weight, weight));
        }
    }
    targets.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut blocks: Vec<(usize, f32, f32)> = Vec::with_capacity(ids.len());
    let mut offset = 0.;
    for (pos, (_, i, y, weight)) in targets.into_iter().enumerate() {
        ids[pos] = i;
        let mut block = (pos, (y - offset) * weight, weight);
        while let Some(&(start, sum, n)) = blocks.last() {
            if sum / n <= block.1 / block.2 {
                break;
            }
            blocks.pop();
            block = (start, sum + block.1, n + block.2);
        }
        blocks.push(block);
        offset += cards[i].h + GAP_Y;
    }
    let extra = (max_height + GAP_Y - offset).max(0.);
    let mut end = ids.len();
    while let Some((start, sum, n)) = blocks.pop() {
        let shift = (sum / n).clamp(-96., extra + 96.);
        for &i in ids[start..end].iter().rev() {
            offset -= cards[i].h + GAP_Y;
            cards[i].y = shift + offset;
        }
        end = start;
    }
}

// Connected components are rigid boxes. Put unrelated tables on their own
// shelves and center a short last shelf under the main component.
fn pack(mut groups: Vec<BoxGroup>, cards: &mut [Rect]) {
    if groups.is_empty() {
        return;
    }
    groups.sort_by(|a, b| {
        (a.nodes.len() == 1)
            .cmp(&(b.nodes.len() == 1))
            .then_with(|| b.height.total_cmp(&a.height))
    });
    let area = groups
        .iter()
        .map(|g| (g.width + GAP_X) * (g.height + GAP_Y))
        .sum::<f32>();
    let largest = groups.iter().map(|g| g.width).fold(0., f32::max);
    let target = (area * ASPECT).sqrt().max(largest);
    let mut rows = Vec::new();
    let (mut start, mut w, mut h) = (0, 0_f32, 0_f32);
    let mut widest = 0_f32;
    for (i, g) in groups.iter().enumerate() {
        if i > start
            && (w + GAP_X + 0.75 * g.width > target
                || (g.nodes.len() == 1 && groups[i - 1].nodes.len() > 1))
        {
            rows.push((start..i, w, h));
            widest = widest.max(w);
            (start, w, h) = (i, 0., 0.);
        }
        w += if i > start { GAP_X } else { 0. };
        w += g.width;
        h = h.max(g.height);
    }
    widest = widest.max(w);
    rows.push((start..groups.len(), w, h));
    let mut y = 0.;
    for (range, width, height) in rows {
        let mut x = (widest - width) / 2.;
        for g in &groups[range] {
            for &node in &g.nodes {
                cards[node].x += x;
                cards[node].y += y + (height - g.height) / 2.;
            }
            x += g.width + GAP_X;
        }
        y += height + GAP_Y;
    }
}
