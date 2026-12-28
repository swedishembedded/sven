// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The borders between panes under the mouse (SL-SPEC-012 MOU-2, MOU-3): a
//! press on the column between panes side by side, or on a pane's title
//! rule, takes that border; a drag moves it with the pointer from where it
//! was taken, within the minimum sizes; a press and release on a title rule
//! with no movement is a click, which zooms the pane or ends the zoom.

use crate::app::App;
use crate::windows::{PaneId, Side};

/// A border taken by a press, until the release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BorderDrag {
    /// The pane whose border moves, and which of its borders.
    pane: PaneId,
    side: Side,
    /// Where the pointer took it.
    from: (u16, u16),
    /// How far the border has moved from where it was taken, outward from
    /// `pane` when positive.
    moved: i32,
    /// The press was on this pane's title rule: without a drag, a click.
    title: bool,
    /// The pointer moved since the press.
    dragged: bool,
}

impl App {
    /// A press of the left button at (`x`, `y`): takes the border there, when
    /// there is one. Whether it took it.
    pub(crate) fn border_press(&mut self, x: u16, y: u16) -> bool {
        let arranged = self.tab.arrange(self.ui.tab_area);
        let at = ratatui::layout::Position::new(x, y);
        let separator = arranged
            .separators
            .iter()
            .find(|s| s.contains(at))
            .and_then(|s| {
                arranged
                    .panes
                    .iter()
                    .find(|(_, r, _)| r.right() == s.x && y >= r.y && y < r.bottom())
                    .map(|(id, _, _)| (*id, Side::Right, false))
            });
        let title = || {
            arranged
                .panes
                .iter()
                .find(|(_, r, _)| y == r.y && x >= r.x && x < r.right())
                .map(|(id, _, _)| (*id, Side::Top, true))
        };
        let Some((pane, side, title)) = separator.or_else(title) else {
            return false;
        };
        self.ui.border_drag = Some(BorderDrag {
            pane,
            side,
            from: (x, y),
            moved: 0,
            title,
            dragged: false,
        });
        true
    }

    /// The pointer, the button held, is at (`x`, `y`): the border follows
    /// it as far as the minimum sizes let it. Whether a border is taken.
    pub(crate) fn border_drag_to(&mut self, x: u16, y: u16) -> bool {
        let Some(mut drag) = self.ui.border_drag else {
            return false;
        };
        drag.dragged |= (x, y) != drag.from;
        // Outward from the pane: right for its right border, up for its
        // top border.
        let wanted = match drag.side {
            Side::Right => i32::from(x) - i32::from(drag.from.0),
            _ => i32::from(drag.from.1) - i32::from(y),
        };
        let step = wanted - drag.moved;
        if step != 0 {
            let area = self.ui.tab_area;
            let cells = i32::from(self.tab.resize_pane(drag.pane, drag.side, step, area));
            drag.moved += cells * step.signum();
        }
        self.ui.border_drag = Some(drag);
        true
    }

    /// The release ends the drag; on a title rule with no drag it is a
    /// click: focus on that pane, and the zoom on or off (MOU-2). Whether
    /// a border was taken.
    pub(crate) fn border_release(&mut self) -> bool {
        let Some(drag) = self.ui.border_drag.take() else {
            return false;
        };
        if drag.title && !drag.dragged && (self.tab.len() > 1 || self.tab.zoomed()) {
            self.tab.set_focus(drag.pane);
            self.tab.toggle_zoom();
        }
        true
    }
}
