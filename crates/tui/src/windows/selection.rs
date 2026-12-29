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
    /// `wrapped[i]` is true when line `i` was cut where the view wrapped its
    /// text, so the source line goes on in line `i + 1` (TXT-2): a copy
    /// joins them with no line feed. Empty when the view wraps nothing.
    pub wrapped: Vec<bool>,
    /// The line the rectangle's top row shows.
    pub first: usize,
    /// The column of the rectangle where the text starts: the marks a view
    /// draws before its text are not part of it (TXT-2).
    pub indent: u16,
    /// Columns more before each line's text, beyond `indent`: the indent of
    /// a row of a tree. Empty when every line starts at `indent`.
    pub margins: Vec<u16>,
    /// Ranges of lines that belong to another text area drawn inside this
    /// one, as a box of a tool result is inside the transcript (TXT-3): a
    /// cell on such a line is not in this area, and its text is not this
    /// area's text. Empty for most areas.
    pub holes: Vec<std::ops::Range<usize>>,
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
        if let Some(hole) = self.hole_of(line) {
            // The pointer is over another area: the nearest position of
            // this one is the end of the line before it, or the start of
            // the line after it.
            return match hole.start.checked_sub(1) {
                Some(before) => At {
                    line: before,
                    column: self.lines.get(before).map_or(0, |l| display_width(l)),
                },
                None => At {
                    line: hole.end.min(self.lines.len().saturating_sub(1)),
                    column: 0,
                },
            };
        }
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

    /// Whether the cell (`x`, `y`) is in the area: in its rectangle and not
    /// on a line of a hole.
    pub(crate) fn contains(&self, x: u16, y: u16) -> bool {
        self.rect.contains(ratatui::layout::Position::new(x, y))
            && !self
                .hole_of(self.first + usize::from(y - self.rect.y))
                .is_some()
    }

    /// The hole that holds `line`, when one does.
    pub(crate) fn hole_of(&self, line: usize) -> Option<&std::ops::Range<usize>> {
        self.holes.iter().find(|h| h.contains(&line))
    }

    /// `line` moved out of a hole in the direction of `from` to `line`
    /// (down when `line` is after it); the nearest line outside when the
    /// hole reaches the end of the text.
    pub(crate) fn outside_holes(&self, line: usize, from: usize) -> usize {
        let last = self.lines.len().saturating_sub(1);
        let mut line = line.min(last);
        let down = line >= from;
        while let Some(hole) = self.hole_of(line) {
            line = if down {
                if hole.end > last {
                    return self.outside_holes(hole.start.saturating_sub(1), 0);
                }
                hole.end
            } else {
                match hole.start.checked_sub(1) {
                    Some(before) => before,
                    None => return self.outside_holes(hole.end, 0),
                }
            };
        }
        line
    }

    /// The text from `start` to `end`, as the lines of this area alone
    /// (CPY-1): a hole's lines are left out.
    pub(crate) fn text(&self, start: At, end: At) -> String {
        text_without(&self.lines, &self.wrapped, start, end, |line| {
            self.hole_of(line).is_some()
        })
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
    /// A digest of the text selected at the release: when the text at its
    /// positions is no longer that, its words are gone and it is cleared
    /// (SLC-4). None while it is dragged.
    pub words: Option<u64>,
    /// Made by keys (VIS-1): the keys of the `select` scope move its end.
    pub by_keys: bool,
    /// Its end is a cursor on a character the selection holds, as vim's
    /// visual selection does; otherwise it ends before the cursor.
    pub inclusive: bool,
    /// By whole lines (`V`).
    pub lines: bool,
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

    /// The text it selects in `area`, from the first position to the one
    /// after the last: by lines, whole lines; by keys, with the character
    /// under the cursor (VIS-2: the same text as the same range selected by
    /// the mouse).
    pub(crate) fn span(&self, area: &TextArea) -> (At, At) {
        let (mut start, mut end) = self.ordered();
        let width = |line: usize| area.lines.get(line).map_or(0, |l| display_width(l));
        if self.lines {
            start.column = 0;
            end.column = width(end.line);
        } else if self.inclusive {
            end.column = (end.column + 1).min(width(end.line));
        }
        (start, end)
    }

    /// Whether it still selects its words in `area`: its positions are in
    /// the text and the text there is the text it selected (SLC-4).
    pub(crate) fn holds(&self, area: &TextArea) -> bool {
        let (start, end) = self.span(area);
        end.line < area.lines.len()
            && self
                .words
                .is_none_or(|w| w == digest(&area.text(start, end)))
    }

    /// Whether it selects nothing: a press and a release at one place.
    pub(crate) fn is_empty(&self) -> bool {
        self.anchor == self.end
    }
}

/// The longest time between the presses of a double or a triple click.
pub(crate) const MULTI_CLICK: std::time::Duration = std::time::Duration::from_millis(400);

/// A press of the left button in a text area, kept to count the presses of
/// a double or a triple click (SLC-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Press {
    pub when: tokio::time::Instant,
    pub pane: crate::windows::PaneId,
    pub area: usize,
    pub at: At,
    /// 1 for a click, 2 for a double click, 3 for a triple click.
    pub count: u8,
}

impl Press {
    /// The press that follows `last` at `at` of the same pane and area:
    /// one more of a click when soon enough at the same place, after a
    /// triple click one again.
    pub(crate) fn after(
        last: Option<Press>,
        when: tokio::time::Instant,
        pane: crate::windows::PaneId,
        area: usize,
        at: At,
    ) -> Press {
        let count = match last {
            Some(l)
                if l.pane == pane
                    && l.area == area
                    && l.at == at
                    && when.saturating_duration_since(l.when) <= MULTI_CLICK
                    && l.count < 3 =>
            {
                l.count + 1
            }
            _ => 1,
        };
        Press {
            when,
            pane,
            area,
            at,
            count,
        }
    }
}

/// Whether `c` is part of a word: letters, digits and `_`.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word of `lines` at `at`, as its two ends; the one character there
/// when it is not part of a word (SLC-3).
pub(crate) fn word(lines: &[String], at: At) -> (At, At) {
    let Some(line) = lines.get(at.line) else {
        return (at, at);
    };
    // Each character with the display column it starts at.
    let mut cells = Vec::new();
    let mut col = 0;
    for c in line.chars() {
        cells.push((col, c));
        col += display_width(c.encode_utf8(&mut [0; 4]));
    }
    let end_of = |i: usize| cells.get(i + 1).map_or(col, |&(c, _)| c);
    let Some(here) = cells.iter().rposition(|&(c, _)| c <= at.column) else {
        return (at, at);
    };
    if !in_word(cells[here].1) {
        return (
            At {
                line: at.line,
                column: cells[here].0,
            },
            At {
                line: at.line,
                column: end_of(here),
            },
        );
    }
    let mut first = here;
    while first > 0 && in_word(cells[first - 1].1) {
        first -= 1;
    }
    let mut last = here;
    while last + 1 < cells.len() && in_word(cells[last + 1].1) {
        last += 1;
    }
    (
        At {
            line: at.line,
            column: cells[first].0,
        },
        At {
            line: at.line,
            column: end_of(last),
        },
    )
}

/// The whole line of `lines` at `at`, as its two ends (SLC-3).
pub(crate) fn whole_line(lines: &[String], at: At) -> (At, At) {
    let width = lines.get(at.line).map_or(0, |l| display_width(l));
    (
        At {
            line: at.line,
            column: 0,
        },
        At {
            line: at.line,
            column: width,
        },
    )
}

/// A digest of a selection's text, to know that its words are still there.
pub(crate) fn digest(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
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
    text_without(lines, &[], start, end, |_| false)
}

/// [`text`] leaving out the lines `skipped` names. A line `wrapped` marks
/// goes on in the next one: the two are joined with no line feed and the
/// first keeps its trailing space, which is the text's own (TXT-2).
fn text_without(
    lines: &[String],
    wrapped: &[bool],
    start: At,
    end: At,
    skipped: impl Fn(usize) -> bool,
) -> String {
    let mut out = String::new();
    let mut joined = true;
    for line in start.line..=end.line.min(lines.len().saturating_sub(1)) {
        let Some(l) = lines.get(line) else { break };
        if skipped(line) {
            continue;
        }
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line {
            end.column
        } else {
            usize::MAX
        };
        if !joined {
            out.push('\n');
        }
        let part = columns(l, from, to);
        let continues = wrapped.get(line).copied().unwrap_or(false) && line != end.line;
        if continues {
            out.push_str(&part);
        } else {
            out.push_str(part.trim_end());
        }
        joined = continues;
    }
    out
}

/// Draws `selection` over `area` in reverse video, which `NO_COLOR` keeps
/// (SLC-5).
pub(crate) fn highlight(buf: &mut Buffer, area: &TextArea, start: At, end: At) {
    for row in 0..area.rect.height {
        let line = area.first + usize::from(row);
        if line < start.line
            || line > end.line
            || line >= area.lines.len()
            || area.hole_of(line).is_some()
        {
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
            wrapped: Vec::new(),
            first,
            indent: 2,
            margins: Vec::new(),
            holes: Vec::new(),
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

    /// TXT-2, CPY-1: a line the view wrapped is copied as one line, joined to
    /// its next row with no line feed; two real lines stay two.
    #[test]
    fn a_wrapped_line_is_copied_as_one_line() {
        let mut a = area(&["the quick ", "brown fox", "second line"], 0);
        a.wrapped = vec![true, false, false];
        let end = At {
            line: 2,
            column: 11,
        };
        assert_eq!(
            a.text(At { line: 0, column: 0 }, end),
            "the quick brown fox\nsecond line"
        );
        a.wrapped = Vec::new();
        assert_eq!(
            a.text(At { line: 0, column: 0 }, end),
            "the quick\nbrown fox\nsecond line",
            "no wrap flag: every row is a line"
        );
    }

    /// A selection that ends on the first row of a wrapped line stops there.
    #[test]
    fn a_selection_ending_on_a_wrapped_row_gets_no_trailing_join() {
        let mut a = area(&["the quick ", "brown fox"], 0);
        a.wrapped = vec![true, false];
        assert_eq!(
            a.text(
                At { line: 0, column: 4 },
                At {
                    line: 0,
                    column: 10
                }
            ),
            "quick"
        );
    }
}
