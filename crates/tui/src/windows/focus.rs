// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements predictable keyboard navigation between panes for its clients. If your team needs expertise in terminal user interface navigation then you can procure our services by sending an email to info@swedishembedded.com.

//! Focus by direction (FOC-2), from solved rectangles.
//!
//! The target is a pane whose rectangle touches the pane in focus on that
//! side. Of several, the one that had focus most recently wins; if none had,
//! the one that overlaps the top (for left and right) or the left (for up
//! and down) of the pane in focus.
//!
//! A move and its opposite return. After a move from A to B the caller puts
//! B first in the recency list and A second. A touches B on the opposite
//! side, because touching is symmetric, and A is the most recent pane of the
//! list other than B, so it wins.

use ratatui::layout::Rect;

use super::tree::{PaneId, Side};

/// The pane that focus goes to when it moves from `from` towards `side`.
/// `recency` lists panes, most recently focused first; `from` in it is
/// ignored.
#[must_use]
pub fn neighbour(
    panes: &[(PaneId, Rect)],
    from: PaneId,
    side: Side,
    recency: &[PaneId],
) -> Option<PaneId> {
    let (_, f) = *panes.iter().find(|(id, _)| *id == from)?;
    let candidates: Vec<(PaneId, Rect)> = panes
        .iter()
        .copied()
        .filter(|&(id, r)| id != from && r.width > 0 && r.height > 0 && touches(f, r, side))
        .collect();

    if let Some(id) = recency
        .iter()
        .find(|id| candidates.iter().any(|(c, _)| c == *id))
    {
        return Some(*id);
    }
    let horizontal = matches!(side, Side::Left | Side::Right);
    let start = |r: Rect| if horizontal { r.y } else { r.x };
    let len = |r: Rect| if horizontal { r.height } else { r.width };
    let anchor = start(f);
    candidates
        .iter()
        .find(|(_, r)| start(*r) <= anchor && anchor < start(*r) + len(*r))
        .or_else(|| candidates.iter().min_by_key(|(id, r)| (start(*r), *id)))
        .map(|(id, _)| *id)
}

/// `r` touches `f` on `side`: next to it, with at most the one separator
/// column between side by side, and with a shared stretch of the other axis.
fn touches(f: Rect, r: Rect, side: Side) -> bool {
    let overlap = |a: u16, alen: u16, b: u16, blen: u16| {
        u32::from(a) < u32::from(b) + u32::from(blen)
            && u32::from(b) < u32::from(a) + u32::from(alen)
    };
    let gap = |from: u16, to: u16| to.checked_sub(from);
    match side {
        Side::Right => {
            gap(f.right(), r.x).is_some_and(|g| g <= 1) && overlap(f.y, f.height, r.y, r.height)
        }
        Side::Left => {
            gap(r.right(), f.x).is_some_and(|g| g <= 1) && overlap(f.y, f.height, r.y, r.height)
        }
        Side::Bottom => gap(f.bottom(), r.y) == Some(0) && overlap(f.x, f.width, r.x, r.width),
        Side::Top => gap(r.bottom(), f.y) == Some(0) && overlap(f.x, f.width, r.x, r.width),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> PaneId {
        PaneId(n)
    }

    /// Pane 0 on the left; panes 1 over 2 on the right.
    fn three() -> Vec<(PaneId, Rect)> {
        vec![
            (id(0), Rect::new(0, 0, 20, 20)),
            (id(1), Rect::new(21, 0, 20, 8)),
            (id(2), Rect::new(21, 8, 20, 12)),
        ]
    }

    #[test]
    fn the_pane_that_touches_on_that_side_is_the_target() {
        let p = three();
        assert_eq!(neighbour(&p, id(1), Side::Left, &[]), Some(id(0)));
        assert_eq!(neighbour(&p, id(1), Side::Bottom, &[]), Some(id(2)));
        assert_eq!(neighbour(&p, id(1), Side::Top, &[]), None);
        assert_eq!(neighbour(&p, id(2), Side::Right, &[]), None);
    }

    #[test]
    fn without_recency_the_pane_at_the_top_is_taken() {
        let p = three();
        assert_eq!(neighbour(&p, id(0), Side::Right, &[]), Some(id(1)));
    }

    #[test]
    fn the_most_recent_of_several_wins() {
        let p = three();
        assert_eq!(
            neighbour(&p, id(0), Side::Right, &[id(0), id(2), id(1)]),
            Some(id(2))
        );
    }

    #[test]
    fn a_move_and_its_opposite_return() {
        let p = three();
        // From 2 to 0, then back: 2 is the most recent other pane.
        assert_eq!(neighbour(&p, id(2), Side::Left, &[id(2)]), Some(id(0)));
        assert_eq!(
            neighbour(&p, id(0), Side::Right, &[id(0), id(2)]),
            Some(id(2))
        );
    }

    #[test]
    fn a_stack_moves_up_and_down() {
        let p = vec![
            (id(0), Rect::new(0, 0, 30, 1)),
            (id(1), Rect::new(0, 1, 30, 5)),
            (id(2), Rect::new(0, 6, 30, 1)),
        ];
        assert_eq!(neighbour(&p, id(1), Side::Top, &[]), Some(id(0)));
        assert_eq!(neighbour(&p, id(1), Side::Bottom, &[]), Some(id(2)));
        assert_eq!(neighbour(&p, id(1), Side::Right, &[]), None);
    }
}
