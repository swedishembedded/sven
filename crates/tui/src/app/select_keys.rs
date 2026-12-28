// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Selection by keys (SL-SPEC-012 section 14.7): `v` or `V` starts a
//! selection at the view's cursor, by characters or by lines; Shift with an
//! arrow starts one in the cua profile; the keys of the `select` scope move
//! its end, the area scrolling to keep it in sight; `y` or `Ctrl+Shift+C`
//! copies it and ends it. It is the same selection as one made by the mouse:
//! the same positions in the text and the same copy (VIS-2).

use crate::app::App;
use crate::keys::Action;
use crate::windows::selection::{At, Selection, TextArea};
use crate::windows::PaneId;

/// Whether `c` is part of a word.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The column of the next word's start after `column` on `line`, or none.
fn next_word(line: &str, column: usize) -> Option<usize> {
    let chars: Vec<char> = line.chars().collect();
    let mut i = column.min(chars.len());
    while i < chars.len() && in_word(chars[i]) {
        i += 1;
    }
    while i < chars.len() && !in_word(chars[i]) {
        i += 1;
    }
    (i < chars.len()).then_some(i)
}

/// The column of the start of the word before `column` on `line`.
fn word_before(line: &str, column: usize) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut i = column.min(chars.len());
    while i > 0 && !in_word(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && in_word(chars[i - 1]) {
        i -= 1;
    }
    i
}

/// Where `action` moves the end `at` in `area`: within its text, on a
/// character when the selection holds the one under its end (`inclusive`).
fn moved(area: &TextArea, at: At, action: &Action, inclusive: bool) -> At {
    let last_line = area.lines.len().saturating_sub(1);
    let width = |line: usize| {
        area.lines
            .get(line)
            .map_or(0, |l| crate::width_utils::display_width(l))
    };
    let last_column = |line: usize| {
        if inclusive {
            width(line).saturating_sub(1)
        } else {
            width(line)
        }
    };
    let half = usize::from(area.rect.height / 2).max(1);
    // A line of a hole belongs to another area: a move goes past it.
    let on = |line: usize, column: usize| {
        let line = area.outside_holes(line, at.line);
        At {
            line,
            column: column.min(last_column(line)),
        }
    };
    let text = |line: usize| area.lines.get(line).map_or("", String::as_str);
    match action {
        Action::SelectLeft => on(at.line, at.column.saturating_sub(1)),
        Action::SelectRight => on(at.line, at.column + 1),
        Action::SelectUp => on(at.line.saturating_sub(1), at.column),
        Action::SelectDown => on((at.line + 1).min(last_line), at.column),
        Action::SelectHalfUp => on(at.line.saturating_sub(half), at.column),
        Action::SelectHalfDown => on((at.line + half).min(last_line), at.column),
        Action::SelectTop => on(0, at.column),
        Action::SelectBottom => on(last_line, at.column),
        Action::SelectLineStart => on(at.line, 0),
        Action::SelectLineEnd => on(at.line, usize::MAX),
        Action::SelectWordNext => match next_word(text(at.line), at.column) {
            Some(column) => on(at.line, column),
            None if at.line < last_line => on(at.line + 1, 0),
            None => on(at.line, usize::MAX),
        },
        Action::SelectWordBack => on(at.line, word_before(text(at.line), at.column)),
        _ => at,
    }
}

impl App {
    /// Carries out a key of a selection by keys in pane `id`; false when
    /// `action` is not one.
    pub(crate) async fn select_key(&mut self, id: PaneId, action: &Action) -> bool {
        let starts = matches!(action, Action::SelectChars | Action::SelectLines);
        let moves = matches!(
            action,
            Action::SelectLeft
                | Action::SelectRight
                | Action::SelectUp
                | Action::SelectDown
                | Action::SelectWordNext
                | Action::SelectWordBack
                | Action::SelectLineStart
                | Action::SelectLineEnd
                | Action::SelectTop
                | Action::SelectBottom
                | Action::SelectHalfDown
                | Action::SelectHalfUp
        );
        if !starts && !moves && *action != Action::SelectCopy {
            return false;
        }
        let areas = self.text_areas_of(id);
        if areas.is_empty() {
            return true;
        }
        let current = self.ui.selection.filter(|s| s.pane == id && s.by_keys);
        if *action == Action::SelectCopy {
            if let Some(selection) = current {
                if let Some(area) = areas.get(selection.area) {
                    let (start, end) = selection.span(area);
                    let text = area.text(start, end);
                    self.copy_text(&text, "the selection");
                }
            }
            self.ui.selection = None;
            return true;
        }
        // `v` and `V` start at the cursor and hold the character under the
        // end; Shift with an arrow starts one that ends before it (cua).
        let mut selection = match (current, starts) {
            (Some(s), false) => s,
            _ => {
                let (area, at) = self.text_cursor(id, &areas);
                Selection {
                    pane: id,
                    area,
                    anchor: at,
                    end: at,
                    dragging: false,
                    words: None,
                    by_keys: true,
                    inclusive: starts,
                    lines: *action == Action::SelectLines,
                }
            }
        };
        if moves {
            let area = &areas[selection.area];
            selection.end = moved(area, selection.end, action, selection.inclusive);
            // The area scrolls to keep the end in sight, as at the edge of
            // a drag (VIS-2).
            let shown = area.first..area.first + usize::from(area.rect.height);
            let scroll = if selection.end.line < shown.start {
                isize::try_from(selection.end.line).unwrap_or(0)
                    - isize::try_from(shown.start).unwrap_or(0)
            } else if selection.end.line >= shown.end {
                isize::try_from(selection.end.line + 1 - shown.end).unwrap_or(0)
            } else {
                0
            };
            if scroll != 0 {
                let index = selection.area;
                let lines = i32::try_from(scroll).unwrap_or(0);
                self.scroll_text_in(id, index, lines);
            }
        }
        self.ui.selection = Some(selection);
        true
    }

    /// Where a selection by keys starts: the view's cursor when it gives
    /// one, else the start of the first line its first text area shows.
    fn text_cursor(&mut self, id: PaneId, areas: &[TextArea]) -> (usize, At) {
        self.with_pane(id, |v, cx| v.text_cursor(cx))
            .flatten()
            .filter(|(i, _)| *i < areas.len())
            .unwrap_or((
                0,
                At {
                    line: areas[0].first,
                    column: 0,
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The word motions go to the start of the next word and of the word
    /// before, across marks.
    #[test]
    fn words_are_found_by_their_starts() {
        assert_eq!(next_word("fn main() {", 0), Some(3));
        assert_eq!(next_word("fn main() {", 3), None);
        assert_eq!(word_before("let x = y;", 8), 4, "marks are not words");
        assert_eq!(word_before("let x = y;", 4), 0);
    }
}
