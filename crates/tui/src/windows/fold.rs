// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements graceful small-terminal behaviour for multi-pane terminal tools for its clients. If your team needs expertise in terminal user interface design then you can procure our services by sending an email to info@swedishembedded.com.

//! The fold: how a tab is drawn when its tree does not fit (FOLD-1..FOLD-5).
//!
//! All panes in reading order form one stack. A collapsed pane is its title
//! row. The pane in focus is open; while rows remain, more panes open in the
//! order in which they last had focus, each with at least its minimum. The
//! open panes share the remaining rows by their shares.
//!
//! The rectangles stack from the top of the area, cover it exactly and never
//! overlap. When there are more panes than rows, the panes that last had
//! focus keep their title row and the others get a rectangle of height 0:
//! they are not drawn (a title row is the least a pane can have).

use ratatui::layout::Rect;

use super::tree::PaneId;

/// Whether a folded pane shows its view or only its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folded {
    Open,
    Collapsed,
}

/// Stack the panes of `order` into `area`.
///
/// `last_focus_order` lists panes, most recently focused first; panes it
/// does not name come after, in reading order. `min_rows` is a pane's
/// minimum content rows; `share` its share when open panes divide the rest.
/// A `focus` not in `order` is replaced by the first pane. The result is in
/// reading order.
pub fn fold(
    order: &[PaneId],
    focus: PaneId,
    last_focus_order: &[PaneId],
    area: Rect,
    min_rows: impl Fn(PaneId) -> u16,
    share: impl Fn(PaneId) -> u16,
) -> Vec<(PaneId, Rect, Folded)> {
    let Some(&first) = order.first() else {
        return Vec::new();
    };
    let focus = if order.contains(&focus) { focus } else { first };

    // Priority: focus, then recency, then the rest in reading order.
    let mut priority = vec![focus];
    for id in last_focus_order.iter().chain(order) {
        if order.contains(id) && !priority.contains(id) {
            priority.push(*id);
        }
    }
    let rows = usize::from(area.height);
    priority.truncate(rows);
    let shown = |id: &PaneId| priority.contains(id);
    if rows == 0 {
        return stack(
            order,
            area,
            focus,
            &[],
            &std::collections::HashMap::new(),
            &shown,
        );
    }

    // Every shown pane has its title row; the rest is for open panes.
    let mut spare = rows.saturating_sub(priority.len());
    let mut open: Vec<PaneId> = vec![focus];
    let need = |id: PaneId| usize::from(min_rows(id));
    if spare < need(focus) {
        // FOLD-5: the focus gets everything left and the others collapse.
        let mut heights = std::collections::HashMap::new();
        heights.insert(focus, 1 + spare);
        return stack(order, area, focus, &open, &heights, &shown);
    }
    spare -= need(focus);
    for &id in priority.iter().skip(1) {
        if spare < need(id) {
            break;
        }
        spare -= need(id);
        open.push(id);
    }

    let mut heights: std::collections::HashMap<PaneId, usize> =
        open.iter().map(|&id| (id, 1 + need(id))).collect();
    // The rest is shared by share, the largest remainder first.
    let total: u64 = open.iter().map(|&id| u64::from(share(id).max(1))).sum();
    let mut parts: Vec<(PaneId, usize, u64)> = open
        .iter()
        .map(|&id| {
            let scaled = spare as u64 * u64::from(share(id).max(1));
            (
                id,
                usize::try_from(scaled / total).unwrap_or(0),
                scaled % total,
            )
        })
        .collect();
    let leftover = spare - parts.iter().map(|(_, n, _)| n).sum::<usize>();
    let mut by_remainder: Vec<usize> = (0..parts.len()).collect();
    by_remainder.sort_by(|&a, &b| parts[b].2.cmp(&parts[a].2).then(a.cmp(&b)));
    for &i in by_remainder.iter().take(leftover) {
        parts[i].1 += 1;
    }
    for (id, extra, _) in parts {
        *heights.entry(id).or_default() += extra;
    }
    stack(order, area, focus, &open, &heights, &shown)
}

/// Lay the panes top to bottom: shown panes get their height from `heights`
/// or 1 (collapsed); panes that are not shown get height 0.
fn stack(
    order: &[PaneId],
    area: Rect,
    focus: PaneId,
    open: &[PaneId],
    heights: &std::collections::HashMap<PaneId, usize>,
    shown: &dyn Fn(&PaneId) -> bool,
) -> Vec<(PaneId, Rect, Folded)> {
    let mut y = area.y;
    order
        .iter()
        .map(|&id| {
            let height = if !shown(&id) {
                0
            } else {
                heights.get(&id).copied().unwrap_or(1)
            };
            let height = u16::try_from(height).unwrap_or(u16::MAX);
            let rect = Rect::new(area.x, y, area.width, height);
            y += height;
            let state = if id == focus || open.contains(&id) {
                Folded::Open
            } else {
                Folded::Collapsed
            };
            (id, rect, state)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u32) -> Vec<PaneId> {
        (0..n).map(PaneId).collect()
    }
    fn area(h: u16) -> Rect {
        Rect::new(0, 0, 40, h)
    }
    fn heights(f: &[(PaneId, Rect, Folded)]) -> Vec<u16> {
        f.iter().map(|(_, r, _)| r.height).collect()
    }
    fn states(f: &[(PaneId, Rect, Folded)]) -> Vec<Folded> {
        f.iter().map(|(_, _, s)| *s).collect()
    }

    #[test]
    fn focus_is_open_and_the_others_are_title_rows() {
        // Two title rows leave 8 rows; the focus needs 6, and no other
        // pane fits its minimum, so the focus takes all 8.
        let f = fold(&ids(3), PaneId(1), &[], area(10), |_| 5, |_| 1);
        assert_eq!(heights(&f), vec![1, 8, 1]);
        assert_eq!(
            states(&f),
            vec![Folded::Collapsed, Folded::Open, Folded::Collapsed]
        );
    }

    #[test]
    fn rows_that_remain_open_the_most_recent_panes_first() {
        let f = fold(
            &ids(3),
            PaneId(0),
            &[PaneId(0), PaneId(2)],
            area(10),
            |_| 3,
            |_| 1,
        );
        // 3 title rows leave 7: the focus and pane 2 take 3 each, the last
        // row goes to the focus; pane 1 does not fit and stays collapsed.
        assert_eq!(states(&f)[1], Folded::Collapsed);
        assert_eq!(states(&f)[2], Folded::Open);
        assert_eq!(heights(&f), vec![5, 1, 4]);
    }

    #[test]
    fn open_panes_share_the_rest_by_share() {
        let order = ids(2);
        let f = fold(
            &order,
            PaneId(0),
            &[PaneId(1)],
            area(20),
            |_| 1,
            |id| if id.0 == 0 { 3 } else { 1 },
        );
        assert_eq!(heights(&f), vec![14, 6]);
    }

    #[test]
    fn a_focus_below_its_minimum_gets_everything_left() {
        let f = fold(&ids(3), PaneId(2), &[PaneId(0)], area(6), |_| 6, |_| 1);
        assert_eq!(heights(&f), vec![1, 1, 4]);
        assert_eq!(states(&f)[2], Folded::Open);
        assert_eq!(states(&f)[0], Folded::Collapsed);
    }

    #[test]
    fn more_panes_than_rows_hides_the_least_recent() {
        let f = fold(&ids(4), PaneId(3), &[PaneId(1)], area(2), |_| 1, |_| 1);
        assert_eq!(heights(&f), vec![0, 1, 0, 1]);
    }

    #[test]
    fn it_covers_the_area_in_reading_order() {
        let f = fold(
            &ids(5),
            PaneId(4),
            &[PaneId(2), PaneId(1)],
            area(17),
            |_| 2,
            |_| 1,
        );
        let mut y = 0;
        for (_, r, _) in &f {
            assert_eq!(r.y, y);
            y += r.height;
        }
        assert_eq!(y, 17);
    }
}
