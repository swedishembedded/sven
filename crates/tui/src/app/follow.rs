// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following the work of
// autonomous agents across every surface, for its clients. If your team
// needs expertise in terminal interfaces for agent runtimes then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The selection that follows (SL-SPEC-012 section 12): what a person
//! selects in the pane in focus becomes the tab's subject, and every other
//! pane that is not pinned shows it. Only a person's key or click publishes
//! (SEL-1); a pane that follows publishes nothing (SEL-5).

use sven_interaction::actions::Selection;

use crate::app::App;
use crate::windows::PaneId;

/// The pane in focus and its selection before a person's key or click.
pub(crate) type Before = (PaneId, Option<Selection>);

impl App {
    /// The selection the view of pane `id` is on: the chat's highlighted
    /// call, or the view's own.
    pub(crate) fn selection_of(&mut self, id: PaneId) -> Option<Selection> {
        if Some(id) == self.chat_pane() {
            return self
                .highlighted_call()
                .map(|call_id| Selection::Tool { call_id });
        }
        self.with_pane(id, |v, cx| v.selection(cx)).flatten()
    }

    /// What `publish_selection` compares with, taken before a person's key
    /// or click.
    pub(crate) fn before_input(&mut self) -> Before {
        let id = self.focused_pane();
        (id, self.selection_of(id))
    }

    /// After a person's key or click: when it moved the cursor of the view
    /// in focus onto another selection, that is the tab's subject, and the
    /// other panes show it (SEL-1, SEL-2). Focus moving to another pane
    /// selects nothing.
    pub(crate) fn publish_selection(&mut self, before: Before) {
        let (id, was) = before;
        if self.focused_pane() != id {
            return;
        }
        let Some(now) = self.selection_of(id) else {
            return;
        };
        if Some(&now) == was.as_ref() || Some(&now) == self.tab.subject() {
            return;
        }
        self.tab.set_subject(now);
        if self.tui_config.windows.follow {
            for pane in self.tab.order() {
                if pane != id {
                    self.follow_in(pane);
                }
            }
        }
    }

    /// Pane `id` shows the tab's subject, unless it is pinned (SEL-4).
    pub(crate) fn follow_in(&mut self, id: PaneId) {
        let Some(subject) = self.tab.subject().cloned() else {
            return;
        };
        if self.tab.pane(id).is_none_or(|p| p.pinned) {
            return;
        }
        if Some(id) == self.chat_pane() {
            // The chat scrolls to the first call of the selection, when it
            // shows one (SEL-3).
            let first = self
                .active_snapshot()
                .and_then(|s| s.calls_of(&subject).into_iter().next());
            if let Some(call) = first {
                self.show_call(&call);
            }
            return;
        }
        self.with_pane(id, |v, cx| v.follow(&subject, cx));
    }

    /// Pins the pane in focus, or unpins it; unpinned, it shows the subject
    /// at once (SEL-4).
    pub(crate) fn toggle_pin(&mut self) {
        let id = self.focused_pane();
        if !self.tab.toggle_pin(id) && self.tui_config.windows.follow {
            self.follow_in(id);
        }
    }
}
