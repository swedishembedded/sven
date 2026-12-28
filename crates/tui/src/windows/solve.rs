// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements exact, deterministic split-pane layout solvers for terminal tools for its clients. If your team needs expertise in terminal user interface layout then you can procure our services by sending an email to info@swedishembedded.com.

//! The solver: from a tree, an area and minimum sizes to the rectangle of
//! every pane (WIN-3).
//!
//! The chrome is part of the solve (CHR-1, CHR-6). A pane's rectangle
//! includes its title row, so a pane needs its content minimum plus one row.
//! Panes side by side are separated by exactly one separator column; stacked
//! panes are separated by the lower pane's title row and need nothing more.
//!
//! Every cell of the area belongs to exactly one pane or one separator.
//! All arithmetic is integer, and rounding uses the largest remainder with
//! ties to the earlier child, so a solve is a pure function of its input.

use std::fmt;

use ratatui::layout::Rect;

use super::tree::{Dir, Node, PaneId, Tree};

/// The answer "does not fit": the area is below the tree's minimum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DoesNotFit;

impl fmt::Display for DoesNotFit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the panes do not fit the area")
    }
}

impl std::error::Error for DoesNotFit {}

/// The rectangles of a solved tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Every pane with its rectangle, title row included, in reading order.
    pub panes: Vec<(PaneId, Rect)>,
    /// The one-column separators between panes side by side.
    pub separators: Vec<Rect>,
}

/// The size a node needs, in columns and rows, chrome included.
/// `min` gives a pane's minimum content size.
#[must_use]
pub fn min_size(node: &Node, min: &dyn Fn(PaneId) -> (u16, u16)) -> (u32, u32) {
    match node {
        Node::Pane(id) => {
            let (cols, rows) = min(*id);
            (u32::from(cols.max(1)), u32::from(rows) + 1)
        }
        Node::Split { dir, children } => {
            let sizes = children.iter().map(|(_, c)| min_size(c, min));
            match dir {
                Dir::Row => {
                    let (cols, rows) = sizes.fold((0, 0), |(c, r), (cc, cr)| (c + cc, r.max(cr)));
                    (cols + separators(children.len()), rows)
                }
                Dir::Col => sizes.fold((0, 0), |(c, r), (cc, cr)| (c.max(cc), r + cr)),
            }
        }
    }
}

fn separators(children: usize) -> u32 {
    u32::try_from(children.saturating_sub(1)).unwrap_or(u32::MAX)
}

/// Solve the tree for `area`, or answer that it does not fit.
pub fn solve(
    tree: &Tree,
    area: Rect,
    min: impl Fn(PaneId) -> (u16, u16),
) -> Result<Layout, DoesNotFit> {
    let min: &dyn Fn(PaneId) -> (u16, u16) = &min;
    let (cols, rows) = min_size(tree.root(), min);
    if u32::from(area.width) < cols || u32::from(area.height) < rows {
        return Err(DoesNotFit);
    }
    let mut layout = Layout::default();
    place(tree.root(), area, min, &mut layout)?;
    Ok(layout)
}

fn place(
    node: &Node,
    rect: Rect,
    min: &dyn Fn(PaneId) -> (u16, u16),
    out: &mut Layout,
) -> Result<(), DoesNotFit> {
    let Node::Split { dir, children } = node else {
        if let Node::Pane(id) = node {
            out.panes.push((*id, rect));
        }
        return Ok(());
    };
    let (length, gaps) = match dir {
        Dir::Row => (u32::from(rect.width), separators(children.len())),
        Dir::Col => (u32::from(rect.height), 0),
    };
    let shares: Vec<u16> = children.iter().map(|(s, _)| *s).collect();
    let mins: Vec<u32> = children
        .iter()
        .map(|(_, c)| {
            let (cols, rows) = min_size(c, min);
            if *dir == Dir::Row {
                cols
            } else {
                rows
            }
        })
        .collect();
    let lengths = distribute(length.saturating_sub(gaps), &shares, &mins).ok_or(DoesNotFit)?;

    let mut at = 0u16;
    for (i, ((_, child), len)) in children.iter().zip(lengths).enumerate() {
        let len = u16::try_from(len).map_err(|_| DoesNotFit)?;
        let child_rect = match dir {
            Dir::Row => Rect::new(rect.x + at, rect.y, len, rect.height),
            Dir::Col => Rect::new(rect.x, rect.y + at, rect.width, len),
        };
        place(child, child_rect, min, out)?;
        at += len;
        if *dir == Dir::Row && i + 1 < children.len() {
            out.separators
                .push(Rect::new(rect.x + at, rect.y, 1, rect.height));
            at += 1;
        }
    }
    Ok(())
}

/// Split `total` among children by share; a child below its minimum is
/// raised to it and the others share what is left, again by share. `None`
/// when the minimums alone exceed `total`.
fn distribute(total: u32, shares: &[u16], mins: &[u32]) -> Option<Vec<u32>> {
    if mins.iter().sum::<u32>() > total {
        return None;
    }
    let mut lengths = vec![0u32; shares.len()];
    let mut fixed = vec![false; shares.len()];
    loop {
        let free_indices: Vec<usize> = (0..shares.len()).filter(|&i| !fixed[i]).collect();
        let fixed_sum: u32 = (0..shares.len())
            .filter(|&i| fixed[i])
            .map(|i| mins[i])
            .sum();
        let free_shares: Vec<u16> = free_indices.iter().map(|&i| shares[i]).collect();
        let parts = proportional(total - fixed_sum, &free_shares);
        let mut raised = false;
        for (&i, &part) in free_indices.iter().zip(&parts) {
            if part < mins[i] {
                fixed[i] = true;
                lengths[i] = mins[i];
                raised = true;
            }
        }
        if !raised {
            for (&i, &part) in free_indices.iter().zip(&parts) {
                lengths[i] = part;
            }
            break;
        }
    }
    // Only reachable with every child raised, when the minimums fill the
    // total exactly; any rest goes to the last child so the cover is exact.
    let rest = total - lengths.iter().sum::<u32>();
    if let Some(last) = lengths.last_mut() {
        *last += rest;
    }
    Some(lengths)
}

/// `total` split in proportion to `shares` by the largest remainder; ties go
/// to the earlier child. The parts add up to `total`.
fn proportional(total: u32, shares: &[u16]) -> Vec<u32> {
    let sum: u64 = shares.iter().map(|s| u64::from(*s).max(1)).sum();
    if sum == 0 {
        return Vec::new();
    }
    let scaled: Vec<u64> = shares
        .iter()
        .map(|s| u64::from(total) * u64::from(*s).max(1))
        .collect();
    let mut parts: Vec<u32> = scaled
        .iter()
        .map(|v| u32::try_from(v / sum).unwrap_or(u32::MAX))
        .collect();
    let leftover = total - parts.iter().sum::<u32>();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|&a, &b| (scaled[b] % sum).cmp(&(scaled[a] % sum)).then(a.cmp(&b)));
    for &i in order.iter().take(leftover as usize) {
        parts[i] += 1;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tree::Dir;

    fn p(n: u32) -> Node {
        Node::Pane(PaneId(n))
    }
    fn tree(node: Node) -> Tree {
        Tree::from_node(node).expect("valid tree")
    }
    fn row(children: Vec<(u16, Node)>) -> Node {
        Node::Split {
            dir: Dir::Row,
            children,
        }
    }
    fn col(children: Vec<(u16, Node)>) -> Node {
        Node::Split {
            dir: Dir::Col,
            children,
        }
    }
    fn rect_of(l: &Layout, n: u32) -> Rect {
        l.panes.iter().find(|(id, _)| *id == PaneId(n)).unwrap().1
    }

    #[test]
    fn one_pane_takes_the_area() {
        let area = Rect::new(2, 3, 40, 10);
        let l = solve(&Tree::new(PaneId(0)), area, |_| (10, 3)).unwrap();
        assert_eq!(l.panes, vec![(PaneId(0), area)]);
        assert!(l.separators.is_empty());
    }

    #[test]
    fn side_by_side_panes_have_one_separator_column() {
        let t = tree(row(vec![(1, p(0)), (1, p(1))]));
        let l = solve(&t, Rect::new(0, 0, 41, 8), |_| (5, 2)).unwrap();
        assert_eq!(rect_of(&l, 0), Rect::new(0, 0, 20, 8));
        assert_eq!(l.separators, vec![Rect::new(20, 0, 1, 8)]);
        assert_eq!(rect_of(&l, 1), Rect::new(21, 0, 20, 8));
    }

    #[test]
    fn stacked_panes_need_no_extra_row() {
        let t = tree(col(vec![(1, p(0)), (3, p(1))]));
        let l = solve(&t, Rect::new(0, 0, 10, 12), |_| (5, 2)).unwrap();
        assert_eq!(rect_of(&l, 0), Rect::new(0, 0, 10, 3));
        assert_eq!(rect_of(&l, 1), Rect::new(0, 3, 10, 9));
        assert!(l.separators.is_empty());
    }

    #[test]
    fn rounding_is_largest_remainder_and_covers_the_length() {
        let t = tree(col(vec![(1, p(0)), (1, p(1)), (1, p(2))]));
        let l = solve(&t, Rect::new(0, 0, 10, 10), |_| (1, 0)).unwrap();
        let heights: Vec<u16> = l.panes.iter().map(|(_, r)| r.height).collect();
        assert_eq!(heights, vec![4, 3, 3]);
    }

    #[test]
    fn a_child_below_its_minimum_is_raised_from_the_others() {
        let t = tree(row(vec![(1, p(0)), (9, p(1))]));
        let min = |id: PaneId| if id.0 == 0 { (30, 1) } else { (5, 1) };
        let l = solve(&t, Rect::new(0, 0, 61, 5), min).unwrap();
        assert_eq!(rect_of(&l, 0).width, 30);
        assert_eq!(rect_of(&l, 1).width, 30);
    }

    #[test]
    fn it_does_not_fit_below_the_minimum() {
        let t = tree(row(vec![(1, p(0)), (1, p(1))]));
        assert_eq!(
            solve(&t, Rect::new(0, 0, 40, 8), |_| (20, 3)),
            Err(DoesNotFit)
        );
        assert!(solve(&t, Rect::new(0, 0, 41, 4), |_| (20, 3)).is_ok());
        assert_eq!(
            solve(&t, Rect::new(0, 0, 41, 3), |_| (20, 3)),
            Err(DoesNotFit)
        );
    }

    #[test]
    fn nested_splits_cover_the_area() {
        let t = tree(row(vec![
            (2, p(0)),
            (
                3,
                col(vec![(1, p(1)), (1, row(vec![(1, p(2)), (1, p(3))]))]),
            ),
        ]));
        let area = Rect::new(0, 0, 61, 20);
        let l = solve(&t, area, |_| (4, 2)).unwrap();
        let cells: u32 = l
            .panes
            .iter()
            .map(|(_, r)| u32::from(r.width) * u32::from(r.height))
            .chain(
                l.separators
                    .iter()
                    .map(|r| u32::from(r.width) * u32::from(r.height)),
            )
            .sum();
        assert_eq!(cells, 61 * 20);
        assert_eq!(l.separators.len(), 2);
    }
}
