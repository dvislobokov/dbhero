use super::*;

fn join(from: usize, to: usize, from_y: f32, to_y: f32) -> Join {
    Join {
        from,
        to,
        from_y,
        to_y,
    }
}

fn check_cards(sizes: &[(f32, f32)], cards: &[Rect]) {
    assert_eq!(cards.len(), sizes.len());
    for (i, &r) in cards.iter().enumerate() {
        assert_eq!((r.w, r.h), sizes[i]);
        assert!(r.x >= -0.01 && r.y >= -0.01 && r.x.is_finite() && r.y.is_finite());
        for s in &cards[..i] {
            assert!(
                r.x + r.w + 80. <= s.x
                    || s.x + s.w + 80. <= r.x
                    || r.y + r.h + 42. <= s.y
                    || s.y + s.h + 42. <= r.y,
                "overlapping or crowded cards {r:?} and {s:?}"
            );
        }
    }
}

fn check_line(cards: &[Rect], j: Join, line: &[Pt]) {
    assert!(line.len() >= 2, "missing line for {j:?}");
    let n = line.len();
    for (card, y, a, b) in [
        (cards[j.from], j.from_y, line[0], line[1]),
        (cards[j.to], j.to_y, line[n - 1], line[n - 2]),
    ] {
        assert!(
            a.1 == card.y + y
                && a.1 == b.1
                && ((a.0 == card.x && b.0 <= a.0 - 18.)
                    || (a.0 == card.x + card.w && b.0 >= a.0 + 18.)),
            "wrong port or short stem {card:?} {j:?} {line:?}"
        );
    }
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(
            (a.0 == b.0) ^ (a.1 == b.1),
            "degenerate or non-orthogonal segment {j:?} {line:?}"
        );
        for card in cards {
            assert!(
                a.0.max(b.0) <= card.x
                    || a.0.min(b.0) >= card.x + card.w
                    || a.1.max(b.1) <= card.y
                    || a.1.min(b.1) >= card.y + card.h,
                "hit {card:?} on {j:?} {line:?}"
            );
        }
    }
}

fn check_paths(nodes: &[Rect], joins: &[Join]) -> Vec<Vec<Pt>> {
    let paths = route(nodes, joins);
    assert_eq!(paths.len(), joins.len());
    for (&j, line) in joins.iter().zip(&paths) {
        check_line(nodes, j, line);
    }
    paths
}

#[test]
fn empty_graph_and_stale_join() {
    assert!(arrange(&[], &[]).is_empty());
    assert!(route(&[], &[]).is_empty());
    let joins = [join(3, 0, 20., 40.), join(0, 0, 30., 50.)];
    let cards = arrange(&[(230., 130.)], &joins);
    let paths = route(&cards, &joins);
    assert_eq!(paths.len(), 2);
    assert!(paths[0].is_empty());
    check_line(&cards, joins[1], &paths[1]);
}

#[test]
fn demo_aligns_foreign_key_rows_and_separates_audit() {
    let sizes = [(240., 115.), (240., 115.), (300., 235.), (260., 145.)];
    let joins = [join(3, 2, 88., 62.), join(2, 1, 132., 62.)];
    let cards = arrange(&sizes, &joins);
    check_cards(&sizes, &cards);
    assert!(cards[1].x < cards[2].x && cards[2].x < cards[3].x);
    assert!(cards[0].y > cards[2].y + cards[2].h);
    assert!(check_paths(&cards, &joins).iter().all(|l| l.len() == 2));
}

#[test]
fn four_table_chain_folds_toward_the_referenced_table() {
    let sizes = [(238., 104.), (238., 204.), (238., 129.), (238., 154.)];
    let joins = [
        join(1, 0, 136., 62.),
        join(2, 1, 87., 62.),
        join(3, 2, 87., 62.),
    ];
    let cards = arrange(&sizes, &joins);
    check_cards(&sizes, &cards);
    check_paths(&cards, &joins);
    assert!(cards[0].x < cards[1].x && cards[2].x > cards[3].x);
    assert!(cards[2].y > cards[1].y + cards[1].h);
    assert_eq!(cards[1].x, cards[2].x);
}

#[test]
fn cycles_parallel_keys_and_self_references_have_distinct_paths() {
    let sizes = [(270., 160.); 4];
    let joins = [
        join(1, 0, 76., 76.),
        join(1, 0, 76., 76.),
        join(0, 1, 76., 76.),
        join(1, 0, 95., 105.),
        join(1, 0, 119., 129.),
        join(2, 1, 57., 89.),
        join(0, 2, 60., 113.),
        join(3, 3, 95., 95.),
        join(3, 3, 50., 121.),
    ];
    let cards = arrange(&sizes, &joins);
    check_cards(&sizes, &cards);
    let mut paths = check_paths(&cards, &joins);
    assert_eq!(cards, arrange(&sizes, &joins));
    assert_eq!(paths, route(&cards, &joins));
    paths[2].reverse();
    assert_ne!(paths[0], paths[1]);
    assert_ne!(paths[0], paths[2]);
    assert_ne!(paths[1], paths[2]);
}

#[test]
fn manual_positions_allow_distant_and_staggered_obstacles() {
    let cards = [
        (0., 0., 180.),
        (390., -240., 440.),
        (780., -40., 530.),
        (1190., -210., 490.),
        (1620., 5., 190.),
    ]
    .map(|(x, y, h)| Rect { x, y, w: 280., h });
    let joins = [
        join(0, 4, 91., 66.),
        join(4, 0, 57., 58.),
        join(2, 0, 57., 120.),
        join(3, 3, 80., 80.),
    ];
    let paths = check_paths(&cards, &joins);
    assert!(paths[0].len() > 4);
}

#[test]
fn same_row_loop_uses_the_unobstructed_side() {
    let cards = [0., 265.].map(|x| Rect {
        x,
        y: 0.,
        w: 240.,
        h: 160.,
    });
    check_paths(&cards, &[join(0, 0, 66., 66.), join(1, 1, 66., 66.)]);
}

struct Seed(u32);
impl Seed {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 as u64 * n as u64) >> 32) as usize
    }
    fn graph(&mut self, n: usize, m: usize) -> (Vec<(f32, f32)>, Vec<Join>) {
        let sizes = (0..n)
            .map(|_| (240. + self.next(120) as f32, 115. + self.next(345) as f32))
            .collect::<Vec<_>>();
        let mut edges = Vec::new();
        for i in 1..=m {
            let from = if i < n { i } else { 1 + self.next(n - 1) };
            let to = self.next(from);
            let mut y = |index: usize| 42. + self.next(sizes[index].1 as usize - 52) as f32;
            edges.push(join(from, to, y(from), y(to)));
        }
        (sizes, edges)
    }
}

#[test]
fn large_nested_catalog() {
    let (sizes, edges) = Seed(123).graph(120, 400);
    let cards = arrange(&sizes, &edges);
    check_cards(&sizes, &cards);
    check_paths(&cards, &edges);
}

#[test]
fn chains_fans_and_unrelated_tables_fit_multiple_rows_and_columns() {
    let sizes = [(275., 177.); 120];
    for joins in [
        vec![],
        (1..120).map(|i| join(i, i - 1, 70., 92.)).collect(),
        (1..120).map(|i| join(i, 0, 70., 61.)).collect(),
    ] {
        let cards = arrange(&sizes, &joins);
        check_cards(&sizes, &cards);
        check_paths(&cards, &joins);
        let width = cards.iter().map(|c| c.x + c.w).fold(0., f32::max);
        let height = cards.iter().map(|c| c.y + c.h).fold(0., f32::max);
        assert!(width > height && width < height * 4., "{width}×{height}");
    }
}

#[test]
fn tight_gaps_preserve_both_port_stems() {
    for gap in [34.5, 37.2, 39., 41., 50., 60., 70.] {
        let nodes = [
            Rect {
                x: 0.,
                y: 77.,
                w: 240.,
                h: 160.,
            },
            Rect {
                x: 240. + gap,
                y: 66.,
                w: 288.,
                h: 170.,
            },
        ];
        check_paths(&nodes, &[join(0, 1, 55., 83.), join(1, 0, 66., 55.)]);
    }
}

#[test]
fn dragging_with_fractional_offsets_preserves_endpoints_and_clearance() {
    // Includes both a narrow turn next to the destination and an alternate
    // path that switches the source side while the route is being computed.
    for seed in [2, 3] {
        let mut rng = Seed(seed);
        let mut cards: Vec<Rect> = Vec::new();
        for _ in 0..300 {
            let r = Rect {
                x: rng.next(320000) as f32 / 100. - 1600.,
                y: rng.next(310000) as f32 / 100. - 1550.,
                w: 240. + rng.next(121) as f32,
                h: 115. + rng.next(345) as f32,
            };
            if cards.iter().all(|s| {
                r.x + r.w + 35. <= s.x
                    || s.x + s.w + 35. <= r.x
                    || r.y + r.h + 26. <= s.y
                    || s.y + s.h + 26. <= r.y
            }) {
                cards.push(r);
            }
        }
        let edges = (0..160)
            .map(|_| join(rng.next(cards.len()), rng.next(cards.len()), 52., 61.))
            .collect::<Vec<_>>();
        check_paths(&cards, &edges);
    }
}
