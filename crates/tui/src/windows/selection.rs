// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Text areas and the selection in them (SL-SPEC-012 sections 14.2 to
//! 14.4). A view gives the rectangles of its area that show text, each with
//! the lines it shows as text and which line each row shows; the window
//! system selects in one of them by positions in the text, draws the
//! selection and copies the text, for every view alike (TXT-4). It knows
//! nothing of what the text is.

use ratatui::{buffer::Buffer, layout::Rect, style::Modifier};

use crate::width_utils::display_width;

/// A rectangle of a view that shows lines of text a person can select
/// (TXT-1): the lines as text, not as cells (TXT-2), and the line each row
/// of the rectangle shows, from `first` on, one line a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextArea {
    pub rect: Rect,
    pub lines: Vec<String>,
    /// The line the rectangle's top row shows.
    pub first: usize,
    /// The column of the rectangle where the text starts: the marks a view
    /// draws before its text are not part of it (TXT-2).
    pub indent: u16,
    /// Columns more before each line's text, beyond `indent`: the indent of
    /// a row of a tree. Empty when every line starts at `indent`.
    pub margins: Vec<u16>,
}

/// A position in a text area's text: a line and a display column in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct At {
    pub line: usize,
    pub column: usize,
}

impl TextArea {
    /// The position under the cell (`x`, `y`), held to the area: a point
    /// outside it is the nearest position of it (SLC-1).
    pub(crate) fn at(&self, x: u16, y: u16) -> At {
        let top = self.rect.y;
        let bottom = top + self.rect.height.saturating_sub(1);
        let row = y.clamp(top, bottom) - top;
        let line = (self.first + usize::from(row)).min(self.lines.len().saturating_sub(1));
        let left = self.rect.x + self.left(line);
        let column = usize::from(x.saturating_sub(left));
        let width = self.lines.get(line).map_or(0, |l| display_width(l));
        At {
            line,
            column: column.min(width),
        }
    }

    /// The column of the rectangle where `line`'s text starts.
    pub(crate) fn left(&self, line: usize) -> u16 {
        self.indent + self.margins.get(line).copied().unwrap_or(0)
    }

    /// Whether the cell (`x`, `y`) is in the area.
    pub(crate) fn contains(&self, x: u16, y: u16) -> bool {
        self.rect.contains(ratatui::layout::Position::new(x, y))
    }
}

/// The selection of one pane: anchor and end in one text area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    pub pane: crate::windows::PaneId,
    /// Which of the pane's text areas.
    pub area: usize,
    pub anchor: At,
    pub end: At,
    /// The button is still down.
    pub dragging: bool,
}

impl Selection {
    /// Its two ends, the first first.
    pub(crate) fn ordered(&self) -> (At, At) {
        if self.anchor <= self.end {
            (self.anchor, self.end)
        } else {
            (self.end, self.anchor)
        }
    }

    /// Whether it selects nothing: a press and a release at one place.
    pub(crate) fn is_empty(&self) -> bool {
        self.anchor == self.end
    }
}

/// The part of `line` from display column `from` to `to`.
fn columns(line: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    for c in line.chars() {
        let w = display_width(c.encode_utf8(&mut [0; 4]));
        if col >= from && col < to {
            out.push(c);
        }
        col += w;
    }
    out
}

/// The text from `start` to `end` of `lines`: the lines joined by a line
/// feed, the first and the last cut at the ends, with no spaces the screen
/// added at their ends (CPY-1).
pub(crate) fn text(lines: &[String], start: At, end: At) -> String {
    let mut out = Vec::new();
    for line in start.line..=end.line.min(lines.len().saturating_sub(1)) {
        let Some(l) = lines.get(line) else { break };
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line {
            end.column
        } else {
            usize::MAX
        };
        out.push(columns(l, from, to).trim_end().to_string());
    }
    out.join("\n")
}

/// Draws `selection` over `area` in reverse video, which `NO_COLOR` keeps
/// (SLC-5).
pub(crate) fn highlight(buf: &mut Buffer, area: &TextArea, start: At, end: At) {
    for row in 0..area.rect.height {
        let line = area.first + usize::from(row);
        if line < start.line || line > end.line || line >= area.lines.len() {
            continue;
        }
        let width = display_width(&area.lines[line]);
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line { end.column } else { width };
        for col in from..to.min(width) {
            let x = area.rect.x + area.left(line) + u16::try_from(col).unwrap_or(u16::MAX);
            if x >= area.rect.x + area.rect.width {
                break;
            }
            let y = area.rect.y + row;
            let cell = &mut buf[(x, y)];
            cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(lines: &[&str], first: usize) -> TextArea {
        TextArea {
            rect: Rect::new(10, 5, 20, 3),
            lines: lines.iter().map(|l| (*l).to_string()).collect(),
            first,
            indent: 2,
            margins: Vec::new(),
        }
    }

    /// TXT-2, SLC-1: a cell maps to a position in the text, past the marks
    /// before it; a point outside the area is held to its nearest position.
    #[test]
    fn a_cell_is_a_position_in_the_text_held_to_its_area() {
        let a = area(&["alpha", "beta", "gamma", "delta"], 1);
        assert_eq!(a.at(12, 5), At { line: 1, column: 0 });
        assert_eq!(a.at(14, 6), At { line: 2, column: 2 });
        assert_eq!(
            a.at(40, 6),
            At { line: 2, column: 5 },
            "past the end of the line"
        );
        assert_eq!(a.at(14, 99), At { line: 3, column: 2 }, "below the area");
        assert_eq!(
            a.at(0, 0),
            At { line: 1, column: 0 },
            "above and left of it"
        );
    }

    /// TXT-2: a row of a tree starts its text after its own indent.
    #[test]
    fn a_row_s_text_starts_after_its_margin() {
        let mut a = area(&["root", "child"], 0);
        a.margins = vec![0, 2];
        assert_eq!(a.at(12, 5), At { line: 0, column: 0 });
        assert_eq!(
            a.at(14, 6),
            At { line: 1, column: 0 },
            "on the child's indent"
        );
        assert_eq!(a.at(16, 6), At { line: 1, column: 2 });
    }

    /// CPY-1: the text of a selection is its lines joined, cut at its ends,
    /// with no trailing spaces.
    #[test]
    fn the_text_of_a_selection_is_its_lines_cut_at_its_ends() {
        let lines: Vec<String> = ["fn main() {   ", "    run();", "}"]
            .iter()
            .map(|l| (*l).to_string())
            .collect();
        assert_eq!(
            text(&lines, At { line: 0, column: 3 }, At { line: 2, column: 1 }),
            "main() {\n    run();\n}"
        );
        assert_eq!(
            text(&lines, At { line: 1, column: 4 }, At { line: 1, column: 7 }),
            "run"
        );
    }
}
