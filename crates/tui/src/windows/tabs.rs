// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The tabs of the window system (SL-SPEC-012 WIN-4, WIN-13, TAB-2): which
//! one shows, the one shown before it, and the others. The tab that shows is
//! lent to its owner, who draws it and changes it; the set keeps the place of
//! each tab, so their numbers stay as the person made them.

use super::tab::Tab;

/// The tabs that do not show, and where the shown one is among them.
pub(crate) struct Tabs {
    /// One slot per tab, in order; the slot of the tab that shows is empty
    /// because its owner holds that tab.
    slots: Vec<Option<Tab>>,
    shown: usize,
    /// The tab shown before this one: where closing a tab returns (OPEN-5).
    before: Option<usize>,
    /// How many tabs were made: the number of the next (`Tab::numbered`).
    made: u16,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

impl Tabs {
    /// The set of one tab, the one shown.
    pub(crate) fn new() -> Self {
        Self {
            slots: vec![None],
            shown: 0,
            before: None,
            made: 1,
        }
    }

    /// A new tab of one pane holding `view`, with pane ids of its own.
    pub(crate) fn make(&mut self, view: Box<dyn crate::windows::view::View>) -> Tab {
        let tab = Tab::numbered(view, self.made);
        self.made = self.made.wrapping_add(1).max(1);
        tab
    }

    /// How many tabs there are, the shown one too.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// The index of the tab that shows.
    pub(crate) fn shown(&self) -> usize {
        self.shown
    }

    /// The tab at `index` when it does not show.
    pub(crate) fn hidden(&self, index: usize) -> Option<&Tab> {
        self.slots.get(index).and_then(Option::as_ref)
    }

    /// Calls `work` with every tab that does not show.
    pub(crate) fn each_hidden(&mut self, mut work: impl FnMut(&mut Tab)) {
        self.slots.iter_mut().flatten().for_each(&mut work);
    }

    /// Whether `test` holds for a tab that does not show.
    pub(crate) fn any_hidden(&self, test: impl Fn(&Tab) -> bool) -> bool {
        self.slots.iter().flatten().any(test)
    }

    /// Shows tab `index`: `current`, the tab that showed, takes its slot
    /// and the tab at `index` takes its place. False when there is no such
    /// tab or it already shows.
    pub(crate) fn show(&mut self, index: usize, current: &mut Tab) -> bool {
        let Some(next) = self.slots.get_mut(index).and_then(Option::take) else {
            return false;
        };
        self.slots[self.shown] = Some(std::mem::replace(current, next));
        self.before = Some(self.shown);
        self.shown = index;
        true
    }

    /// Shows the next tab, or the previous, around the end (TAB-2).
    pub(crate) fn cycle(&mut self, forward: bool, current: &mut Tab) -> bool {
        let n = self.len();
        if n < 2 {
            return false;
        }
        let index = if forward {
            (self.shown + 1) % n
        } else {
            (self.shown + n - 1) % n
        };
        self.show(index, current)
    }

    /// Adds `tab` after the shown one and shows it.
    pub(crate) fn add(&mut self, tab: Tab, current: &mut Tab) {
        let index = self.shown + 1;
        self.slots.insert(index, Some(tab));
        if self.before.is_some_and(|b| b >= index) {
            self.before = self.before.map(|b| b + 1);
        }
        self.show(index, current);
    }

    /// Closes the shown tab, which `current` holds, and shows the tab shown
    /// before it, or its neighbour. Returns the closed tab; None when it is
    /// the last tab, which is not closed (WIN-7).
    pub(crate) fn close_shown(&mut self, current: &mut Tab) -> Option<Tab> {
        if self.len() < 2 {
            return None;
        }
        let closed = self.shown;
        self.slots.remove(closed);
        let back = match self.before {
            Some(b) if b < closed => b,
            Some(b) if b > closed => b - 1,
            _ => closed.min(self.slots.len() - 1),
        };
        let next = self.slots[back].take().expect("a hidden tab");
        self.shown = back;
        self.before = None;
        Some(std::mem::replace(current, next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tab::tests::view;

    fn tab(name: &'static str) -> Tab {
        Tab::new(view(name))
    }

    fn shows(current: &Tab) -> &'static str {
        current.pane(current.focus()).map_or("", |p| p.view.name())
    }

    /// WIN-13, TAB-2: nine tabs and more, each shown by its number, the
    /// next and the previous around the end, and the numbers stay.
    #[test]
    fn tabs_are_shown_by_number_and_in_turn() {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let mut tabs = Tabs::new();
        let mut current = tab(names[0]);
        for name in &names[1..] {
            tabs.add(tab(name), &mut current);
        }
        assert_eq!(tabs.len(), 10);
        assert_eq!(shows(&current), "j");
        assert!(tabs.show(2, &mut current));
        assert_eq!(shows(&current), "c");
        assert!(!tabs.show(2, &mut current), "it shows already");
        assert!(tabs.cycle(false, &mut current));
        assert!(tabs.cycle(false, &mut current));
        assert_eq!(shows(&current), "a");
        assert!(tabs.cycle(false, &mut current), "around the start");
        assert_eq!(shows(&current), "j");
        assert!(tabs.cycle(true, &mut current), "around the end");
        assert_eq!((tabs.shown(), shows(&current)), (0, "a"));
        assert_eq!(
            tabs.hidden(4).map(shows),
            Some("e"),
            "a hidden tab keeps its place"
        );
    }

    /// WIN-7, OPEN-5: closing a tab shows the one shown before it; the last
    /// tab is not closed.
    #[test]
    fn closing_a_tab_returns_to_the_one_before() {
        let mut tabs = Tabs::new();
        let mut current = tab("a");
        tabs.add(tab("b"), &mut current);
        tabs.add(tab("c"), &mut current);
        tabs.show(0, &mut current);
        tabs.add(tab("new"), &mut current);
        assert_eq!((tabs.shown(), shows(&current)), (1, "new"));
        let closed = tabs.close_shown(&mut current).expect("closed");
        assert_eq!(shows(&closed), "new");
        assert_eq!((tabs.shown(), shows(&current)), (0, "a"), "back to a");
        assert_eq!(tabs.hidden(1).map(shows), Some("b"));
        tabs.close_shown(&mut current);
        tabs.close_shown(&mut current);
        assert_eq!(tabs.len(), 1);
        assert!(tabs.close_shown(&mut current).is_none(), "the last stays");
    }
}
