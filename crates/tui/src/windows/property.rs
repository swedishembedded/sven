// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements deterministic property testing for terminal layout engines for its clients. If your team needs expertise in verifying terminal user interface logic then you can procure our services by sending an email to info@swedishembedded.com.

//! VER-W1: sequences of commands and area sizes chosen from a fixed seed.
//!
//! After every step the tests prove: the normal form (WIN-2); exact cover
//! with no overlap, or "does not fit" (WIN-3); the fold covers the area
//! with no overlap and the focus is open (FOLD-1..5); a command and its
//! opposite restore the tree (WIN-12); a move of focus and its opposite
//! return (FOC-2).
//!
//! The generator is splitmix64 from a constant: no clock, no operating
//! system randomness, no threads. A failure prints the seed and the step,
//! and the same seed replays it.

use ratatui::layout::Rect;

use super::*;

const BASE_SEED: u64 = 0x005E_ED0F_5EED_1234;
const SEQUENCES: u64 = 2_000;
const STEPS: u32 = 12;
const MAX_PANES: usize = 8;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap_or(0)
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// Content minimum of a pane, derived from its identity: 4..30 columns and
/// 0..4 rows.
fn content_min(id: PaneId) -> (u16, u16) {
    let n = id.0 % 1000;
    (
        u16::try_from(4 + n * 7 % 27).unwrap_or(4),
        u16::try_from(n * 5 % 5).unwrap_or(0),
    )
}

fn share_of(id: PaneId) -> u16 {
    u16::try_from(1 + id.0 % 3).unwrap_or(1)
}

fn area_cells(r: Rect) -> u64 {
    u64::from(r.width) * u64::from(r.height)
}

fn inside(outer: Rect, r: Rect) -> bool {
    r.x >= outer.x && r.y >= outer.y && r.right() <= outer.right() && r.bottom() <= outer.bottom()
}

/// The rectangles lie in the area, none overlaps another, and together they
/// have as many cells as the area: so they cover it exactly once.
fn assert_exact_cover(ctx: &str, area: Rect, rects: &[Rect]) {
    for (i, a) in rects.iter().enumerate() {
        assert!(inside(area, *a), "{ctx}: {a:?} leaves {area:?}");
        for b in &rects[i + 1..] {
            assert!(!a.intersects(*b), "{ctx}: {a:?} overlaps {b:?}");
        }
    }
    let total: u64 = rects.iter().map(|r| area_cells(*r)).sum();
    assert_eq!(
        total,
        area_cells(area),
        "{ctx}: cover of {area:?} is not exact"
    );
}

fn check_solve(ctx: &str, tree: &Tree, area: Rect) -> Option<Layout> {
    let Ok(layout) = solve(tree, area, content_min) else {
        // "Does not fit" must be true: the area is below the minimum.
        let (cols, rows) = min_size(tree.root(), &content_min);
        assert!(
            u32::from(area.width) < cols || u32::from(area.height) < rows,
            "{ctx}: refused {area:?} that fits {cols}x{rows}"
        );
        return None;
    };
    let ids: Vec<PaneId> = layout.panes.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, tree.panes(), "{ctx}: panes in reading order");
    for (id, r) in &layout.panes {
        let (cols, rows) = content_min(*id);
        assert!(
            r.width >= cols.max(1) && r.height > rows,
            "{ctx}: pane {id:?} {r:?} is below its minimum"
        );
    }
    let rects: Vec<Rect> = layout
        .panes
        .iter()
        .map(|(_, r)| *r)
        .chain(layout.separators.iter().copied())
        .collect();
    assert_exact_cover(ctx, area, &rects);
    assert!(
        layout.separators.iter().all(|s| s.width == 1),
        "{ctx}: separator width"
    );
    Some(layout)
}

fn check_fold(ctx: &str, tree: &Tree, focus: PaneId, recency: &[PaneId], area: Rect) {
    let order = tree.panes();
    let folded = fold(
        &order,
        focus,
        recency,
        area,
        |id| content_min(id).1,
        share_of,
    );
    let ids: Vec<PaneId> = folded.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(ids, order, "{ctx}: fold keeps reading order");
    let rects: Vec<Rect> = folded.iter().map(|(_, r, _)| *r).collect();
    if area.height > 0 {
        assert_exact_cover(ctx, area, &rects);
    }
    let (_, focus_rect, state) = folded.iter().find(|(id, _, _)| *id == focus).unwrap();
    assert_eq!(*state, Folded::Open, "{ctx}: focus is open");
    if usize::from(area.height) >= order.len() {
        assert!(
            rects.iter().all(|r| r.height >= 1),
            "{ctx}: every pane keeps its title"
        );
        // FOLD-5: below its minimum the focus has everything the others leave.
        if focus_rect.height <= content_min(focus).1 {
            let others: u16 = rects.iter().map(|r| r.height).sum::<u16>() - focus_rect.height;
            assert_eq!(others as usize, order.len() - 1, "{ctx}: others collapse");
        }
    }
    for (id, r, state) in &folded {
        if *state == Folded::Collapsed {
            assert!(r.height <= 1, "{ctx}: collapsed {id:?} is a title row");
        }
    }
}

fn check_focus(ctx: &str, layout: &Layout, focus: PaneId, recency: &[PaneId]) {
    for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
        let Some(to) = neighbour(&layout.panes, focus, side, recency) else {
            continue;
        };
        let mut after = vec![to, focus];
        after.extend(
            recency
                .iter()
                .copied()
                .filter(|id| *id != to && *id != focus),
        );
        let back = neighbour(&layout.panes, to, side.opposite(), &after);
        assert_eq!(
            back,
            Some(focus),
            "{ctx}: {focus:?} {side:?} to {to:?} does not return"
        );
    }
}

fn parent_children(tree: &Tree, id: PaneId) -> usize {
    let path = tree.path_to(id).unwrap();
    match path.split_last() {
        None => 0,
        Some((_, parent)) => match tree.node_at(parent) {
            Some(Node::Split { children, .. }) => children.len(),
            _ => 0,
        },
    }
}

fn parent_dir(tree: &Tree, id: PaneId) -> Option<Dir> {
    let path = tree.path_to(id)?;
    let (_, parent) = path.split_last()?;
    match tree.node_at(parent) {
        Some(Node::Split { dir, .. }) => Some(*dir),
        _ => None,
    }
}

#[test]
fn random_sequences_keep_every_invariant() {
    let (mut fitted, mut refused) = (0u32, 0u32);
    for sequence in 0..SEQUENCES {
        let seed = BASE_SEED.wrapping_add(sequence);
        let mut rng = Rng(seed);
        let mut tree = Tree::new(PaneId(0));
        let mut next_id = 1;
        let mut focus = PaneId(0);
        let mut recency = vec![focus];

        for step in 0..STEPS {
            let ctx = format!("seed={seed:#x} step={step}");
            let panes = tree.panes();
            let target = rng.pick(&panes);
            let side = rng.pick(&[Side::Left, Side::Right, Side::Top, Side::Bottom]);
            let area = Rect::new(
                0,
                0,
                u16::try_from(20 + rng.below(281)).unwrap(),
                u16::try_from(6 + rng.below(75)).unwrap(),
            );

            match rng.below(10) {
                0 | 1 if panes.len() < MAX_PANES => {
                    let dir = rng.pick(&[Dir::Row, Dir::Col]);
                    let before = tree.clone();
                    let new = PaneId(next_id);
                    next_id += 1;
                    tree.split(target, new, dir).unwrap();
                    let mut undone = tree.clone();
                    undone.close(new).unwrap();
                    assert_eq!(undone.shape(), before.shape(), "{ctx}: split+close shape");
                    if parent_dir(&before, target) != Some(dir) {
                        assert_eq!(undone, before, "{ctx}: split+close restores");
                    }
                }
                2 if panes.len() > 1 => tree.close(target).unwrap(),
                3 if rng.below(4) == 0 => tree.only(target).unwrap(),
                4 => tree.equalise(),
                5 => {
                    let mut twice = tree.clone();
                    twice.swap_next(target).unwrap();
                    twice.swap_next(target).unwrap();
                    if parent_children(&tree, target) == 2 || panes.len() == 1 {
                        assert_eq!(twice, tree, "{ctx}: swap twice restores");
                    }
                    tree.swap_next(target).unwrap();
                }
                6 => {
                    let mut round = tree.clone();
                    round.rotate(target, true).unwrap();
                    round.rotate(target, false).unwrap();
                    assert_eq!(round, tree, "{ctx}: rotate on and back restores");
                    tree.rotate(target, rng.below(2) == 0).unwrap();
                }
                7 => tree.move_to_edge(target, side).unwrap(),
                8 => {
                    let delta = i32::try_from(1 + rng.below(8)).unwrap()
                        * if rng.below(2) == 0 { 1 } else { -1 };
                    let before = check_solve(&ctx, &tree, area);
                    let moved = resize(&mut tree, target, side, delta, area, content_min);
                    assert_eq!(moved.is_ok(), before.is_some(), "{ctx}: resize needs a fit");
                    if let (Ok(moved), Some(before)) = (moved, before) {
                        let mut back = tree.clone();
                        let undo = -delta.signum() * i32::from(moved);
                        assert_eq!(
                            resize(&mut back, target, side, undo, area, content_min),
                            Ok(moved),
                            "{ctx}: resize back"
                        );
                        assert_eq!(
                            check_solve(&ctx, &back, area),
                            Some(before),
                            "{ctx}: resize+back restores"
                        );
                    }
                }
                _ if panes.len() < MAX_PANES => {
                    let new = PaneId(next_id);
                    next_id += 1;
                    let share = u16::try_from(1 + rng.below(3)).unwrap();
                    tree.insert_at_edge(new, side, share).unwrap();
                }
                _ => {}
            }

            assert!(tree.is_normal(), "{ctx}: normal form: {:?}", tree.root());
            let panes = tree.panes();
            let mut sorted = panes.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), panes.len(), "{ctx}: a pane appears twice");

            recency.retain(|id| panes.contains(id));
            if !panes.contains(&focus) {
                focus = rng.pick(&panes);
            }
            recency.retain(|id| *id != focus);
            recency.insert(0, focus);

            let layout = check_solve(&ctx, &tree, area);
            check_fold(&ctx, &tree, focus, &recency, area);
            if layout.is_some() {
                fitted += 1;
            } else {
                refused += 1;
            }
            if let Some(layout) = layout {
                check_focus(&ctx, &layout, focus, &recency);
            }
            // The next focus is a random pane, to vary the recency.
            focus = rng.pick(&panes);
            recency.retain(|id| *id != focus);
            recency.insert(0, focus);
        }
    }
    // Both answers of the solver must be exercised, or the test proves little.
    assert!(
        fitted > 1_000 && refused > 500,
        "fitted {fitted}, refused {refused}"
    );
}
