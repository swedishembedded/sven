// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements pure, testable window-tree logic for terminal tools for its clients. If your team needs expertise in terminal user interface architecture then you can procure our services by sending an email to info@swedishembedded.com.

//! The tree of panes of one tab: splits with shares, and panes as leaves.
//!
//! The tree is pure data. It knows no terminal, no view kind and no
//! application (WIN-5). Identities are plain numbers chosen by the caller.
//!
//! Normal form (WIN-2), restored after every operation:
//! a split has two or more children; no child of a split is a split of the
//! same direction; every share is 1 or more; a pane appears once.
//!
//! Shares are proportions. An operation that must change the length of a
//! pane's siblings keeps their mutual proportions (WIN-7).

use std::fmt;

/// Identity of a pane. Stable while the pane is open; chosen by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(pub u32);

/// How the children of a split are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    /// Side by side.
    Row,
    /// Stacked.
    Col,
}

/// A side of a pane, or a far edge of the whole area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// The direction of the split whose children lie along this side's axis.
    #[must_use]
    pub fn dir(self) -> Dir {
        match self {
            Side::Left | Side::Right => Dir::Row,
            Side::Top | Side::Bottom => Dir::Col,
        }
    }

    /// True for the sides that come first in reading order.
    #[must_use]
    pub fn is_first(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }

    #[must_use]
    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

/// A node of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Pane(PaneId),
    Split {
        dir: Dir,
        /// Each child with its share of the split's length.
        children: Vec<(u16, Node)>,
    },
}

impl Node {
    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Pane(id) => out.push(*id),
            Node::Split { children, .. } => children.iter().for_each(|(_, c)| c.collect(out)),
        }
    }

    /// The panes under this node in reading order.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    #[must_use]
    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Pane(p) => *p == id,
            Node::Split { children, .. } => children.iter().any(|(_, c)| c.contains(id)),
        }
    }

    fn is_pane(&self, id: PaneId) -> bool {
        matches!(self, Node::Pane(p) if *p == id)
    }

    fn is_normal(&self, parent: Option<Dir>) -> bool {
        match self {
            Node::Pane(_) => true,
            Node::Split { dir, children } => {
                children.len() >= 2
                    && parent != Some(*dir)
                    && children
                        .iter()
                        .all(|(share, c)| *share >= 1 && c.is_normal(Some(*dir)))
            }
        }
    }

    /// The same tree with every share 1: what is left when only the
    /// arrangement matters.
    #[must_use]
    pub fn shape(&self) -> Node {
        match self {
            Node::Pane(id) => Node::Pane(*id),
            Node::Split { dir, children } => Node::Split {
                dir: *dir,
                children: children.iter().map(|(_, c)| (1, c.shape())).collect(),
            },
        }
    }
}

/// Why an operation was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    Unknown(PaneId),
    Duplicate(PaneId),
    /// The tree keeps at least one pane; closing the last one is the
    /// caller's decision (close the tab, or refuse).
    Last,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TreeError::Unknown(id) => write!(f, "no pane {}", id.0),
            TreeError::Duplicate(id) => write!(f, "pane {} is already open", id.0),
            TreeError::Last => write!(f, "cannot close the last pane"),
        }
    }
}

impl std::error::Error for TreeError {}

/// The arrangement of the panes of one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    root: Node,
}

impl Tree {
    /// A tree of one pane.
    #[must_use]
    pub fn new(id: PaneId) -> Self {
        Self {
            root: Node::Pane(id),
        }
    }

    /// A tree from data, brought to normal form. `None` when it has no pane
    /// or names a pane twice.
    #[must_use]
    pub fn from_node(node: Node) -> Option<Self> {
        let root = normalize(node)?;
        let mut ids = root.panes();
        ids.sort_unstable();
        ids.windows(2)
            .all(|w| w[0] != w[1])
            .then_some(Self { root })
    }

    #[must_use]
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The panes in reading order: left to right, top to bottom.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        self.root.panes()
    }

    #[must_use]
    pub fn contains(&self, id: PaneId) -> bool {
        self.root.contains(id)
    }

    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.root.panes().len()
    }

    /// The arrangement alone: the same tree with every share 1.
    #[must_use]
    pub fn shape(&self) -> Node {
        self.root.shape()
    }

    /// True when the tree is in normal form (WIN-2).
    #[must_use]
    pub fn is_normal(&self) -> bool {
        self.root.is_normal(None)
    }

    fn require(&self, id: PaneId) -> Result<(), TreeError> {
        if self.contains(id) {
            Ok(())
        } else {
            Err(TreeError::Unknown(id))
        }
    }

    fn set_root(&mut self, root: Node) {
        // A tree always keeps a pane, so normalising cannot empty it.
        if let Some(root) = normalize(root) {
            self.root = root;
        }
    }

    /// Split `target`: `new` opens beside it in direction `dir` and gets half
    /// of its share, rounded so both keep 1 or more (WIN-6).
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> Result<(), TreeError> {
        if self.contains(new) {
            return Err(TreeError::Duplicate(new));
        }
        self.require(target)?;
        split_in(&mut self.root, target, new, dir);
        let root = self.root.clone();
        self.set_root(root);
        Ok(())
    }

    /// Close a pane. Its siblings keep their mutual proportions, so they
    /// take its room in proportion to their shares (WIN-7). The last pane
    /// cannot be closed.
    pub fn close(&mut self, id: PaneId) -> Result<(), TreeError> {
        self.require(id)?;
        if self.root.is_pane(id) {
            return Err(TreeError::Last);
        }
        self.remove(id);
        Ok(())
    }

    fn remove(&mut self, id: PaneId) {
        if let Some((children, i)) = locate_mut(&mut self.root, id) {
            children.remove(i);
        }
        let root = self.root.clone();
        self.set_root(root);
    }

    /// Keep one pane and close every other.
    pub fn only(&mut self, id: PaneId) -> Result<(), TreeError> {
        self.require(id)?;
        self.root = Node::Pane(id);
        Ok(())
    }

    /// Give every child of every split the same share.
    pub fn equalise(&mut self) {
        fn walk(node: &mut Node) {
            if let Node::Split { children, .. } = node {
                for (share, child) in children {
                    *share = 1;
                    walk(child);
                }
            }
        }
        walk(&mut self.root);
    }

    /// Exchange the pane with the next child of its split, around the end.
    /// A pane alone at the root has nothing to swap with.
    pub fn swap_next(&mut self, id: PaneId) -> Result<(), TreeError> {
        self.require(id)?;
        if let Some((children, i)) = locate_mut(&mut self.root, id) {
            let j = (i + 1) % children.len();
            children.swap(i, j);
        }
        Ok(())
    }

    /// Move the children of the pane's split one place on, or one place
    /// back. Each child keeps its share.
    pub fn rotate(&mut self, id: PaneId, forward: bool) -> Result<(), TreeError> {
        self.require(id)?;
        if let Some((children, _)) = locate_mut(&mut self.root, id) {
            if forward {
                children.rotate_right(1);
            } else {
                children.rotate_left(1);
            }
        }
        Ok(())
    }

    /// The pane leaves its place and takes the whole far edge `side`.
    pub fn move_to_edge(&mut self, id: PaneId, side: Side) -> Result<(), TreeError> {
        self.require(id)?;
        if self.root.is_pane(id) {
            return Ok(());
        }
        self.remove(id);
        // About one average sibling when the root already runs along the
        // edge; a quarter of the area when the root has to be wrapped.
        let share = match &self.root {
            Node::Split { dir, children } if *dir == side.dir() => {
                let total: u32 = children.iter().map(|(s, _)| u32::from(*s)).sum();
                u16::try_from(total / u32::try_from(children.len()).unwrap_or(1))
                    .unwrap_or(u16::MAX)
                    .max(1)
            }
            _ => 1,
        };
        self.insert_at_edge(id, side, share)
    }

    /// Open a new pane `id` on the far edge `side` with `share` (a dock).
    /// When the root does not run along that edge it is wrapped, and the
    /// existing tree gets three times `share`.
    pub fn insert_at_edge(&mut self, id: PaneId, side: Side, share: u16) -> Result<(), TreeError> {
        if self.contains(id) {
            return Err(TreeError::Duplicate(id));
        }
        let share = share.max(1);
        let dir = side.dir();
        let entry = (share, Node::Pane(id));
        let root = std::mem::replace(&mut self.root, Node::Pane(id));
        let root = match root {
            Node::Split {
                dir: d,
                mut children,
            } if d == dir => {
                if side.is_first() {
                    children.insert(0, entry);
                } else {
                    children.push(entry);
                }
                Node::Split { dir, children }
            }
            other => {
                let rest = (share.saturating_mul(3), other);
                let children = if side.is_first() {
                    vec![entry, rest]
                } else {
                    vec![rest, entry]
                };
                Node::Split { dir, children }
            }
        };
        self.set_root(root);
        Ok(())
    }

    /// Child indices from the root down to the pane.
    pub(super) fn path_to(&self, id: PaneId) -> Option<Vec<usize>> {
        fn walk(node: &Node, id: PaneId, path: &mut Vec<usize>) -> bool {
            match node {
                Node::Pane(p) => *p == id,
                Node::Split { children, .. } => children.iter().enumerate().any(|(i, (_, c))| {
                    path.push(i);
                    if walk(c, id, path) {
                        true
                    } else {
                        path.pop();
                        false
                    }
                }),
            }
        }
        let mut path = Vec::new();
        walk(&self.root, id, &mut path).then_some(path)
    }

    pub(super) fn node_at(&self, path: &[usize]) -> Option<&Node> {
        path.iter().try_fold(&self.root, |node, &i| match node {
            Node::Split { children, .. } => children.get(i).map(|(_, c)| c),
            Node::Pane(_) => None,
        })
    }

    /// The children of the split at `path`, for a change of shares only.
    pub(super) fn shares_at_mut(&mut self, path: &[usize]) -> Option<&mut Vec<(u16, Node)>> {
        let mut node = &mut self.root;
        for &i in path {
            let Node::Split { children, .. } = node else {
                return None;
            };
            node = &mut children.get_mut(i)?.1;
        }
        match node {
            Node::Split { children, .. } => Some(children),
            Node::Pane(_) => None,
        }
    }
}

/// The split that holds pane `id` as a direct child, and its index there.
fn locate_mut(node: &mut Node, id: PaneId) -> Option<(&mut Vec<(u16, Node)>, usize)> {
    let Node::Split { children, .. } = node else {
        return None;
    };
    if let Some(i) = children.iter().position(|(_, c)| c.is_pane(id)) {
        return Some((children, i));
    }
    children.iter_mut().find_map(|(_, c)| locate_mut(c, id))
}

fn split_in(node: &mut Node, target: PaneId, new: PaneId, dir: Dir) {
    let pair = Node::Split {
        dir,
        children: vec![(1, Node::Pane(target)), (1, Node::Pane(new))],
    };
    if node.is_pane(target) {
        *node = pair;
        return;
    }
    let Node::Split {
        dir: parent,
        children,
    } = node
    else {
        return;
    };
    let Some(i) = children.iter().position(|(_, c)| c.is_pane(target)) else {
        children
            .iter_mut()
            .for_each(|(_, c)| split_in(c, target, new, dir));
        return;
    };
    if *parent == dir {
        // Both halves need a share of 1 or more: double every share first
        // when the pane has only 1 (the proportions do not change).
        if children[i].0 < 2 {
            children
                .iter_mut()
                .for_each(|(s, _)| *s = s.saturating_mul(2));
        }
        let give = children[i].0 / 2;
        children[i].0 -= give;
        children.insert(i + 1, (give.max(1), Node::Pane(new)));
    } else {
        children[i].1 = pair;
    }
}

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Bring a tree to normal form: drop empty splits, replace a split of one
/// child by that child, flatten a child split that runs the parent's way
/// (keeping every proportion), and make every share 1 or more.
fn normalize(node: Node) -> Option<Node> {
    let Node::Split { dir, children } = node else {
        return Some(node);
    };
    // Each entry is a fraction num/den of the split's length.
    let mut entries: Vec<(u128, u128, Node)> = Vec::new();
    for (share, child) in children {
        let Some(child) = normalize(child) else {
            continue;
        };
        let share = u128::from(share.max(1));
        match child {
            Node::Split {
                dir: d,
                children: inner,
            } if d == dir => {
                let total: u128 = inner.iter().map(|(s, _)| u128::from(*s)).sum();
                entries.extend(
                    inner
                        .into_iter()
                        .map(|(s, n)| (u128::from(s) * share, total, n)),
                );
            }
            other => entries.push((share, 1, other)),
        }
    }
    if entries.len() <= 1 {
        return entries.pop().map(|(_, _, n)| n);
    }
    let common = entries
        .iter()
        .try_fold(1u128, |l, (_, den, _)| l.checked_mul(*den / gcd(l, *den)));
    let mut weights: Vec<u128> = match common {
        Some(l) => entries.iter().map(|(n, d, _)| n * (l / d)).collect(),
        // Too many nested denominators: keep the proportions to 2^-40.
        None => entries.iter().map(|(n, d, _)| (n << 40) / d).collect(),
    };
    if entries.iter().any(|(_, den, _)| *den != 1) {
        // Only a flatten changes the scale; plain shares stay as written.
        let g = weights.iter().fold(0, |g, w| gcd(g, *w)).max(1);
        weights.iter_mut().for_each(|w| *w /= g);
    }
    let max = weights.iter().copied().max().unwrap_or(1);
    let limit = u128::from(u16::MAX);
    let children = entries
        .into_iter()
        .zip(weights)
        .map(|((_, _, n), w)| {
            let w = if max > limit { w * limit / max } else { w };
            (u16::try_from(w.max(1)).unwrap_or(u16::MAX), n)
        })
        .collect();
    Some(Node::Split { dir, children })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: u32) -> Node {
        Node::Pane(PaneId(n))
    }
    fn id(n: u32) -> PaneId {
        PaneId(n)
    }
    fn split(dir: Dir, children: Vec<(u16, Node)>) -> Node {
        Node::Split { dir, children }
    }
    fn tree(node: Node) -> Tree {
        Tree::from_node(node).expect("valid tree")
    }

    #[test]
    fn split_of_the_only_pane_makes_two_equal_children() {
        let mut t = Tree::new(id(0));
        t.split(id(0), id(1), Dir::Row).unwrap();
        assert_eq!(t.root(), &split(Dir::Row, vec![(1, p(0)), (1, p(1))]));
    }

    #[test]
    fn split_in_the_same_direction_halves_the_share() {
        let mut t = tree(split(Dir::Row, vec![(6, p(0)), (4, p(1))]));
        t.split(id(0), id(2), Dir::Row).unwrap();
        assert_eq!(
            t.root(),
            &split(Dir::Row, vec![(3, p(0)), (3, p(2)), (4, p(1))])
        );
    }

    #[test]
    fn split_of_a_share_of_one_doubles_the_shares_first() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (3, p(1))]));
        t.split(id(0), id(2), Dir::Row).unwrap();
        assert_eq!(
            t.root(),
            &split(Dir::Row, vec![(1, p(0)), (1, p(2)), (6, p(1))])
        );
    }

    #[test]
    fn split_across_nests_and_keeps_the_share() {
        let mut t = tree(split(Dir::Row, vec![(3, p(0)), (1, p(1))]));
        t.split(id(0), id(2), Dir::Col).unwrap();
        assert_eq!(
            t.root(),
            &split(
                Dir::Row,
                vec![(3, split(Dir::Col, vec![(1, p(0)), (1, p(2))])), (1, p(1))]
            )
        );
    }

    #[test]
    fn split_refuses_unknown_and_duplicate_ids() {
        let mut t = Tree::new(id(0));
        assert_eq!(
            t.split(id(9), id(1), Dir::Row),
            Err(TreeError::Unknown(id(9)))
        );
        assert_eq!(
            t.split(id(0), id(0), Dir::Row),
            Err(TreeError::Duplicate(id(0)))
        );
    }

    #[test]
    fn close_keeps_the_proportions_of_the_siblings() {
        let mut t = tree(split(Dir::Row, vec![(2, p(0)), (5, p(1)), (4, p(2))]));
        t.close(id(1)).unwrap();
        assert_eq!(t.root(), &split(Dir::Row, vec![(2, p(0)), (4, p(2))]));
    }

    #[test]
    fn close_down_to_one_child_removes_the_split_and_flattens() {
        let mut t = tree(split(
            Dir::Row,
            vec![
                (1, p(0)),
                (
                    1,
                    split(
                        Dir::Col,
                        vec![(1, p(1)), (1, split(Dir::Row, vec![(1, p(2)), (1, p(3))]))],
                    ),
                ),
            ],
        ));
        t.close(id(1)).unwrap();
        assert!(t.is_normal());
        assert_eq!(t.panes(), vec![id(0), id(2), id(3)]);
        assert_eq!(
            t.root(),
            &split(Dir::Row, vec![(2, p(0)), (1, p(2)), (1, p(3))])
        );
    }

    #[test]
    fn closing_the_last_pane_is_refused() {
        let mut t = Tree::new(id(0));
        assert_eq!(t.close(id(0)), Err(TreeError::Last));
        assert_eq!(t.close(id(1)), Err(TreeError::Unknown(id(1))));
    }

    #[test]
    fn split_then_close_restores_the_tree() {
        let mut t = Tree::new(id(0));
        let before = t.clone();
        t.split(id(0), id(1), Dir::Col).unwrap();
        t.close(id(1)).unwrap();
        assert_eq!(t, before);

        let mut t = tree(split(Dir::Row, vec![(3, p(0)), (2, p(1))]));
        let before = t.clone();
        t.split(id(1), id(2), Dir::Col).unwrap();
        t.close(id(2)).unwrap();
        assert_eq!(t, before);
    }

    #[test]
    fn only_keeps_one_pane() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (1, p(1))]));
        t.only(id(1)).unwrap();
        assert_eq!(t.root(), &p(1));
        assert_eq!(t.only(id(5)), Err(TreeError::Unknown(id(5))));
    }

    #[test]
    fn equalise_sets_every_share_to_one() {
        let mut t = tree(split(
            Dir::Row,
            vec![(5, p(0)), (2, split(Dir::Col, vec![(7, p(1)), (3, p(2))]))],
        ));
        t.equalise();
        assert_eq!(t.root().shape(), *t.root());
    }

    #[test]
    fn swap_exchanges_with_the_next_child_and_wraps() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (2, p(1)), (3, p(2))]));
        t.swap_next(id(2)).unwrap();
        assert_eq!(t.panes(), vec![id(2), id(1), id(0)]);
    }

    #[test]
    fn swap_twice_restores_two_children() {
        let mut t = tree(split(Dir::Col, vec![(1, p(0)), (4, p(1))]));
        let before = t.clone();
        t.swap_next(id(0)).unwrap();
        assert_ne!(t, before);
        t.swap_next(id(0)).unwrap();
        assert_eq!(t, before);
    }

    #[test]
    fn rotate_on_and_back_restores() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (2, p(1)), (3, p(2))]));
        let before = t.clone();
        t.rotate(id(1), true).unwrap();
        assert_eq!(t.panes(), vec![id(2), id(0), id(1)]);
        t.rotate(id(1), false).unwrap();
        assert_eq!(t, before);
    }

    #[test]
    fn move_to_edge_takes_the_whole_edge() {
        let mut t = tree(split(
            Dir::Row,
            vec![(1, p(0)), (1, split(Dir::Col, vec![(1, p(1)), (1, p(2))]))],
        ));
        t.move_to_edge(id(1), Side::Bottom).unwrap();
        let Node::Split { dir, children } = t.root() else {
            panic!("root must be a split");
        };
        assert_eq!(*dir, Dir::Col);
        assert_eq!(children.last().map(|(_, n)| n), Some(&p(1)));
        assert_eq!(t.panes(), vec![id(0), id(2), id(1)]);
        assert!(t.is_normal());
    }

    #[test]
    fn move_to_edge_along_the_root_joins_it() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (1, p(1)), (1, p(2))]));
        t.move_to_edge(id(2), Side::Left).unwrap();
        assert_eq!(t.panes(), vec![id(2), id(0), id(1)]);
        assert!(t.is_normal());
    }

    #[test]
    fn insert_at_edge_docks_with_the_share() {
        let mut t = tree(split(Dir::Row, vec![(1, p(0)), (1, p(1))]));
        t.insert_at_edge(id(2), Side::Right, 2).unwrap();
        assert_eq!(
            t.root(),
            &split(Dir::Row, vec![(1, p(0)), (1, p(1)), (2, p(2))])
        );
        let mut t = Tree::new(id(0));
        t.insert_at_edge(id(1), Side::Top, 1).unwrap();
        assert_eq!(t.root(), &split(Dir::Col, vec![(1, p(1)), (3, p(0))]));
    }

    #[test]
    fn reading_order_is_left_to_right_top_to_bottom() {
        let t = tree(split(
            Dir::Row,
            vec![(1, split(Dir::Col, vec![(1, p(3)), (1, p(1))])), (1, p(2))],
        ));
        assert_eq!(t.panes(), vec![id(3), id(1), id(2)]);
    }

    #[test]
    fn from_node_normalises_and_refuses_duplicates() {
        let messy = split(
            Dir::Row,
            vec![
                (0, split(Dir::Row, vec![(1, p(0)), (3, p(1))])),
                (2, split(Dir::Col, vec![(1, p(2))])),
            ],
        );
        let t = tree(messy);
        assert!(t.is_normal());
        // A zero share counts as 1; the inner 1:3 split is flattened in.
        assert_eq!(
            t.root(),
            &split(Dir::Row, vec![(1, p(0)), (3, p(1)), (8, p(2))])
        );
        assert!(Tree::from_node(split(Dir::Row, vec![(1, p(0)), (1, p(0))])).is_none());
        assert!(Tree::from_node(split(Dir::Row, vec![])).is_none());
    }
}
