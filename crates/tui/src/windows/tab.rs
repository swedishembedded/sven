// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! One tab (SL-SPEC-012 WIN-4): a tree of panes, the view in each pane, the
//! pane in focus with the order in which panes had focus, and the zoom. It
//! knows views only by the contract (ARC-2): which view a pane holds is the
//! caller's business, and a pane holds any view (WIN-11).

use ratatui::layout::Rect;

use super::focus::neighbour;
use super::fold::{fold, Folded};
use super::resize::resize;
use super::solve::solve;
use super::tree::{Dir, Node, PaneId, Side, Tree, TreeError};
use super::view::View;

/// Where a new pane opens (OPEN-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    /// By the shape of the pane in focus (OPEN-3).
    Auto,
    /// Beside the pane in focus, on this side.
    Beside(Side),
    /// Across the whole far edge on this side: a dock (OPEN-4, T-02).
    Far(Side),
}

/// One pane: a view, and whether it keeps its subject (SEL-4).
pub(crate) struct Pane {
    pub id: PaneId,
    pub view: Box<dyn View>,
    pub pinned: bool,
}

/// How a tab is drawn in an area: each pane's rectangle, title row
/// included, and whether it is open or a title bar; the separators between
/// panes side by side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Arranged {
    pub panes: Vec<(PaneId, Rect, Folded)>,
    pub separators: Vec<Rect>,
    /// The tree did not fit and the tab is drawn as one stack (FOLD-1).
    pub folded: bool,
}

/// A tab.
pub(crate) struct Tab {
    tree: Tree,
    panes: Vec<Pane>,
    /// The panes, most recently focused first; the first has focus.
    recency: Vec<PaneId>,
    zoomed: bool,
    next: u32,
    /// The selection a person made last in a pane of the tab: what the
    /// other panes show (SEL-1).
    subject: Option<sven_interaction::actions::Selection>,
}

/// Why a command on the tab was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The last pane of a tab is not closed by a pane command.
    LastPane,
}

impl Tab {
    /// A tab of one pane holding `view`, the first tab.
    pub(crate) fn new(view: Box<dyn View>) -> Self {
        Self::numbered(view, 0)
    }

    /// The tab `number` of one pane holding `view`: its panes have ids no
    /// other tab's panes have, so work sent off for a pane comes back to
    /// that pane whichever tab shows (RSP-3).
    pub(crate) fn numbered(view: Box<dyn View>, number: u16) -> Self {
        let first = u32::from(number) << 16;
        let id = PaneId(first);
        Self {
            tree: Tree::new(id),
            panes: vec![Pane {
                id,
                view,
                pinned: false,
            }],
            recency: vec![id],
            zoomed: false,
            next: first + 1,
            subject: None,
        }
    }

    /// The tab's subject: the selection a person made last (SEL-1).
    pub(crate) fn subject(&self) -> Option<&sven_interaction::actions::Selection> {
        self.subject.as_ref()
    }

    /// Sets the tab's subject.
    pub(crate) fn set_subject(&mut self, subject: sven_interaction::actions::Selection) {
        self.subject = Some(subject);
    }

    /// Pins pane `id`, or unpins it; whether it is pinned now (SEL-4).
    pub(crate) fn toggle_pin(&mut self, id: PaneId) -> bool {
        self.pane_mut(id).is_some_and(|p| {
            p.pinned = !p.pinned;
            p.pinned
        })
    }

    pub(crate) fn focus(&self) -> PaneId {
        self.recency[0]
    }

    pub(crate) fn zoomed(&self) -> bool {
        self.zoomed
    }

    pub(crate) fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub(crate) fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    /// The panes in reading order (ACC-3).
    pub(crate) fn order(&self) -> Vec<PaneId> {
        self.tree.panes()
    }

    pub(crate) fn len(&self) -> usize {
        self.panes.len()
    }

    /// The pane that holds a view of `name`: of several, the one that had
    /// focus last (OPEN-1).
    pub(crate) fn find(&self, name: &str) -> Option<PaneId> {
        self.recency
            .iter()
            .copied()
            .find(|id| self.pane(*id).is_some_and(|p| p.view.name() == name))
    }

    /// Takes the view out of pane `id`, to lend it a context; give it back
    /// with [`Tab::put`].
    pub(crate) fn take(&mut self, id: PaneId) -> Option<Box<dyn View>> {
        let pane = self.pane_mut(id)?;
        let placeholder: Box<dyn View> = Box::new(Taken);
        Some(std::mem::replace(&mut pane.view, placeholder))
    }

    pub(crate) fn put(&mut self, id: PaneId, view: Box<dyn View>) {
        if let Some(pane) = self.pane_mut(id) {
            pane.view = view;
        }
    }

    fn min_of(&self) -> impl Fn(PaneId) -> (u16, u16) + '_ {
        move |id| self.pane(id).map_or((1, 1), |p| p.view.min_size())
    }

    /// How the tab is drawn in `area` (WIN-3, FOLD-1, WIN-8).
    pub(crate) fn arrange(&self, area: Rect) -> Arranged {
        if self.zoomed {
            return Arranged {
                panes: vec![(self.focus(), area, Folded::Open)],
                separators: Vec::new(),
                folded: false,
            };
        }
        match solve(&self.tree, area, self.min_of()) {
            Ok(layout) => Arranged {
                panes: layout
                    .panes
                    .into_iter()
                    .map(|(id, r)| (id, r, Folded::Open))
                    .collect(),
                separators: layout.separators,
                folded: false,
            },
            Err(_) => Arranged {
                panes: fold(
                    &self.order(),
                    self.focus(),
                    &self.recency,
                    area,
                    |id| self.min_of()(id).1,
                    |_| 1,
                ),
                separators: Vec::new(),
                folded: true,
            },
        }
    }

    /// Puts focus on `id`; a move of focus ends the zoom (WIN-8).
    pub(crate) fn set_focus(&mut self, id: PaneId) {
        if !self.tree.contains(id) {
            return;
        }
        if id != self.focus() {
            self.zoomed = false;
        }
        self.recency.retain(|p| *p != id);
        self.recency.insert(0, id);
    }

    /// Opens `view` in a new pane at `placement`, with `share` hundredths of
    /// the length it splits, and puts focus on it (OPEN-1 to OPEN-4).
    pub(crate) fn open(
        &mut self,
        view: Box<dyn View>,
        placement: Placement,
        share: u16,
        area: Rect,
    ) -> PaneId {
        let id = PaneId(self.next);
        self.next += 1;
        let focus = self.focus();
        let side = match placement {
            Placement::Auto => auto_side(
                self.arrange(area)
                    .panes
                    .iter()
                    .find(|p| p.0 == focus)
                    .map(|p| p.1),
                self.min_of()(focus),
                view.min_size(),
            ),
            Placement::Beside(side) | Placement::Far(side) => side,
        };
        let root = match placement {
            Placement::Far(_) => dock(self.tree.root(), id, side, share),
            _ => beside(self.tree.root(), focus, id, side, share),
        };
        if let Some(tree) = Tree::from_node(root) {
            self.tree = tree;
            self.panes.push(Pane {
                id,
                view,
                pinned: false,
            });
            self.zoomed = false;
            self.set_focus(id);
        }
        id
    }

    /// Closes pane `id`: its siblings take its room in proportion, and focus
    /// goes to the pane that had it last (WIN-7). The last pane is not
    /// closed. Returns the view of the closed pane.
    pub(crate) fn close(&mut self, id: PaneId) -> Result<Box<dyn View>, Refused> {
        match self.tree.close(id) {
            Ok(()) => {}
            Err(TreeError::Last) => return Err(Refused::LastPane),
            Err(_) => return Err(Refused::LastPane),
        }
        self.recency.retain(|p| *p != id);
        self.zoomed = false;
        let at = self
            .panes
            .iter()
            .position(|p| p.id == id)
            .expect("a pane of the tree");
        Ok(self.panes.remove(at).view)
    }

    /// Focus by direction (FOC-2) in the arrangement for `area`.
    pub(crate) fn focus_toward(&mut self, side: Side, area: Rect) -> bool {
        let arranged = self.arrange(area);
        let rects: Vec<(PaneId, Rect)> =
            arranged.panes.iter().map(|(id, r, _)| (*id, *r)).collect();
        let from = self.focus();
        let next = if arranged.folded {
            // The fold is one stack: up and down move along it (FOLD-3).
            let order = self.order();
            let at = order.iter().position(|p| *p == from).unwrap_or(0);
            match side {
                Side::Top if at > 0 => Some(order[at - 1]),
                Side::Bottom => order.get(at + 1).copied(),
                _ => None,
            }
        } else {
            neighbour(&rects, from, side, &self.recency[1..])
        };
        match next {
            Some(id) => {
                self.set_focus(id);
                true
            }
            None => false,
        }
    }

    /// Focus on the next pane in reading order, or the previous, around the
    /// end.
    pub(crate) fn focus_cycle(&mut self, forward: bool) {
        let order = self.order();
        let at = order.iter().position(|p| *p == self.focus()).unwrap_or(0);
        let n = order.len();
        let next = if forward {
            (at + 1) % n
        } else {
            (at + n - 1) % n
        };
        self.set_focus(order[next]);
    }

    /// Focus on the pane that had it before this one.
    pub(crate) fn focus_last(&mut self) {
        if let Some(&id) = self.recency.get(1) {
            self.set_focus(id);
        }
    }

    /// Splits the pane in focus with `view`, a second view of the same name
    /// (WIN-6).
    pub(crate) fn split(&mut self, view: Box<dyn View>, dir: Dir) -> PaneId {
        let id = PaneId(self.next);
        self.next += 1;
        let focus = self.focus();
        if self.tree.split(focus, id, dir).is_ok() {
            self.panes.push(Pane {
                id,
                view,
                pinned: false,
            });
            self.zoomed = false;
            self.set_focus(id);
        }
        id
    }

    /// Closes every pane but the one in focus; returns their views.
    pub(crate) fn only(&mut self) -> Vec<Box<dyn View>> {
        let keep = self.focus();
        let _ = self.tree.only(keep);
        self.recency.retain(|p| *p == keep);
        self.zoomed = false;
        let (kept, closed): (Vec<Pane>, Vec<Pane>) =
            self.panes.drain(..).partition(|p| p.id == keep);
        self.panes = kept;
        closed.into_iter().map(|p| p.view).collect()
    }

    pub(crate) fn equalise(&mut self) {
        self.tree.equalise();
    }

    pub(crate) fn swap(&mut self) {
        let _ = self.tree.swap_next(self.focus());
    }

    pub(crate) fn rotate(&mut self, forward: bool) {
        let _ = self.tree.rotate(self.focus(), forward);
    }

    pub(crate) fn move_to_edge(&mut self, side: Side) {
        let _ = self.tree.move_to_edge(self.focus(), side);
        self.zoomed = false;
    }

    /// Zoom: the pane in focus alone in the tab's area; the tree does not
    /// change (WIN-8).
    pub(crate) fn toggle_zoom(&mut self) {
        self.zoomed = !self.zoomed && self.len() > 1;
    }

    /// Moves a border of the pane in focus by `delta` cells on `side`,
    /// within the minimum sizes (WIN-9). Returns the cells moved.
    pub(crate) fn resize(&mut self, side: Side, delta: i32, area: Rect) -> u16 {
        self.resize_pane(self.focus(), side, delta, area)
    }

    /// Moves the border on `side` of pane `id` by `delta` cells, within the
    /// minimum sizes: a border dragged with the mouse (MOU-3). Returns how
    /// far it moved.
    pub(crate) fn resize_pane(&mut self, id: PaneId, side: Side, delta: i32, area: Rect) -> u16 {
        let min: Vec<(PaneId, (u16, u16))> = self
            .panes
            .iter()
            .map(|p| (p.id, p.view.min_size()))
            .collect();
        let lookup = move |id: PaneId| {
            min.iter()
                .find(|(p, _)| *p == id)
                .map_or((1, 1), |(_, m)| *m)
        };
        resize(&mut self.tree, id, side, delta, area, lookup).unwrap_or(0)
    }

    /// The tab's arrangement as a layout: its tree, each pane named by its
    /// view (LAY-1). It holds no conversation and no content (LAY-2).
    pub(crate) fn layout(&self) -> sven_frontend::Layout {
        use sven_frontend::Layout;
        fn walk(tab: &Tab, node: &Node, share: u16) -> Layout {
            match node {
                Node::Pane(id) => Layout::View {
                    view: tab.pane(*id).map_or("", |p| p.view.name()).into(),
                    share,
                },
                Node::Split { dir, children } => {
                    let children = children.iter().map(|(s, c)| walk(tab, c, *s)).collect();
                    match dir {
                        Dir::Row => Layout::Row {
                            row: children,
                            share,
                        },
                        Dir::Col => Layout::Col {
                            col: children,
                            share,
                        },
                    }
                }
            }
        }
        walk(self, self.tree.root(), 1)
    }

    /// Arranges the tab as `layout` (LAY-5): the first pane of each view it
    /// names keeps its view and that view's state, `make` makes the views
    /// it lacks, and the panes it does not name close; their views are
    /// returned. A view `make` cannot make is left out. The tab keeps its
    /// focus when that pane stays, and the zoom ends.
    pub(crate) fn apply(
        &mut self,
        layout: &sven_frontend::Layout,
        make: &mut dyn FnMut(&str) -> Option<Box<dyn View>>,
    ) -> Vec<Box<dyn View>> {
        let mut unused = self.order();
        let Some(node) = self.build(layout, &mut unused, make) else {
            return Vec::new();
        };
        let Some(tree) = Tree::from_node(node) else {
            return Vec::new();
        };
        self.tree = tree;
        let mut closed = Vec::new();
        for id in unused {
            if let Some(at) = self.panes.iter().position(|p| p.id == id) {
                closed.push(self.panes.remove(at).view);
            }
        }
        // Every pane is in the order of focus: the kept ones as they were,
        // the made ones after them, in reading order.
        let present = self.tree.panes();
        self.recency.retain(|id| present.contains(id));
        for id in present {
            if !self.recency.contains(&id) {
                self.recency.push(id);
            }
        }
        self.zoomed = false;
        closed
    }

    /// The node for `layout`, taking panes of `unused` by their views' names
    /// and making the others.
    fn build(
        &mut self,
        layout: &sven_frontend::Layout,
        unused: &mut Vec<PaneId>,
        make: &mut dyn FnMut(&str) -> Option<Box<dyn View>>,
    ) -> Option<Node> {
        use sven_frontend::Layout;
        let (dir, children) = match layout {
            Layout::View { view, .. } => {
                let kept = unused
                    .iter()
                    .position(|id| self.pane(*id).is_some_and(|p| p.view.name() == view));
                let id = match kept {
                    Some(at) => unused.remove(at),
                    None => {
                        let made = make(view)?;
                        let id = PaneId(self.next);
                        self.next += 1;
                        self.panes.push(Pane {
                            id,
                            view: made,
                            pinned: false,
                        });
                        id
                    }
                };
                return Some(Node::Pane(id));
            }
            Layout::Row { row, .. } => (Dir::Row, row),
            Layout::Col { col, .. } => (Dir::Col, col),
        };
        let children: Vec<(u16, Node)> = children
            .iter()
            .filter_map(|c| Some((c.share(), self.build(c, unused, make)?)))
            .collect();
        match children.len() {
            0 => None,
            1 => children.into_iter().next().map(|(_, n)| n),
            _ => Some(Node::Split { dir, children }),
        }
    }

    /// The shape of the tree.
    pub(crate) fn shape(&self) -> &Node {
        self.tree.root()
    }

    /// Whether a pane is on the far edge `side` of the tab: the resize mode
    /// moves its other border (WIN-9a).
    pub(crate) fn at_edge(&self, side: Side, area: Rect) -> bool {
        let arranged = self.arrange(area);
        arranged
            .panes
            .iter()
            .find(|p| p.0 == self.focus())
            .is_some_and(|(_, r, _)| match side {
                Side::Right => r.x + r.width >= area.x + area.width,
                Side::Bottom => r.y + r.height >= area.y + area.height,
                Side::Left => r.x <= area.x,
                Side::Top => r.y <= area.y,
            })
    }
}

/// The side a new pane opens on by the shape of the pane in focus (OPEN-3):
/// side by side when it has at least twice as many columns as rows and both
/// halves keep their minimum widths; stacked otherwise.
fn auto_side(focused: Option<Rect>, min_focus: (u16, u16), min_new: (u16, u16)) -> Side {
    let Some(r) = focused else {
        return Side::Right;
    };
    let rows = r.height.saturating_sub(1);
    let halves_fit = r.width.saturating_sub(1) >= min_focus.0 + min_new.0;
    if r.width >= rows.saturating_mul(2) && halves_fit {
        Side::Right
    } else {
        Side::Bottom
    }
}

/// `root` with `new` beside `target` on `side`, given `share` hundredths of
/// the target's room.
fn beside(node: &Node, target: PaneId, new: PaneId, side: Side, share: u16) -> Node {
    let share = u32::from(share.clamp(1, 99));
    let pair = |t: (u32, Node), n: (u32, Node)| if side.is_first() { [n, t] } else { [t, n] };
    match node {
        Node::Pane(id) if *id == target => Node::Split {
            dir: side.dir(),
            children: fit(
                pair((100 - share, Node::Pane(target)), (share, Node::Pane(new))).to_vec(),
            ),
        },
        Node::Pane(id) => Node::Pane(*id),
        Node::Split { dir, children }
            if *dir == side.dir()
                && children
                    .iter()
                    .any(|(_, c)| matches!(c, Node::Pane(id) if *id == target)) =>
        {
            // The target gives `share` of its own room; its siblings keep
            // theirs.
            let mut out = Vec::new();
            for (s, child) in children {
                let s = u32::from(*s) * 100;
                if matches!(child, Node::Pane(id) if *id == target) {
                    let given = (s * share / 100).max(1);
                    out.extend(pair((s - given, child.clone()), (given, Node::Pane(new))));
                } else {
                    out.push((s, child.clone()));
                }
            }
            Node::Split {
                dir: *dir,
                children: fit(out),
            }
        }
        Node::Split { dir, children } => Node::Split {
            dir: *dir,
            children: children
                .iter()
                .map(|(s, c)| (*s, beside(c, target, new, side, share as u16)))
                .collect(),
        },
    }
}

/// Shares as whole numbers of 1 or more that fit a `u16`, in the same
/// proportions as far as whole numbers allow: divided by their greatest
/// common divisor, then scaled down when still too large.
fn fit(shares: Vec<(u32, Node)>) -> Vec<(u16, Node)> {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 {
            a
        } else {
            gcd(b, a % b)
        }
    }
    let common = shares
        .iter()
        .fold(0, |g, (s, _)| gcd(g, (*s).max(1)))
        .max(1);
    let largest = shares.iter().map(|(s, _)| *s / common).max().unwrap_or(1);
    let scale = largest.div_ceil(u32::from(u16::MAX)).max(1);
    shares
        .into_iter()
        .map(|(s, n)| {
            (
                u16::try_from((s / common / scale).max(1)).unwrap_or(u16::MAX),
                n,
            )
        })
        .collect()
}

/// `root` with `new` across the whole far edge `side`, given `share`
/// hundredths of the tab's length (OPEN-4).
fn dock(root: &Node, new: PaneId, side: Side, share: u16) -> Node {
    let share = u32::from(share.clamp(1, 99));
    let entry = |s: u32| (u16::try_from(s).unwrap_or(u16::MAX).max(1), Node::Pane(new));
    match root {
        Node::Split { dir, children } if *dir == side.dir() => {
            let total: u32 = children.iter().map(|(s, _)| u32::from(*s)).sum();
            // The dock gets `share` of the whole: share / (100 - share) of the rest.
            let given = (total * share / (100 - share)).max(1);
            let mut wide: Vec<(u32, Node)> = children
                .iter()
                .map(|(s, c)| (u32::from(*s), c.clone()))
                .collect();
            if side.is_first() {
                wide.insert(0, (given, Node::Pane(new)));
            } else {
                wide.push((given, Node::Pane(new)));
            }
            Node::Split {
                dir: *dir,
                children: fit(wide),
            }
        }
        other => {
            let rest = (u16::try_from(100 - share).unwrap_or(1), other.clone());
            let children = if side.is_first() {
                vec![entry(share), rest]
            } else {
                vec![rest, entry(share)]
            };
            Node::Split {
                dir: side.dir(),
                children,
            }
        }
    }
}

/// What a pane holds while its view is lent out: never drawn or asked.
struct Taken;

impl View for Taken {
    fn name(&self) -> &'static str {
        ""
    }
    fn title(&self, _cx: &super::view::ViewContext) -> super::view::Title {
        super::view::Title::default()
    }
    fn min_size(&self) -> (u16, u16) {
        (1, 1)
    }
    fn scope(&self) -> crate::keymap::Scope {
        crate::keymap::Scope::Global
    }
    fn draw(
        &mut self,
        _area: Rect,
        _buf: &mut ratatui::buffer::Buffer,
        _cx: &super::view::ViewContext,
        _focused: bool,
    ) -> Option<ratatui::layout::Position> {
        None
    }
    fn act(
        &mut self,
        _action: &crate::keys::Action,
        _cx: &super::view::ViewContext,
    ) -> super::view::Reply {
        super::view::Reply::NotMine
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A view of a name and a minimum size, for the tab's tests.
    struct Plain(&'static str, (u16, u16));

    impl View for Plain {
        fn name(&self) -> &'static str {
            self.0
        }
        fn title(&self, _cx: &super::super::view::ViewContext) -> super::super::view::Title {
            super::super::view::Title::default()
        }
        fn min_size(&self) -> (u16, u16) {
            self.1
        }
        fn scope(&self) -> crate::keymap::Scope {
            crate::keymap::Scope::Global
        }
        fn draw(
            &mut self,
            _area: Rect,
            _buf: &mut ratatui::buffer::Buffer,
            _cx: &super::super::view::ViewContext,
            _focused: bool,
        ) -> Option<ratatui::layout::Position> {
            None
        }
        fn act(
            &mut self,
            _action: &crate::keys::Action,
            _cx: &super::super::view::ViewContext,
        ) -> super::super::view::Reply {
            super::super::view::Reply::NotMine
        }
    }

    /// A view named `name`, for the tests of the window system.
    pub(in crate::windows) fn view(name: &'static str) -> Box<dyn View> {
        Box::new(Plain(name, (20, 3)))
    }

    /// LAY-5: applying a layout keeps the first pane of each view it names,
    /// makes the views it lacks, closes the others and returns their views;
    /// the tab's layout is then the one applied.
    #[test]
    fn a_layout_keeps_the_views_it_names_and_makes_the_others() {
        let area = Rect::new(0, 0, 160, 40);
        let mut tab = Tab::new(view("chat"));
        let work = tab.open(view("work"), Placement::Auto, 50, area);
        tab.open(view("attention"), Placement::Auto, 50, area);
        tab.set_focus(work);
        let review = crate::windows::layout::builtins()[2].1.clone();
        let mut made = Vec::new();
        let closed = tab.apply(&review, &mut |name| {
            made.push(name.to_string());
            Some(view(if name == "changes" {
                "changes"
            } else {
                "other"
            }))
        });
        assert_eq!(made, ["changes"], "only what it lacked");
        let closed: Vec<&str> = closed.iter().map(|v| v.name()).collect();
        assert_eq!(closed, ["attention"]);
        assert_eq!(tab.layout(), review);
        assert_eq!(tab.find("work"), Some(work), "the work pane is the same");
        assert!(tab.find("changes").is_some(), "a made pane is found");
        assert_eq!(tab.focus(), work, "focus stays");

        let chat = crate::windows::layout::builtins()[0].1.clone();
        let closed = tab.apply(&chat, &mut |_| None);
        assert_eq!(closed.len(), 2);
        assert_eq!(tab.layout(), chat);
        assert_eq!(tab.len(), 1);
    }

    const WIDE: Rect = Rect {
        x: 0,
        y: 0,
        width: 120,
        height: 40,
    };

    /// OPEN-3: a wide pane splits side by side, a tall one stacked; the new
    /// pane has focus.
    #[test]
    fn a_view_opens_beside_the_pane_in_focus_by_its_shape() {
        let mut tab = Tab::new(view("chat"));
        let work = tab.open(view("work"), Placement::Auto, 50, WIDE);
        assert_eq!(tab.focus(), work);
        let a = tab.arrange(WIDE);
        assert_eq!(a.panes.len(), 2);
        assert_eq!(a.panes[0].1.y, a.panes[1].1.y, "side by side");
        let changes = tab.open(view("changes"), Placement::Auto, 50, WIDE);
        let a = tab.arrange(WIDE);
        let (w, c) = (
            a.panes.iter().find(|p| p.0 == work).unwrap().1,
            a.panes.iter().find(|p| p.0 == changes).unwrap().1,
        );
        assert_eq!(w.x, c.x, "a pane of 59 columns and 39 rows splits stacked");
        assert_eq!(tab.find("work"), Some(work));
    }

    /// OPEN-4: a dock spans the whole bottom edge with its share.
    #[test]
    fn a_dock_spans_the_far_edge_with_its_share() {
        let mut tab = Tab::new(view("chat"));
        tab.open(view("work"), Placement::Auto, 50, WIDE);
        let log = tab.open(view("activity"), Placement::Far(Side::Bottom), 30, WIDE);
        let a = tab.arrange(WIDE);
        let r = a.panes.iter().find(|p| p.0 == log).unwrap().1;
        assert_eq!((r.x, r.width), (0, 120), "across the whole width");
        assert_eq!(r.y + r.height, 40, "at the bottom");
        assert!(
            (11..=13).contains(&r.height),
            "about 30 % of 40 rows: {r:?}"
        );
    }

    /// WIN-7: closing gives the room back and focus to the pane that had it
    /// last; the last pane is not closed.
    #[test]
    fn closing_returns_focus_to_the_last_pane_and_keeps_the_last_one() {
        let mut tab = Tab::new(view("chat"));
        let chat = tab.focus();
        let work = tab.open(view("work"), Placement::Auto, 50, WIDE);
        tab.open(view("changes"), Placement::Auto, 50, WIDE);
        tab.set_focus(work);
        let closed = tab.close(work).expect("closed");
        assert_eq!(closed.name(), "work");
        assert_ne!(tab.focus(), work);
        tab.close(tab.focus()).expect("closed");
        assert_eq!(tab.focus(), chat);
        assert_eq!(tab.close(chat).err(), Some(Refused::LastPane));
    }

    /// FOC-2, WIN-8: focus moves by direction and back; zoom draws the pane
    /// alone and a move of focus ends it.
    #[test]
    fn focus_moves_by_direction_and_a_move_ends_the_zoom() {
        let mut tab = Tab::new(view("chat"));
        let chat = tab.focus();
        let work = tab.open(view("work"), Placement::Auto, 50, WIDE);
        assert!(tab.focus_toward(Side::Left, WIDE));
        assert_eq!(tab.focus(), chat);
        assert!(tab.focus_toward(Side::Right, WIDE));
        assert_eq!(tab.focus(), work);
        tab.toggle_zoom();
        assert_eq!(tab.arrange(WIDE).panes, vec![(work, WIDE, Folded::Open)]);
        tab.focus_last();
        assert!(!tab.zoomed());
        assert_eq!(tab.arrange(WIDE).panes.len(), 2);
    }

    /// FOLD-1: a tab that does not fit is drawn as a stack with the focus
    /// open.
    #[test]
    fn a_tab_that_does_not_fit_folds_with_the_focus_open() {
        let mut tab = Tab::new(view("chat"));
        tab.open(view("work"), Placement::Beside(Side::Right), 50, WIDE);
        tab.open(view("changes"), Placement::Beside(Side::Right), 50, WIDE);
        let small = Rect::new(0, 0, 40, 8);
        let a = tab.arrange(small);
        assert!(a.folded);
        let open: Vec<_> = a
            .panes
            .iter()
            .filter(|p| p.2 == Folded::Open)
            .map(|p| p.0)
            .collect();
        assert!(open.contains(&tab.focus()));
    }
}
