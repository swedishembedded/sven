// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements keyboard-driven pane resizing that never breaks a layout for its clients. If your team needs expertise in terminal user interface layout then you can procure our services by sending an email to info@swedishembedded.com.

//! Resize by a step (WIN-9): move the border between a pane and its
//! neighbour, and stop at the minimum sizes.
//!
//! Shares are proportions, a step is in cells. The solve of the current area
//! turns the children of the affected split into cell lengths; after the
//! move those lengths become the shares. At that area the solve gives
//! exactly the moved lengths, and at another area the panes scale in
//! proportion (WIN-10).

use std::fmt;

use ratatui::layout::Rect;

use super::solve::{min_size, solve, Layout};
use super::tree::{Dir, Node, PaneId, Side, Tree};

/// Why a resize was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeError {
    NoSuchPane(PaneId),
    /// The tree does not fit the area, so no border has a place to move.
    DoesNotFit,
}

impl fmt::Display for ResizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResizeError::NoSuchPane(id) => write!(f, "no pane {}", id.0),
            ResizeError::DoesNotFit => f.write_str("the panes do not fit the area"),
        }
    }
}

impl std::error::Error for ResizeError {}

/// Move the border of pane `id` on `side` by `delta` cells: outward when
/// positive (the pane grows, its neighbour shrinks), inward when negative.
/// The border moved is the one between the pane (or the nearest enclosing
/// group that has a neighbour on that side) and that neighbour. Returns the
/// cells moved, less than asked when a minimum stops it, and 0 when the pane
/// is at the edge on that side.
pub fn resize(
    tree: &mut Tree,
    id: PaneId,
    side: Side,
    delta: i32,
    area: Rect,
    min: impl Fn(PaneId) -> (u16, u16),
) -> Result<u16, ResizeError> {
    let min: &dyn Fn(PaneId) -> (u16, u16) = &min;
    let layout = solve(tree, area, min).map_err(|_| ResizeError::DoesNotFit)?;
    let path = tree.path_to(id).ok_or(ResizeError::NoSuchPane(id))?;
    let axis = side.dir();

    for depth in (0..path.len()).rev() {
        let split_path = &path[..depth];
        let Some(Node::Split { dir, children }) = tree.node_at(split_path) else {
            continue;
        };
        let i = path[depth];
        let neighbour = if side.is_first() {
            i.checked_sub(1)
        } else {
            (i + 1 < children.len()).then_some(i + 1)
        };
        if *dir != axis {
            continue;
        }
        let Some(j) = neighbour else {
            continue;
        };

        let lengths: Vec<u32> = children
            .iter()
            .map(|(_, c)| extent(c, &layout, axis))
            .collect();
        let minimum = |k: usize| {
            let (cols, rows) = min_size(&children[k].1, min);
            if axis == Dir::Row {
                cols
            } else {
                rows
            }
        };
        let (grower, shrinker) = if delta >= 0 { (i, j) } else { (j, i) };
        let room = lengths[shrinker].saturating_sub(minimum(shrinker));
        let moved = delta.unsigned_abs().min(room);
        if moved == 0 {
            return Ok(0);
        }
        let mut lengths = lengths;
        lengths[grower] += moved;
        lengths[shrinker] -= moved;

        let children = tree
            .shares_at_mut(split_path)
            .ok_or(ResizeError::NoSuchPane(id))?;
        for ((share, _), len) in children.iter_mut().zip(lengths) {
            *share = u16::try_from(len).unwrap_or(u16::MAX).max(1);
        }
        return Ok(u16::try_from(moved).unwrap_or(u16::MAX));
    }
    Ok(0)
}

/// The length along `axis` of the panes under `node`, in the solved layout.
fn extent(node: &Node, layout: &Layout, axis: Dir) -> u32 {
    let (mut lo, mut hi) = (u32::MAX, 0);
    for pane in node.panes() {
        if let Some((_, r)) = layout.panes.iter().find(|(p, _)| *p == pane) {
            let (start, len) = match axis {
                Dir::Row => (r.x, r.width),
                Dir::Col => (r.y, r.height),
            };
            lo = lo.min(u32::from(start));
            hi = hi.max(u32::from(start) + u32::from(len));
        }
    }
    hi.saturating_sub(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: u32) -> Node {
        Node::Pane(PaneId(n))
    }
    fn two_columns() -> Tree {
        Tree::from_node(Node::Split {
            dir: Dir::Row,
            children: vec![(1, p(0)), (1, p(1))],
        })
        .unwrap()
    }
    fn width_of(t: &Tree, area: Rect, n: u32) -> u16 {
        let l = solve(t, area, |_| (5, 1)).unwrap();
        l.panes.iter().find(|(id, _)| id.0 == n).unwrap().1.width
    }

    #[test]
    fn the_border_moves_by_the_step() {
        let mut t = two_columns();
        let area = Rect::new(0, 0, 41, 10);
        assert_eq!(width_of(&t, area, 0), 20);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Right, 4, area, |_| (5, 1)),
            Ok(4)
        );
        assert_eq!(width_of(&t, area, 0), 24);
        assert_eq!(width_of(&t, area, 1), 16);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Right, -4, area, |_| (5, 1)),
            Ok(4)
        );
        assert_eq!(width_of(&t, area, 0), 20);
    }

    #[test]
    fn it_stops_at_the_minimum_of_the_neighbour() {
        let mut t = two_columns();
        let area = Rect::new(0, 0, 41, 10);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Right, 100, area, |_| (5, 1)),
            Ok(15)
        );
        assert_eq!(width_of(&t, area, 1), 5);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Right, 1, area, |_| (5, 1)),
            Ok(0)
        );
    }

    #[test]
    fn a_pane_at_the_edge_has_no_border_there() {
        let mut t = two_columns();
        let area = Rect::new(0, 0, 41, 10);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Left, 4, area, |_| (5, 1)),
            Ok(0)
        );
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Top, 4, area, |_| (5, 1)),
            Ok(0)
        );
    }

    #[test]
    fn a_nested_pane_moves_the_border_of_its_enclosing_group() {
        let mut t = Tree::from_node(Node::Split {
            dir: Dir::Row,
            children: vec![
                (1, p(0)),
                (
                    1,
                    Node::Split {
                        dir: Dir::Col,
                        children: vec![(1, p(1)), (1, p(2))],
                    },
                ),
            ],
        })
        .unwrap();
        let area = Rect::new(0, 0, 41, 20);
        assert_eq!(
            resize(&mut t, PaneId(2), Side::Left, 4, area, |_| (5, 1)),
            Ok(4)
        );
        assert_eq!(width_of(&t, area, 1), 24);
        assert_eq!(width_of(&t, area, 2), 24);
        assert_eq!(width_of(&t, area, 0), 16);
    }

    #[test]
    fn it_refuses_a_tree_that_does_not_fit() {
        let mut t = two_columns();
        let area = Rect::new(0, 0, 10, 10);
        assert_eq!(
            resize(&mut t, PaneId(0), Side::Right, 1, area, |_| (5, 1)),
            Err(ResizeError::DoesNotFit)
        );
    }
}
